from datetime import timedelta

import pytest

from raptor_residual import (
    hard_limits,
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


def test_stack_floor_tolerates_one_degraded_engine():
    stack = EngineStack()
    for i in range(1, 34):
        stack.get_or_create(f"R{i}")
    isolated_check(stack.engines["R1"], anomaly_detected=True)
    assert stack.healthy_count() == 32
    assert not stack.needs_full_static_fire()


def test_cold_reading_just_below_soft_limit_is_soft_not_hard():
    anomaly, burn, _ = evaluate_sensors(SensorObservation(temperature_c=-45.0))
    # -45 C is inside the normal range (-50..120), so it should not be an anomaly.
    assert not anomaly and burn == 0.0


def test_stack_floor_trips_below_thirty_of_thirty_three():
    stack = EngineStack()
    for i in range(1, 34):
        stack.get_or_create(f"R{i}")
    for i in (1, 2, 3):
        isolated_check(stack.engines[f"R{i}"], anomaly_detected=True)
    assert stack.healthy_count() == 30 and not stack.needs_full_static_fire()
    isolated_check(stack.engines["R4"], anomaly_detected=True)
    assert stack.healthy_count() == 29 and stack.needs_full_static_fire()
    assert stack.engines_requiring_fire() == ["R1", "R2", "R3", "R4"]


def test_degraded_engine_is_still_listed_for_its_own_fire():
    stack = EngineStack()
    for i in range(1, 34):
        stack.get_or_create(f"R{i}")
    isolated_check(stack.engines["R7"], anomaly_detected=True)
    assert stack.engines_requiring_fire() == ["R7"]
    assert stack.summary()["engines_requiring_fire"] == ["R7"]


def test_small_stack_needs_every_engine_healthy():
    stack = EngineStack()
    for i in range(1, 4):
        stack.get_or_create(f"R{i}")
    assert stack.effective_min_healthy() == 3
    assert not stack.needs_full_static_fire()
    isolated_check(stack.engines["R2"], anomaly_detected=True)
    assert stack.needs_full_static_fire()


@pytest.mark.parametrize("low,high,expected", [
    (250.0, 350.0, (200.0, 420.0)),        # positive bounds: same as low*0.8 / high*1.2
    (30000.0, 40000.0, (24000.0, 48000.0)),
    (-50.0, 120.0, (-60.0, 144.0)),        # negative lower bound now outside the soft band
    (-120.0, -20.0, (-144.0, -16.0)),
    (0.0, 10.0, (0.0, 12.0)),
])
def test_hard_limits_reference_values(low, high, expected):
    hard_low, hard_high = hard_limits(low, high)
    assert hard_low == pytest.approx(expected[0]) and hard_high == pytest.approx(expected[1])
    assert hard_low <= low <= high <= hard_high


def test_cold_reading_below_hard_limit_is_anomaly():
    anomaly, _, reason = evaluate_sensors(SensorObservation(temperature_c=-61.0))
    assert anomaly and "temperature hard limit" in reason
    anomaly, burn, reason = evaluate_sensors(SensorObservation(temperature_c=-55.0))
    assert not anomaly and burn == pytest.approx(0.2) and "soft" in reason
