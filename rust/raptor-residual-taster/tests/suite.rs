use raptor_residual_taster::*;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);
fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rrt-{}-{}-{}", name, std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn obs(p: Option<f64>, n: Option<f64>) -> Observation {
    Observation::Sensor(SensorObservation { chamber_pressure_bar: p, turbopump_rpm: n, ..Default::default() })
}
fn pairs(v: &[(f64, f64)]) -> Vec<PairItem> { v.iter().map(|(a, b)| PairItem::nums(*a, *b)).collect() }
fn close(a: f64, b: f64) -> bool { (a - b).abs() <= 1e-6 * b.abs().max(1e-300) + 1e-12 }

const K_DESIGN: f64 = 300.0 / 35000.0;
fn on_line_fit() -> Vec<PairItem> { pairs(&[(30000.0, 300.0 * 30000.0 / 35000.0), (35000.0, 300.0), (40000.0, 300.0 * 40000.0 / 35000.0)]) }
fn on_line_held() -> Vec<PairItem> { pairs(&[(20000.0, 300.0 * 20000.0 / 35000.0), (34800.0, 298.2857142857143), (35100.0, 300.0 * 35100.0 / 35000.0)]) }
const OFF_LINE_FIT: [(f64, f64); 3] = [(10000.0, 100.0), (20000.0, 180.0), (30000.0, 300.0)];
const K_OFF: f64 = 17.0 / 1750.0;
fn off_line_held() -> Vec<PairItem> {
    pairs(&[
        (20000.0, K_OFF * 20000.0 + 10.0),
        (25000.0, K_OFF * 25000.0 - 20.0),
        (30000.0, K_OFF * 30000.0 + 30.0),
        (35000.0, 300.0),
        (40000.0, K_OFF * 40000.0 + 5.0),
    ])
}

// ---------------- test_residual.py

#[test]
fn anomaly_drops_integrity_and_forces_fire() {
    let mut eng = EngineResidual::new("R1");
    isolated_check(&mut eng, true, 0.0, true, 0.0);
    assert_eq!(eng.integrity, IntegrityState::Dropped);
    assert!(needs_full_static_fire(&eng));
}

#[test]
fn dropped_engine_is_not_cleared_by_isolated_checks() {
    let mut eng = EngineResidual::new("R1");
    isolated_check(&mut eng, true, 0.0, true, 0.0);
    for _ in 0..20 { isolated_check(&mut eng, true, 0.95, false, 0.0); }
    assert_eq!(eng.integrity, IntegrityState::Dropped);
    assert!(needs_full_static_fire(&eng));
}

#[test]
fn static_fire_reset_clears_drop() {
    let mut eng = EngineResidual::new("R1");
    isolated_check(&mut eng, true, 0.0, true, 0.0);
    reset_after_static_fire(&mut eng);
    assert_eq!(eng.integrity, IntegrityState::Intact);
    assert!(!needs_full_static_fire(&eng));
}

#[test]
fn missing_history_is_not_an_error() {
    let mut eng = EngineResidual::new("R1");
    update_with_gap(&mut eng, 4.0 * 3600.0);
    assert_eq!(eng.history_gaps, 1);
    assert_eq!(eng.integrity, IntegrityState::Intact);
}

#[test]
fn time_decay_is_idempotent() {
    let mut eng = EngineResidual::with_confidence("R1", 0.9);
    isolated_check(&mut eng, true, 0.0, false, 0.0);
    let later = eng.last_confirmation.unwrap() + 5.0 * 86400.0;
    apply_time_decay(&mut eng, Some(later));
    let once = eng.residual_confidence;
    apply_time_decay(&mut eng, Some(later));
    assert_eq!(eng.residual_confidence, once);
}

#[test]
fn twin_agreement_is_deterministic_and_independent_of_engine_id() {
    let o = obs(Some(305.0), Some(35100.0));
    let t = DigitalTwin::design();
    assert_eq!(t.agreement("R7", &o).unwrap(), t.agreement("R7", &o).unwrap());
    assert_eq!(t.agreement("R7", &o).unwrap(), t.agreement("R8", &o).unwrap());
}

#[test]
fn twin_agreement_known_values() {
    let rows = [
        (300.0, 35000.0, 300.0, 1.0),
        (390.0, 35000.0, 300.0, 0.7),
        (210.0, 35000.0, 300.0, 0.7),
        (390.3, 35000.0, 300.0, 0.699),
        (450.0, 35000.0, 300.0, 0.5),
        (600.0, 35000.0, 300.0, 0.0),
        (700.0, 35000.0, 300.0, 0.0),
        (300.0 * 40000.0 / 35000.0, 40000.0, 300.0 * 40000.0 / 35000.0, 1.0),
        (300.0, 40000.0, 300.0 * 40000.0 / 35000.0, 1.0 - (300.0 * 40000.0 / 35000.0 - 300.0) / 300.0),
        (310.0, 34800.0, 300.0 * 34800.0 / 35000.0, 1.0 - { let d: f64 = 310.0 - 300.0 * 34800.0 / 35000.0; d.abs() } / 300.0),
    ];
    for (p, n, predicted, agreement) in rows {
        let r = DigitalTwin::design().evaluate(&obs(Some(p), Some(n))).unwrap();
        println!("{p} {n} p_hat {:.17} A {:.17}", r.predicted_pressure_bar.unwrap(), r.agreement.unwrap());
        assert_eq!(r.status, "computed");
        assert_eq!(r.predicted_pressure_bar.unwrap(), predicted);
        assert!(close(r.residual_bar.unwrap(), p - predicted));
        assert_eq!(r.agreement.unwrap(), agreement);
        assert!((0.0..=1.0).contains(&r.agreement.unwrap()));
    }
}

#[test]
fn twin_agreement_from_dict_matches_observation() {
    let t = DigitalTwin::design();
    let a = t.evaluate(&Observation::Dict(json!({"pressure": 320, "rpm": 36000}))).unwrap();
    let b = t.evaluate(&obs(Some(320.0), Some(36000.0))).unwrap();
    assert_eq!(a, b);
}

#[test]
fn twin_agreement_unknown_is_none_not_agreement() {
    let cases = [
        (Observation::None, "missing_both"),
        (obs(Some(300.0), None), "missing_rpm"),
        (obs(None, Some(35000.0)), "missing_pressure"),
        (obs(Some(300.0), Some(0.0)), "not_running"),
        (obs(Some(0.0), Some(-5.0)), "not_running"),
    ];
    for (o, status) in cases {
        let r = DigitalTwin::design().evaluate(&o).unwrap();
        assert!(r.agreement.is_none() && r.status == status);
        assert!(DigitalTwin::design().agreement("R1", &o).unwrap().is_none());
    }
}

#[test]
fn twin_does_not_depend_on_temperature() {
    let mk = |t| Observation::Sensor(SensorObservation { chamber_pressure_bar: Some(305.0), turbopump_rpm: Some(35100.0), temperature_c: Some(t), ..Default::default() });
    assert_eq!(DigitalTwin::design().evaluate(&mk(-40.0)).unwrap().agreement, DigitalTwin::design().evaluate(&mk(110.0)).unwrap().agreement);
}

#[test]
fn twin_rejects_non_physical_readings() {
    for o in [obs(Some(-1.0), Some(35000.0)), obs(Some(f64::NAN), Some(35000.0)), obs(Some(300.0), Some(f64::INFINITY))] {
        assert!(DigitalTwin::design().evaluate(&o).is_err());
    }
}

#[test]
fn twin_fixed_agreement_is_returned_as_supplied() {
    let t = DigitalTwin::new(Some(0.42), 300.0, 35000.0, 1.0, None).unwrap();
    assert_eq!(t.agreement("R1", &Observation::None).unwrap(), Some(0.42));
    assert!(DigitalTwin::new(Some(1.5), 300.0, 35000.0, 1.0, None).is_err());
}

#[test]
fn twin_boost_boundary_in_decision() {
    let t = DigitalTwin::design();
    let at = t.agreement("R1", &obs(Some(390.0), Some(35000.0))).unwrap().unwrap();
    let below = t.agreement("R1", &obs(Some(390.3), Some(35000.0))).unwrap().unwrap();
    assert_eq!(at, 0.7);
    let mut e1 = EngineResidual::with_confidence("R1", 0.5);
    let mut e2 = EngineResidual::with_confidence("R2", 0.5);
    isolated_check(&mut e1, true, at, false, 0.0);
    isolated_check(&mut e2, true, below, false, 0.0);
    assert!(close(e1.residual_confidence, 0.65));
    assert!(close(e2.residual_confidence, 0.55));
}

#[test]
fn telemetry_computes_twin_when_not_supplied() {
    let mut stack = EngineStack::default();
    stack.get_or_create("R1").residual_confidence = 0.5;
    apply_telemetry_stream(&mut stack, &[json!({"engine_id": "R1", "pressure": 300, "rpm": 35000})], None);
    assert!(close(stack.get("R1").residual_confidence, 0.65));
}

#[test]
fn telemetry_without_rpm_gets_no_twin_boost() {
    let mut stack = EngineStack::default();
    stack.get_or_create("R1").residual_confidence = 0.5;
    apply_telemetry_stream(&mut stack, &[json!({"engine_id": "R1", "pressure": 300})], None);
    assert!(close(stack.get("R1").residual_confidence, 0.55));
}

#[test]
fn telemetry_supplied_twin_is_kept() {
    let mut stack = EngineStack::default();
    stack.get_or_create("R1").residual_confidence = 0.5;
    apply_telemetry_stream(&mut stack, &[json!({"engine_id": "R1", "pressure": 300, "rpm": 35000, "twin": 0.4})], None);
    assert!(close(stack.get("R1").residual_confidence, 0.55));
}

#[test]
fn missing_sensor_channels_are_not_treated_as_nominal() {
    let mut stack = EngineStack::default();
    apply_telemetry_stream(&mut stack, &[json!({"engine_id": "R1", "pressure": 450})], None);
    assert_eq!(stack.get("R1").integrity, IntegrityState::Dropped);
    let mut stack = EngineStack::default();
    apply_telemetry_stream(&mut stack, &[json!({"engine_id": "R2", "twin": 0.9})], None);
    let eng = stack.get("R2");
    assert!(eng.last_confirmation.is_none());
    assert_eq!(eng.residual_confidence, 1.0);
}

#[test]
fn sample_stream_runs() {
    let mut stack = EngineStack::default();
    apply_telemetry_stream(&mut stack, &sample_stream(), None);
    assert!(stack.engines_requiring_fire().contains(&"R5".to_string()));
}

#[test]
fn stack_round_trip() {
    let mut stack = EngineStack::default();
    isolated_check(stack.get_or_create("R1"), true, 0.0, true, 0.0);
    let path = tmp("stack").join("stack.json");
    stack.save(&path).unwrap();
    let loaded = EngineStack::load(&path);
    assert_eq!(loaded.get("R1").integrity, IntegrityState::Dropped);
}

fn stack33() -> EngineStack {
    let mut s = EngineStack::default();
    for i in 1..34 { s.get_or_create(&format!("R{i}")); }
    s
}

#[test]
fn stack_floor_tolerates_one_degraded_engine() {
    let mut stack = stack33();
    isolated_check(stack.get_mut("R1"), true, 0.0, true, 0.0);
    assert_eq!(stack.healthy_count(), 32);
    assert!(!stack.needs_full_static_fire());
}

#[test]
fn cold_reading_just_below_soft_limit_is_soft_not_hard() {
    let (anomaly, burn, _) = evaluate_sensors(&SensorObservation { temperature_c: Some(-45.0), ..Default::default() });
    assert!(!anomaly && burn == 0.0);
}

#[test]
fn stack_floor_trips_below_thirty_of_thirty_three() {
    let mut stack = stack33();
    for i in [1, 2, 3] { isolated_check(stack.get_mut(&format!("R{i}")), true, 0.0, true, 0.0); }
    assert_eq!(stack.healthy_count(), 30);
    assert!(!stack.needs_full_static_fire());
    isolated_check(stack.get_mut("R4"), true, 0.0, true, 0.0);
    assert_eq!(stack.healthy_count(), 29);
    assert!(stack.needs_full_static_fire());
    assert_eq!(stack.engines_requiring_fire(), vec!["R1", "R2", "R3", "R4"]);
}

#[test]
fn degraded_engine_is_still_listed_for_its_own_fire() {
    let mut stack = stack33();
    isolated_check(stack.get_mut("R7"), true, 0.0, true, 0.0);
    assert_eq!(stack.engines_requiring_fire(), vec!["R7"]);
}

#[test]
fn small_stack_needs_every_engine_healthy() {
    let mut stack = EngineStack::default();
    for i in 1..4 { stack.get_or_create(&format!("R{i}")); }
    assert_eq!(stack.effective_min_healthy(), 3);
    assert!(!stack.needs_full_static_fire());
    isolated_check(stack.get_mut("R2"), true, 0.0, true, 0.0);
    assert!(stack.needs_full_static_fire());
}

#[test]
fn hard_limits_reference_values() {
    for (low, high, el, eh) in [(250.0, 350.0, 200.0, 420.0), (30000.0, 40000.0, 24000.0, 48000.0), (-50.0, 120.0, -60.0, 144.0), (-120.0, -20.0, -144.0, -16.0), (0.0, 10.0, 0.0, 12.0)] {
        let (hl, hh) = hard_limits(low, high, HARD_LIMIT_MARGIN).unwrap();
        assert!(close(hl, el) && close(hh, eh), "{low} {high}: {hl} {hh}");
        assert!(hl <= low && low <= high && high <= hh);
    }
}

#[test]
fn cold_reading_below_hard_limit_is_anomaly() {
    let (anomaly, _, reason) = evaluate_sensors(&SensorObservation { temperature_c: Some(-61.0), ..Default::default() });
    assert!(anomaly && reason.contains("temperature hard limit"));
    let (anomaly, burn, reason) = evaluate_sensors(&SensorObservation { temperature_c: Some(-55.0), ..Default::default() });
    assert!(!anomaly && close(burn, 0.2) && reason.contains("soft"));
}

// ---------------- test_twin_calibration.py

#[test]
fn pairs_on_design_line_recover_design_slope() {
    let cal = calibrate_default(Some(&on_line_fit()), Some(&on_line_held()), 1.0).unwrap();
    println!("design-line slope {:.17} p_ref {:.17}", cal.slope_bar_per_rpm, cal.ref_chamber_pressure_bar);
    assert!((cal.slope_bar_per_rpm - K_DESIGN).abs() <= 1e-15 * K_DESIGN);
    assert!((cal.ref_chamber_pressure_bar - 300.0).abs() <= 1e-15 * 300.0);
    assert_eq!(cal.ref_turbopump_rpm, 35000.0);
    assert_eq!(cal.e_allow_bar, Some(0.0));
    assert!(!cal.scale_updated);
    assert_eq!(cal.residual_scale, 1.0);
    assert!(cal.scale_note.contains("e_allow is zero"));
}

#[test]
fn zero_e_allow_keeps_agreement_defined_and_equal_to_design() {
    let twin = DigitalTwin::calibrated(Some(&on_line_fit()), Some(&on_line_held()), 1.0, 35000.0).unwrap();
    let design = DigitalTwin::design();
    for (p, n) in [(300.0, 35000.0), (390.0, 35000.0), (450.0, 35000.0), (310.0, 34800.0), (300.0, 40000.0)] {
        let a = twin.evaluate(&obs(Some(p), Some(n))).unwrap();
        let b = design.evaluate(&obs(Some(p), Some(n))).unwrap();
        assert!(a.agreement.unwrap().is_finite());
        assert_eq!(a, b);
    }
}

#[test]
fn off_line_known_values() {
    let cal = calibrate_default(Some(&pairs(&OFF_LINE_FIT)), Some(&off_line_held()), 0.8).unwrap();
    println!("off-line slope {:.17} p_ref {:.17} s {:.17} e_allow {:?}", cal.slope_bar_per_rpm, cal.ref_chamber_pressure_bar, cal.residual_scale, cal.e_allow_bar);
    assert!((cal.slope_bar_per_rpm - 0.009714285714285714).abs() <= 1e-12 * 0.009714285714285714);
    assert!((cal.ref_chamber_pressure_bar - 340.0).abs() <= 1e-12 * 340.0);
    let mut r: Vec<f64> = cal.held_out_abs_residuals_bar.iter().map(|e| py_round(*e, 9)).collect();
    r.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(r, vec![5.0, 10.0, 20.0, 30.0, 40.0]);
    assert!((cal.e_allow_bar.unwrap() - 30.0).abs() <= 1e-9);
    assert!((cal.residual_scale - 5.0 / 17.0).abs() <= 1e-12 * 5.0 / 17.0);
    assert!(cal.scale_updated);
    assert_eq!((cal.n_fit, cal.n_held_out), (3, 5));
}

#[test]
fn coverage_quantile_known_values() {
    for (coverage, _j, e_allow) in [(0.2, 1, 5.0), (0.4, 2, 10.0), (0.5, 3, 20.0), (0.6, 3, 20.0), (0.8, 4, 30.0), (0.95, 5, 40.0), (1.0, 5, 40.0)] {
        let cal = calibrate_default(Some(&pairs(&OFF_LINE_FIT)), Some(&off_line_held()), coverage).unwrap();
        assert!((cal.e_allow_bar.unwrap() - e_allow).abs() <= 1e-9, "{coverage}");
        assert!((cal.residual_scale - e_allow / (0.3 * 340.0)).abs() <= 1e-9 * cal.residual_scale);
    }
}

#[test]
fn calibrated_twin_boost_band_equals_e_allow() {
    let twin = DigitalTwin::calibrated(Some(&pairs(&OFF_LINE_FIT)), Some(&off_line_held()), 0.8, 35000.0).unwrap();
    let n = 35000.0;
    let p_hat = K_OFF * n;
    let d = |p: f64| Observation::Dict(json!({"pressure": p, "rpm": n}));
    assert!((twin.evaluate(&d(p_hat)).unwrap().predicted_pressure_bar.unwrap() - 340.0).abs() < 1e-9);
    let up = twin.evaluate(&d(p_hat + 30.0)).unwrap().agreement.unwrap();
    let down = twin.evaluate(&d(p_hat - 30.0)).unwrap().agreement.unwrap();
    println!("calibrated boundary A+ {up:.17} A- {down:.17}");
    assert!((up - 0.7).abs() <= 1e-12);
    assert!((down - 0.7).abs() <= 1e-12);
    assert!(twin.evaluate(&d(p_hat + 30.001)).unwrap().agreement.unwrap() < 0.7);
    assert!((twin.residual_scale * twin.ref_chamber_pressure_bar - 100.0).abs() <= 1e-9);
    assert!(twin.evaluate(&d(p_hat + 100.0)).unwrap().agreement.unwrap().abs() <= 1e-12);
}

#[test]
fn dict_pairs_match_tuple_pairs() {
    let fit: Vec<PairItem> = OFF_LINE_FIT.iter().map(|(n, p)| PairItem::Dict(json!({"rpm": n, "pressure": p}))).collect();
    let held: Vec<PairItem> = off_line_held().iter().map(|it| match it { PairItem::Pair(n, p) => PairItem::Dict(json!({"turbopump_rpm": n, "chamber_pressure_bar": p})), _ => unreachable!() }).collect();
    assert_eq!(calibrate_default(Some(&fit), Some(&held), 0.8).unwrap(), calibrate_default(Some(&pairs(&OFF_LINE_FIT)), Some(&off_line_held()), 0.8).unwrap());
}

#[test]
fn no_held_out_fits_slope_and_keeps_design_scale() {
    let cal = calibrate_default(Some(&pairs(&OFF_LINE_FIT)), None, 1.0).unwrap();
    assert!((cal.slope_bar_per_rpm - K_OFF).abs() <= 1e-12 * K_OFF);
    assert_eq!(cal.residual_scale, 1.0);
    assert!(!cal.scale_updated);
    assert_eq!(cal.e_allow_bar, None);
    assert!(cal.scale_note.contains("no held-out"));
}

#[test]
fn no_calibration_keeps_design_values_exactly() {
    let twin = DigitalTwin::design();
    assert!(twin.calibration.is_none());
    assert_eq!(twin.ref_chamber_pressure_bar, 300.0);
    assert_eq!(twin.ref_turbopump_rpm, 35000.0);
    assert_eq!(twin.residual_scale, 1.0);
    let d = Observation::Dict(json!({"pressure": 310, "rpm": 34800}));
    assert_eq!(DigitalTwin::new(None, 300.0, 35000.0, 1.0, None).unwrap().evaluate(&d).unwrap(), twin.evaluate(&d).unwrap());
}

#[test]
fn removing_calibration_restores_foundation_model() {
    let twin = DigitalTwin::calibrated(Some(&pairs(&OFF_LINE_FIT)), Some(&off_line_held()), 0.8, 35000.0).unwrap();
    let restored = twin.without_calibration();
    let design = DigitalTwin::design();
    assert!(restored.calibration.is_none());
    assert_eq!(restored.ref_chamber_pressure_bar, 300.0);
    assert_eq!(restored.residual_scale, 1.0);
    for (p, n) in [(300.0, 35000.0), (390.0, 35000.0), (450.0, 35000.0), (310.0, 34800.0), (342.857, 40000.0)] {
        assert_eq!(restored.evaluate(&obs(Some(p), Some(n))).unwrap(), design.evaluate(&obs(Some(p), Some(n))).unwrap());
    }
}

#[test]
fn removing_calibration_restores_custom_design_values() {
    let base = DigitalTwin::new(None, 280.0, 35000.0, 0.9, None).unwrap();
    let cal = calibrate_default(Some(&pairs(&OFF_LINE_FIT)), Some(&off_line_held()), 0.8).unwrap();
    let twin = DigitalTwin::new(None, 280.0, 35000.0, 0.9, Some(cal)).unwrap();
    let d = Observation::Dict(json!({"pressure": 310, "rpm": 34800}));
    assert_eq!(twin.without_calibration().evaluate(&d).unwrap(), base.evaluate(&d).unwrap());
}

#[test]
fn invalid_calibration_input_is_refused() {
    let off = pairs(&OFF_LINE_FIT);
    let held = off_line_held();
    let cases: Vec<(Option<Vec<PairItem>>, Option<Vec<PairItem>>, f64)> = vec![
        (Some(vec![]), Some(held.clone()), 1.0),
        (None, Some(held.clone()), 1.0),
        (Some(off.clone()), Some(vec![]), 1.0),
        (Some(pairs(&[(0.0, 100.0)])), Some(held.clone()), 1.0),
        (Some(pairs(&[(-100.0, 100.0)])), Some(held.clone()), 1.0),
        (Some(pairs(&[(10000.0, f64::NAN)])), Some(held.clone()), 1.0),
        (Some(pairs(&[(f64::INFINITY, 100.0)])), Some(held.clone()), 1.0),
        (Some(pairs(&[(10000.0, -1.0)])), Some(held.clone()), 1.0),
        (Some(pairs(&[(10000.0, 0.0), (20000.0, 0.0)])), Some(held.clone()), 1.0),
        (Some(off.clone()), Some(pairs(&[(0.0, 10.0)])), 1.0),
        (Some(off.clone()), Some(pairs(&[(20000.0, f64::INFINITY)])), 1.0),
        (Some(off.clone()), Some(held.clone()), 0.0),
        (Some(off.clone()), Some(held.clone()), 1.5),
        (Some(off.clone()), Some(held.clone()), f64::NAN),
        (Some(vec![PairItem::Short]), Some(held.clone()), 1.0),
        (Some(vec![PairItem::Pair(json!("a"), json!(1.0))]), Some(held.clone()), 1.0),
        (Some(vec![PairItem::Dict(json!({"rpm": 10000.0}))]), Some(held.clone()), 1.0),
    ];
    assert_eq!(cases.len(), 17);
    for (i, (fit, h, c)) in cases.iter().enumerate() {
        assert!(calibrate_default(fit.as_deref(), h.as_deref(), *c).is_err(), "case {i}");
        assert!(DigitalTwin::calibrated(fit.as_deref(), h.as_deref(), *c, 35000.0).is_err(), "case {i}");
    }
}

#[test]
fn calibration_for_other_reference_speed_is_refused() {
    let cal = calibrate_twin(Some(&pairs(&OFF_LINE_FIT)), Some(&off_line_held()), 1.0, 30000.0, 1.0, 0.7, "x").unwrap();
    assert!((cal.ref_chamber_pressure_bar - K_OFF * 30000.0).abs() < 1e-9);
    assert!(DigitalTwin::new(None, 300.0, 35000.0, 1.0, Some(cal)).is_err());
}

#[test]
fn non_calibration_object_is_refused() {
    // Python rejects a dict at runtime by type; in Rust the calibration argument is typed as TwinCalibration,
    // so a dict cannot be passed. Nothing to run.
}

#[test]
fn default_label_does_not_claim_measured_data() {
    let cal = calibrate_default(Some(&pairs(&OFF_LINE_FIT)), Some(&off_line_held()), 1.0).unwrap();
    assert!(cal.data_label.contains("not verified as measured"));
}

#[test]
fn quantile_rejects_empty() {
    assert!(empirical_coverage_quantile(&[], 1.0).is_err());
}

#[test]
fn exact_slope_matches_python_random_fits() {
    let fits: Vec<(f64, Vec<(f64, f64)>)> = vec![
        (0.009881951516762159, vec![(7583.847961507659, 508.61280842540236), (38424.95632985409, 153.7863464179136), (25276.319267505107, 270.24514780845413), (32928.05566341538, 473.4452873301724)]),
        (0.005548814670472023, vec![(5599.11975193751, 17.98013843668178), (41952.49009207362, 260.227473675127), (38351.724040439156, 2.261525957315305), (22823.97250868527, 433.2024793721288)]),
        (0.004384025931196898, vec![(12209.34884225218, 567.2171466367995), (45169.94542296269, 19.323399837098567), (2246.847188679579, 325.30607120330444), (47018.30897614702, 229.34133837523925)]),
        (0.01463016431890528, vec![(11613.370459400056, 253.84782877404768), (2422.998591168529, 133.793308097548), (22456.492088878033, 297.99153258772856), (12421.13806262106, 139.2890583830496)]),
        (0.006630322535134861, vec![(11720.270829546742, 276.30247597690243), (15199.299114933792, 13.872333454279417), (42041.32080746607, 334.3161392688076), (32472.423783689832, 112.3578532709359)]),
    ];
    for (k, fit) in fits {
        let cal = calibrate_default(Some(&pairs(&fit)), None, 1.0).unwrap();
        println!("slope rust {:.17} python {:.17}", cal.slope_bar_per_rpm, k);
        assert_eq!(cal.slope_bar_per_rpm, k);
    }
}

#[test]
fn iso_round_trip() {
    let t = 1_800_000_000.123456;
    let s = iso_utc(t);
    println!("{s}");
    assert!((parse_iso(&s).unwrap() - t).abs() < 1e-6);
    let _: Option<Value> = None;
}
