from datetime import timedelta

import pytest

from raptor_residual import (
    DigitalTwin,
    EngineResidual,
    EngineStack,
    IntegrityState,
    SensorObservation,
    apply_time_decay,
    evaluate_sensors,
    isolated_check,
    needs_full_static_fire,
    reset_after_static_fire,
    update_with_gap,
)
from telemetry import apply_telemetry_stream, sample_stream


def test_anomaly_drops_integrity_and_forces_fire():
    eng = EngineResidual("R1")
    isolated_check(eng, anomaly_detected=True)
    assert eng.integrity is IntegrityState.DROPPED
    assert needs_full_static_fire(eng)


def test_dropped_engine_is_not_cleared_by_isolated_checks():
    eng = EngineResidual("R1")
    isolated_check(eng, anomaly_detected=True)
    for _ in range(20):
        isolated_check(eng, observation_ok=True, digital_twin_agreement=0.95)
    assert eng.integrity is IntegrityState.DROPPED
    assert needs_full_static_fire(eng)


def test_static_fire_reset_clears_drop():
    eng = EngineResidual("R1")
    isolated_check(eng, anomaly_detected=True)
    reset_after_static_fire(eng)
    assert eng.integrity is IntegrityState.INTACT
    assert not needs_full_static_fire(eng)


def test_missing_history_is_not_an_error():
    eng = EngineResidual("R1")
    update_with_gap(eng, gap_seconds=4 * 3600)
    assert eng.history_gaps == 1
    assert eng.integrity is IntegrityState.INTACT


def test_time_decay_is_idempotent():
    eng = EngineResidual("R1", residual_confidence=0.9)
    isolated_check(eng, observation_ok=True)
    later = eng.last_confirmation + timedelta(days=5)
    apply_time_decay(eng, later)
    once = eng.residual_confidence
    apply_time_decay(eng, later)
    assert eng.residual_confidence == pytest.approx(once)


def test_twin_agreement_is_deterministic():
    assert DigitalTwin().agreement("R7") == DigitalTwin().agreement("R7")


def test_missing_sensor_channels_are_not_treated_as_nominal():
    stack = EngineStack()
    apply_telemetry_stream(stack, [{"engine_id": "R1", "pressure": 450}])
    # Only pressure is present; 450 bar is a hard-limit reading.
    assert stack.engines["R1"].integrity is IntegrityState.DROPPED

    stack = EngineStack()
    apply_telemetry_stream(stack, [{"engine_id": "R2", "twin": 0.9}])
    eng = stack.engines["R2"]
    assert eng.last_confirmation is None  # no readings, so no check credited
    assert eng.residual_confidence == 1.0


def test_sample_stream_runs():
    stack = apply_telemetry_stream(EngineStack(), sample_stream())
    assert "R5" in stack.engines_requiring_fire()


def test_stack_round_trip(tmp_path):
    stack = EngineStack()
    isolated_check(stack.get_or_create("R1"), anomaly_detected=True)
    path = tmp_path / "stack.json"
    stack.save(path)
    loaded = EngineStack.load(path)
    assert loaded.engines["R1"].integrity is IntegrityState.DROPPED


@pytest.mark.xfail(reason="Pending maths/threshold review (Part B): any single engine needing a fire forces a "
                   "stack-level fire, so the 30-of-33 healthy floor never changes the decision.", strict=True)
def test_stack_floor_tolerates_one_degraded_engine():
    stack = EngineStack()
    for i in range(1, 34):
        stack.get_or_create(f"R{i}")
    isolated_check(stack.engines["R1"], anomaly_detected=True)
    assert stack.healthy_count() == 32
    assert not stack.needs_full_static_fire()


@pytest.mark.xfail(reason="Pending maths/threshold review (Part B): hard limits are low*0.8 and high*1.2, so for "
                   "a negative lower bound the hard limit (-40 C) sits inside the soft band (-50 C).", strict=True)
def test_cold_reading_just_below_soft_limit_is_soft_not_hard():
    anomaly, burn, _ = evaluate_sensors(SensorObservation(temperature_c=-45.0))
    # -45 C is inside the normal range (-50..120), so it should not be an anomaly.
    assert not anomaly and burn == 0.0
