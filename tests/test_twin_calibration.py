"""Known-value checks for the digital-twin calibration.

All paired readings in this file are SYNTHETIC values chosen for hand checks.
They are not engine measurements and not a measured Raptor calibration.
"""

import math

import pytest

from raptor_residual import (
    DigitalTwin,
    SensorObservation,
    TwinCalibration,
    TwinCalibrationError,
    calibrate_twin,
    empirical_coverage_quantile,
)

K_DESIGN = 300.0 / 35000.0  # [bar/rpm]

# Synthetic fit pairs on the design line p = 300 N / 35000.
ON_LINE_FIT = [(30000.0, 300.0 * 30000.0 / 35000.0), (35000.0, 300.0), (40000.0, 300.0 * 40000.0 / 35000.0)]
ON_LINE_HELD = [(20000.0, 300.0 * 20000.0 / 35000.0), (34800.0, 298.2857142857143), (35100.0, 300.0 * 35100.0 / 35000.0)]

# Synthetic off-line fit pairs, hand calculation:
#   sum(N p)  = 10000*100 + 20000*180 + 30000*300 = 13 600 000 bar rpm
#   sum(N^2)  = 10000^2 + 20000^2 + 30000^2       = 1 400 000 000 rpm^2
#   k         = 13 600 000 / 1 400 000 000        = 17/1750 = 0.009714285714285714 bar/rpm
#   p_ref     = k * 35000                          = 340 bar
OFF_LINE_FIT = [(10000.0, 100.0), (20000.0, 180.0), (30000.0, 300.0)]
K_OFF = 17.0 / 1750.0

# Synthetic held-out pairs with residuals +10, -20, +30, -40, +5 bar against k_off N.
#   N = 20000: k N = 194.285714...   p = that + 10
#   N = 25000: k N = 242.857143...   p = that - 20
#   N = 30000: k N = 291.428571...   p = that + 30
#   N = 35000: k N = 340             p = 300
#   N = 40000: k N = 388.571429...   p = that + 5
OFF_LINE_HELD = [
    (20000.0, K_OFF * 20000.0 + 10.0),
    (25000.0, K_OFF * 25000.0 - 20.0),
    (30000.0, K_OFF * 30000.0 + 30.0),
    (35000.0, 300.0),
    (40000.0, K_OFF * 40000.0 + 5.0),
]


def test_pairs_on_design_line_recover_design_slope():
    cal = calibrate_twin(ON_LINE_FIT, ON_LINE_HELD, coverage=1.0)
    assert cal.slope_bar_per_rpm == pytest.approx(K_DESIGN, rel=1e-15)
    assert cal.ref_chamber_pressure_bar == pytest.approx(300.0, rel=1e-15)
    assert cal.ref_turbopump_rpm == 35000.0
    # Held-out residuals are zero up to floating-point rounding (<= 5.7e-14 bar).
    assert cal.e_allow_bar == 0.0
    assert cal.scale_updated is False
    assert cal.residual_scale == 1.0
    assert "e_allow is zero" in cal.scale_note


def test_zero_e_allow_keeps_agreement_defined_and_equal_to_design():
    twin = DigitalTwin.calibrated(ON_LINE_FIT, ON_LINE_HELD, coverage=1.0)
    design = DigitalTwin()
    for p, n in [(300.0, 35000.0), (390.0, 35000.0), (450.0, 35000.0), (310.0, 34800.0), (300.0, 40000.0)]:
        obs = SensorObservation(chamber_pressure_bar=p, turbopump_rpm=n)
        a = twin.evaluate(obs)
        b = design.evaluate(obs)
        assert a.agreement is not None and math.isfinite(a.agreement)
        assert a == b  # bit-identical to the design twin, including the A = 0.7 boundary


def test_off_line_known_values():
    cal = calibrate_twin(OFF_LINE_FIT, OFF_LINE_HELD, coverage=0.8)
    assert cal.slope_bar_per_rpm == pytest.approx(0.009714285714285714, rel=1e-12)
    assert cal.ref_chamber_pressure_bar == pytest.approx(340.0, rel=1e-12)
    assert sorted(round(e, 9) for e in cal.held_out_abs_residuals_bar) == [5.0, 10.0, 20.0, 30.0, 40.0]
    # m = 5, q = 0.8: j = ceil(4.0) = 4, e_allow = 30 bar
    assert cal.e_allow_bar == pytest.approx(30.0, abs=1e-9)
    # s = 30 / (0.3 * 340) = 30/102 = 5/17
    assert cal.residual_scale == pytest.approx(5.0 / 17.0, rel=1e-12)
    assert cal.scale_updated is True
    assert cal.n_fit == 3 and cal.n_held_out == 5


@pytest.mark.parametrize("coverage,j,e_allow", [
    (0.2, 1, 5.0),
    (0.4, 2, 10.0),
    (0.5, 3, 20.0),    # ceil(2.5) = 3
    (0.6, 3, 20.0),
    (0.8, 4, 30.0),
    (0.95, 5, 40.0),   # ceil(4.75) = 5
    (1.0, 5, 40.0),
])
def test_coverage_quantile_known_values(coverage, j, e_allow):
    cal = calibrate_twin(OFF_LINE_FIT, OFF_LINE_HELD, coverage=coverage)
    assert cal.e_allow_bar == pytest.approx(e_allow, abs=1e-9)
    assert cal.residual_scale == pytest.approx(e_allow / (0.3 * 340.0), rel=1e-9)


def test_calibrated_twin_boost_band_equals_e_allow():
    twin = DigitalTwin.calibrated(OFF_LINE_FIT, OFF_LINE_HELD, coverage=0.8)
    n = 35000.0
    p_hat = K_OFF * n
    assert twin.evaluate({"pressure": p_hat, "rpm": n}).predicted_pressure_bar == pytest.approx(340.0)
    # |p - p_hat| = e_allow = 30 bar gives A = 0.7 exactly (inclusive boundary)
    assert twin.evaluate({"pressure": p_hat + 30.0, "rpm": n}).agreement == pytest.approx(0.7, abs=1e-12)
    assert twin.evaluate({"pressure": p_hat - 30.0, "rpm": n}).agreement == pytest.approx(0.7, abs=1e-12)
    assert twin.evaluate({"pressure": p_hat + 30.001, "rpm": n}).agreement < 0.7
    # |p - p_hat| = s p_ref = e_allow / 0.3 = 100 bar gives A = 0
    assert twin.residual_scale * twin.ref_chamber_pressure_bar == pytest.approx(100.0, abs=1e-9)
    assert twin.evaluate({"pressure": p_hat + 100.0, "rpm": n}).agreement == pytest.approx(0.0, abs=1e-12)


def test_dict_pairs_match_tuple_pairs():
    as_dicts = [{"rpm": n, "pressure": p} for n, p in OFF_LINE_FIT]
    held = [{"turbopump_rpm": n, "chamber_pressure_bar": p} for n, p in OFF_LINE_HELD]
    assert calibrate_twin(as_dicts, held, coverage=0.8) == calibrate_twin(OFF_LINE_FIT, OFF_LINE_HELD, coverage=0.8)


def test_no_held_out_fits_slope_and_keeps_design_scale():
    cal = calibrate_twin(OFF_LINE_FIT)
    assert cal.slope_bar_per_rpm == pytest.approx(K_OFF, rel=1e-12)
    assert cal.residual_scale == 1.0
    assert cal.scale_updated is False
    assert cal.e_allow_bar is None
    assert "no held-out" in cal.scale_note


def test_no_calibration_keeps_design_values_exactly():
    twin = DigitalTwin()
    assert twin.calibration is None
    assert twin.ref_chamber_pressure_bar == 300.0
    assert twin.ref_turbopump_rpm == 35000.0
    assert twin.residual_scale == 1.0
    assert DigitalTwin(calibration=None).evaluate({"pressure": 310, "rpm": 34800}) == twin.evaluate({"pressure": 310, "rpm": 34800})


def test_removing_calibration_restores_foundation_model():
    twin = DigitalTwin.calibrated(OFF_LINE_FIT, OFF_LINE_HELD, coverage=0.8)
    restored = twin.without_calibration()
    design = DigitalTwin()
    assert restored.calibration is None
    assert restored.ref_chamber_pressure_bar == 300.0
    assert restored.residual_scale == 1.0
    for p, n in [(300.0, 35000.0), (390.0, 35000.0), (450.0, 35000.0), (310.0, 34800.0), (342.857, 40000.0)]:
        obs = SensorObservation(chamber_pressure_bar=p, turbopump_rpm=n)
        assert restored.evaluate(obs) == design.evaluate(obs)


def test_removing_calibration_restores_custom_design_values():
    base = DigitalTwin(ref_chamber_pressure_bar=280.0, residual_scale=0.9)
    cal = calibrate_twin(OFF_LINE_FIT, OFF_LINE_HELD, coverage=0.8)
    twin = DigitalTwin(ref_chamber_pressure_bar=280.0, residual_scale=0.9, calibration=cal)
    assert twin.without_calibration().evaluate({"pressure": 310, "rpm": 34800}) == base.evaluate({"pressure": 310, "rpm": 34800})


@pytest.mark.parametrize("fit,held,coverage", [
    ([], OFF_LINE_HELD, 1.0),
    (None, OFF_LINE_HELD, 1.0),
    (OFF_LINE_FIT, [], 1.0),
    ([(0.0, 100.0)], OFF_LINE_HELD, 1.0),
    ([(-100.0, 100.0)], OFF_LINE_HELD, 1.0),
    ([(10000.0, float("nan"))], OFF_LINE_HELD, 1.0),
    ([(float("inf"), 100.0)], OFF_LINE_HELD, 1.0),
    ([(10000.0, -1.0)], OFF_LINE_HELD, 1.0),
    ([(10000.0, 0.0), (20000.0, 0.0)], OFF_LINE_HELD, 1.0),   # k = 0, zero slope
    (OFF_LINE_FIT, [(0.0, 10.0)], 1.0),
    (OFF_LINE_FIT, [(20000.0, float("inf"))], 1.0),
    (OFF_LINE_FIT, OFF_LINE_HELD, 0.0),
    (OFF_LINE_FIT, OFF_LINE_HELD, 1.5),
    (OFF_LINE_FIT, OFF_LINE_HELD, float("nan")),
    ([(10000.0,)], OFF_LINE_HELD, 1.0),
    ([("a", 1.0)], OFF_LINE_HELD, 1.0),
    ([{"rpm": 10000.0}], OFF_LINE_HELD, 1.0),
])
def test_invalid_calibration_input_is_refused(fit, held, coverage):
    with pytest.raises(TwinCalibrationError):
        calibrate_twin(fit, held, coverage=coverage)
    with pytest.raises(TwinCalibrationError):
        DigitalTwin.calibrated(fit, held, coverage=coverage)


def test_calibration_for_other_reference_speed_is_refused():
    cal = calibrate_twin(OFF_LINE_FIT, OFF_LINE_HELD, ref_turbopump_rpm=30000.0)
    assert cal.ref_chamber_pressure_bar == pytest.approx(K_OFF * 30000.0)
    with pytest.raises(ValueError):
        DigitalTwin(calibration=cal)


def test_non_calibration_object_is_refused():
    with pytest.raises(TypeError):
        DigitalTwin(calibration={"k": 1.0})


def test_default_label_does_not_claim_measured_data():
    cal = calibrate_twin(OFF_LINE_FIT, OFF_LINE_HELD)
    assert isinstance(cal, TwinCalibration)
    assert "not verified as measured" in cal.data_label


def test_quantile_rejects_empty():
    with pytest.raises(TwinCalibrationError):
        empirical_coverage_quantile([], 1.0)
