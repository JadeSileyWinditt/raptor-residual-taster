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


def test_twin_agreement_is_deterministic_and_independent_of_engine_id():
    obs = SensorObservation(chamber_pressure_bar=305.0, turbopump_rpm=35100.0)
    assert DigitalTwin().agreement("R7", obs) == DigitalTwin().agreement("R7", obs)
    assert DigitalTwin().agreement("R7", obs) == DigitalTwin().agreement("R8", obs)


# Reference point p_ref = 300 bar, N_ref = 35000 rpm, s = 1.
# p_hat = 300 * N / 35000 [bar];  A = max(0, 1 - |p_obs - p_hat| / 300).
@pytest.mark.parametrize("pressure,rpm,predicted,agreement", [
    (300.0, 35000.0, 300.0, 1.0),                    # reference point: exact match
    (390.0, 35000.0, 300.0, 0.7),                    # +90 bar = 0.3 p_ref: the 0.7 boundary
    (210.0, 35000.0, 300.0, 0.7),                    # -90 bar: symmetric boundary
    (390.3, 35000.0, 300.0, 0.699),                  # just past the boundary
    (450.0, 35000.0, 300.0, 0.5),                    # +150 bar
    (600.0, 35000.0, 300.0, 0.0),                    # +300 bar: agreement reaches 0
    (700.0, 35000.0, 300.0, 0.0),                    # beyond: floored at 0
    (300.0 * 40000.0 / 35000.0, 40000.0, 300.0 * 40000.0 / 35000.0, 1.0),  # on the model line
    (300.0, 40000.0, 300.0 * 40000.0 / 35000.0, 1.0 - (300.0 * 40000.0 / 35000.0 - 300.0) / 300.0),
    (310.0, 34800.0, 300.0 * 34800.0 / 35000.0, 1.0 - abs(310.0 - 300.0 * 34800.0 / 35000.0) / 300.0),
])
def test_twin_agreement_known_values(pressure, rpm, predicted, agreement):
    result = DigitalTwin().evaluate(SensorObservation(chamber_pressure_bar=pressure, turbopump_rpm=rpm))
    assert result.status == "computed"
    assert result.predicted_pressure_bar == pytest.approx(predicted)
    assert result.residual_bar == pytest.approx(pressure - predicted)
    assert result.agreement == pytest.approx(agreement)
    assert 0.0 <= result.agreement <= 1.0


def test_twin_agreement_from_dict_matches_observation():
    a = DigitalTwin().evaluate({"pressure": 320, "rpm": 36000})
    b = DigitalTwin().evaluate(SensorObservation(chamber_pressure_bar=320.0, turbopump_rpm=36000.0))
    assert a == b


@pytest.mark.parametrize("obs,status", [
    (None, "missing_both"),
    (SensorObservation(chamber_pressure_bar=300.0), "missing_rpm"),
    (SensorObservation(turbopump_rpm=35000.0), "missing_pressure"),
    (SensorObservation(chamber_pressure_bar=300.0, turbopump_rpm=0.0), "not_running"),
    (SensorObservation(chamber_pressure_bar=0.0, turbopump_rpm=-5.0), "not_running"),
])
def test_twin_agreement_unknown_is_none_not_agreement(obs, status):
    result = DigitalTwin().evaluate(obs)
    assert result.agreement is None and result.status == status
    assert DigitalTwin().agreement("R1", obs) is None


def test_twin_does_not_depend_on_temperature():
    a = DigitalTwin().evaluate(SensorObservation(305.0, 35100.0, temperature_c=-40.0))
    b = DigitalTwin().evaluate(SensorObservation(305.0, 35100.0, temperature_c=110.0))
    assert a.agreement == b.agreement


@pytest.mark.parametrize("obs", [
    SensorObservation(chamber_pressure_bar=-1.0, turbopump_rpm=35000.0),
    SensorObservation(chamber_pressure_bar=float("nan"), turbopump_rpm=35000.0),
    SensorObservation(chamber_pressure_bar=300.0, turbopump_rpm=float("inf")),
])
def test_twin_rejects_non_physical_readings(obs):
    with pytest.raises(ValueError):
        DigitalTwin().evaluate(obs)


def test_twin_fixed_agreement_is_returned_as_supplied():
    assert DigitalTwin(fixed_agreement=0.42).agreement("R1") == 0.42
    with pytest.raises(ValueError):
        DigitalTwin(fixed_agreement=1.5)


def test_twin_boost_boundary_in_decision():
    # A = 0.7 exactly (390 bar at 35000 rpm) earns the twin boost; 0.699 does not.
    at = DigitalTwin().agreement("R1", SensorObservation(390.0, 35000.0))
    below = DigitalTwin().agreement("R1", SensorObservation(390.3, 35000.0))
    e1 = isolated_check(EngineResidual("R1", residual_confidence=0.5), digital_twin_agreement=at)
    e2 = isolated_check(EngineResidual("R2", residual_confidence=0.5), digital_twin_agreement=below)
    assert e1.residual_confidence == pytest.approx(0.65)
    assert e2.residual_confidence == pytest.approx(0.55)


def test_telemetry_computes_twin_when_not_supplied():
    stack = EngineStack()
    eng = stack.get_or_create("R1")
    eng.residual_confidence = 0.5
    apply_telemetry_stream(stack, [{"engine_id": "R1", "pressure": 300, "rpm": 35000}])
    assert eng.residual_confidence == pytest.approx(0.65)  # A = 1.0 >= 0.7: twin boost +0.15


def test_telemetry_without_rpm_gets_no_twin_boost():
    stack = EngineStack()
    eng = stack.get_or_create("R1")
    eng.residual_confidence = 0.5
    apply_telemetry_stream(stack, [{"engine_id": "R1", "pressure": 300}])
    assert eng.residual_confidence == pytest.approx(0.55)  # unknown twin: ordinary check +0.05


def test_telemetry_supplied_twin_is_kept():
    stack = EngineStack()
    eng = stack.get_or_create("R1")
    eng.residual_confidence = 0.5
    apply_telemetry_stream(stack, [{"engine_id": "R1", "pressure": 300, "rpm": 35000, "twin": 0.4}])
    assert eng.residual_confidence == pytest.approx(0.55)  # supplied 0.4 < 0.7, not the computed 1.0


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
