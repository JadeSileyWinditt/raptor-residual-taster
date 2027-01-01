//! Port of raptor_residual.py and telemetry.py (Raptor residual taster).
//! Same equations, constants and decisions as the Python.

use serde_json::Value;
use std::path::{Path, PathBuf};

pub const TWIN_REF_CHAMBER_PRESSURE_BAR: f64 = 300.0;
pub const TWIN_REF_TURBOPUMP_RPM: f64 = 35000.0;
pub const TWIN_RESIDUAL_SCALE: f64 = 1.0;
pub const TWIN_BOOST_THRESHOLD: f64 = 0.7;
pub const TWIN_ZERO_RESIDUAL_REL_TOL: f64 = 1e-12;
pub const HARD_LIMIT_MARGIN: f64 = 0.2;

pub fn py_round(x: f64, n: usize) -> f64 {
    format!("{:.*}", n, x).parse().unwrap()
}

// ------------------------------------------------------------ exact rationals of f64

#[derive(Clone, Debug, PartialEq)]
struct Big(Vec<u32>); // little-endian limbs, no leading zeros

impl Big {
    fn zero() -> Self { Big(vec![]) }
    fn from_u128(mut v: u128) -> Self {
        let mut l = Vec::new();
        while v > 0 { l.push((v & 0xffff_ffff) as u32); v >>= 32; }
        Big(l)
    }
    fn is_zero(&self) -> bool { self.0.is_empty() }
    fn mul(&self, o: &Big) -> Big {
        if self.is_zero() || o.is_zero() { return Big::zero(); }
        let mut r = vec![0u64; self.0.len() + o.0.len()];
        for (i, a) in self.0.iter().enumerate() {
            let mut carry = 0u64;
            for (j, b) in o.0.iter().enumerate() {
                let cur = r[i + j] + (*a as u64) * (*b as u64) + carry;
                r[i + j] = cur & 0xffff_ffff;
                carry = cur >> 32;
            }
            let mut k = i + o.0.len();
            while carry > 0 { let cur = r[k] + carry; r[k] = cur & 0xffff_ffff; carry = cur >> 32; k += 1; }
        }
        let mut out: Vec<u32> = r.iter().map(|x| *x as u32).collect();
        while out.last() == Some(&0) { out.pop(); }
        Big(out)
    }
    fn add(&self, o: &Big) -> Big {
        let n = self.0.len().max(o.0.len());
        let mut out = Vec::with_capacity(n + 1);
        let mut carry = 0u64;
        for i in 0..n {
            let a = *self.0.get(i).unwrap_or(&0) as u64;
            let b = *o.0.get(i).unwrap_or(&0) as u64;
            let s = a + b + carry;
            out.push((s & 0xffff_ffff) as u32);
            carry = s >> 32;
        }
        if carry > 0 { out.push(carry as u32); }
        Big(out)
    }
    fn shl_bits(&self, bits: u32) -> Big {
        if self.is_zero() { return Big::zero(); }
        let limbs = (bits / 32) as usize;
        let rem = bits % 32;
        let mut out = vec![0u32; limbs];
        let mut carry = 0u64;
        for l in &self.0 {
            let v = ((*l as u64) << rem) | carry;
            out.push((v & 0xffff_ffff) as u32);
            carry = v >> 32;
        }
        if carry > 0 { out.push(carry as u32); }
        Big(out)
    }
    fn bit_len(&self) -> usize {
        match self.0.last() {
            None => 0,
            Some(t) => (self.0.len() - 1) * 32 + (32 - t.leading_zeros() as usize),
        }
    }
    fn bit(&self, i: usize) -> bool {
        let limb = i / 32;
        limb < self.0.len() && (self.0[limb] >> (i % 32)) & 1 == 1
    }
    fn cmp(&self, o: &Big) -> std::cmp::Ordering {
        if self.0.len() != o.0.len() { return self.0.len().cmp(&o.0.len()); }
        for i in (0..self.0.len()).rev() {
            if self.0[i] != o.0[i] { return self.0[i].cmp(&o.0[i]); }
        }
        std::cmp::Ordering::Equal
    }
    fn sub(&self, o: &Big) -> Big {
        // self >= o
        let mut out = Vec::with_capacity(self.0.len());
        let mut borrow = 0i64;
        for i in 0..self.0.len() {
            let a = self.0[i] as i64;
            let b = *o.0.get(i).unwrap_or(&0) as i64;
            let mut d = a - b - borrow;
            if d < 0 { d += 1 << 32; borrow = 1; } else { borrow = 0; }
            out.push(d as u32);
        }
        while out.last() == Some(&0) { out.pop(); }
        Big(out)
    }
    /// Rounded-to-nearest, ties-to-even conversion of self * 2^exp2 to f64.
    fn to_f64_scaled(&self, exp2: i32) -> f64 {
        if self.is_zero() { return 0.0; }
        let bits = self.bit_len();
        // value = m * 2^(bits-53) * 2^exp2 where m is the top 53 bits, possibly rounded
        if bits <= 53 {
            let mut v = 0f64;
            for i in (0..bits).rev() { v = v * 2.0 + if self.bit(i) { 1.0 } else { 0.0 }; }
            return v * pow2(exp2);
        }
        let drop = bits - 53;
        let mut m: u64 = 0;
        for i in (drop..bits).rev() { m = (m << 1) | if self.bit(i) { 1 } else { 0 }; }
        let round_bit = self.bit(drop - 1);
        let sticky = (0..drop - 1).any(|i| self.bit(i));
        if round_bit && (sticky || m & 1 == 1) { m += 1; }
        let mut e = exp2 + drop as i32;
        if m == (1u64 << 53) { m >>= 1; e += 1; }
        (m as f64) * pow2(e)
    }
}

fn pow2(e: i32) -> f64 {
    // exact for the exponent range used
    let mut r = 1.0f64;
    let mut k = e;
    while k > 0 { let s = k.min(1000); r *= (2f64).powi(s); k -= s; }
    while k < 0 { let s = (-k).min(1000); r /= (2f64).powi(s); k += s; }
    r
}

/// Signed dyadic rational: sign * mant * 2^exp.
#[derive(Clone, Debug)]
struct Dyadic { neg: bool, mant: Big, exp: i32 }

fn dyadic(x: f64) -> Dyadic {
    let bits = x.to_bits();
    let neg = bits >> 63 == 1;
    let bexp = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    let (mant, exp) = if bexp == 0 { (frac, -1074) } else { (frac | (1u64 << 52), bexp - 1075) };
    Dyadic { neg: neg && mant != 0, mant: Big::from_u128(mant as u128), exp }
}

/// Exact sum of products a_i * b_i, rounded once to f64 (Python Fraction arithmetic then float()).
fn exact_sum_products(pairs: &[(f64, f64)]) -> f64 {
    let terms: Vec<Dyadic> = pairs.iter().map(|(a, b)| {
        let (x, y) = (dyadic(*a), dyadic(*b));
        Dyadic { neg: x.neg != y.neg, mant: x.mant.mul(&y.mant), exp: x.exp + y.exp }
    }).collect();
    let min_exp = terms.iter().filter(|t| !t.mant.is_zero()).map(|t| t.exp).min().unwrap_or(0);
    let mut pos = Big::zero();
    let mut neg = Big::zero();
    for t in &terms {
        if t.mant.is_zero() { continue; }
        let shifted = t.mant.shl_bits((t.exp - min_exp) as u32);
        if t.neg { neg = neg.add(&shifted); } else { pos = pos.add(&shifted); }
    }
    match pos.cmp(&neg) {
        std::cmp::Ordering::Equal => 0.0,
        std::cmp::Ordering::Greater => pos.sub(&neg).to_f64_scaled(min_exp),
        std::cmp::Ordering::Less => -neg.sub(&pos).to_f64_scaled(min_exp),
    }
}

/// Python float(Fraction(a) / Fraction(b)) for positive b: exact quotient rounded once.
fn exact_ratio(num: f64, den: f64) -> f64 {
    // long division in binary to 60 bits plus sticky, then round
    let a = dyadic(num);
    let b = dyadic(den);
    if a.mant.is_zero() { return 0.0; }
    // quotient = a.mant / b.mant * 2^(a.exp - b.exp)
    let mut rem = a.mant.clone();
    let mut q = Big::zero();
    let mut produced = 0;
    // integer part
    let mut int_bits = Vec::new();
    // compute by shifting: do bit by bit division
    let bl = b.mant.bit_len();
    let _ = bl;
    // Build quotient bits: q = floor(rem / b) then fractional bits
    // integer division via binary long division
    let nbits = rem.bit_len();
    let mut cur = Big::zero();
    for i in (0..nbits).rev() {
        cur = cur.shl_bits(1);
        if rem.bit(i) { cur = cur.add(&Big::from_u128(1)); }
        if cur.cmp(&b.mant) != std::cmp::Ordering::Less {
            cur = cur.sub(&b.mant);
            int_bits.push(true);
        } else {
            int_bits.push(false);
        }
    }
    for bit in &int_bits { q = q.shl_bits(1); if *bit { q = q.add(&Big::from_u128(1)); } }
    rem = cur;
    while produced < 80 {
        rem = rem.shl_bits(1);
        q = q.shl_bits(1);
        if rem.cmp(&b.mant) != std::cmp::Ordering::Less {
            rem = rem.sub(&b.mant);
            q = q.add(&Big::from_u128(1));
        }
        produced += 1;
    }
    let _ = q.bit_len();
    let v = q.to_f64_scaled(a.exp - b.exp - produced);
    if a.neg != b.neg { -v } else { v }
}

// ------------------------------------------------------------ residuals

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum IntegrityState { Intact, Dropped }
impl IntegrityState {
    pub fn value(&self) -> &'static str { match self { IntegrityState::Intact => "intact", IntegrityState::Dropped => "dropped" } }
}

/// Timestamps are stored as seconds since the Unix epoch (UTC), as Python datetimes.
#[derive(Clone, Debug)]
pub struct EngineResidual {
    pub engine_id: String,
    pub residual_confidence: f64,
    pub integrity: IntegrityState,
    pub last_confirmation: Option<f64>,
    pub burn_missing_box: f64,
    pub burn_missing_limit: f64,
    pub history_gaps: i64,
    pub fire_threshold: f64,
    pub decay_per_day: f64,
    pub twin_boost_threshold: f64,
    pub decayed_until: Option<f64>,
}
impl EngineResidual {
    pub fn new(engine_id: &str) -> Self {
        Self { engine_id: engine_id.into(), residual_confidence: 1.0, integrity: IntegrityState::Intact, last_confirmation: None, burn_missing_box: 0.0, burn_missing_limit: 1.0, history_gaps: 0, fire_threshold: 0.3, decay_per_day: 0.04, twin_boost_threshold: 0.7, decayed_until: None }
    }
    pub fn with_confidence(engine_id: &str, c: f64) -> Self {
        Self { residual_confidence: c, ..Self::new(engine_id) }
    }
    pub fn to_dict(&self) -> Value {
        serde_json::json!({
            "engine_id": self.engine_id,
            "residual_confidence": self.residual_confidence,
            "integrity": self.integrity.value(),
            "last_confirmation": self.last_confirmation.map(iso_utc),
            "burn_missing_box": self.burn_missing_box,
            "burn_missing_limit": self.burn_missing_limit,
            "history_gaps": self.history_gaps,
            "fire_threshold": self.fire_threshold,
            "decay_per_day": self.decay_per_day,
            "twin_boost_threshold": self.twin_boost_threshold,
            "decayed_until": self.decayed_until.map(iso_utc),
        })
    }
    pub fn from_dict(d: &Value) -> EngineResidual {
        let f = |k: &str, dv: f64| d.get(k).and_then(|v| v.as_f64()).unwrap_or(dv);
        EngineResidual {
            engine_id: d["engine_id"].as_str().unwrap_or("").into(),
            residual_confidence: f("residual_confidence", 1.0),
            integrity: if d.get("integrity").and_then(|v| v.as_str()).unwrap_or("intact") == "dropped" { IntegrityState::Dropped } else { IntegrityState::Intact },
            last_confirmation: d.get("last_confirmation").and_then(|v| v.as_str()).and_then(parse_iso),
            burn_missing_box: f("burn_missing_box", 0.0),
            burn_missing_limit: f("burn_missing_limit", 1.0),
            history_gaps: d.get("history_gaps").and_then(|v| v.as_i64()).unwrap_or(0),
            fire_threshold: f("fire_threshold", 0.3),
            decay_per_day: f("decay_per_day", 0.04),
            twin_boost_threshold: f("twin_boost_threshold", 0.7),
            decayed_until: d.get("decayed_until").and_then(|v| v.as_str()).and_then(parse_iso),
        }
    }
}

pub fn now_utc() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64()
}

/// ISO 8601 UTC like Python datetime.isoformat(): YYYY-MM-DDTHH:MM:SS[.ffffff]+00:00
pub fn iso_utc(t: f64) -> String {
    let secs = t.floor();
    let mut micros = ((t - secs) * 1e6).round() as i64;
    let mut s = secs as i64;
    if micros >= 1_000_000 { micros -= 1_000_000; s += 1; }
    let days = s.div_euclid(86400);
    let sod = s.rem_euclid(86400);
    // civil from days (Howard Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let base = format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", y, m, d, sod / 3600, (sod % 3600) / 60, sod % 60);
    if micros != 0 { format!("{base}.{micros:06}+00:00") } else { format!("{base}+00:00") }
}

pub fn parse_iso(s: &str) -> Option<f64> {
    let s = s.strip_suffix("+00:00").or_else(|| s.strip_suffix("Z")).unwrap_or(s);
    let (date, time) = s.split_once('T')?;
    let dp: Vec<i64> = date.split('-').map(|x| x.parse().ok()).collect::<Option<Vec<i64>>>()?;
    if dp.len() != 3 { return None; }
    let (y, m, d) = (dp[0], dp[1], dp[2]);
    let (hms, frac) = match time.split_once('.') { Some((a, b)) => (a, format!("0.{b}").parse::<f64>().ok()?), None => (time, 0.0) };
    let tp: Vec<i64> = hms.split(':').map(|x| x.parse().ok()).collect::<Option<Vec<i64>>>()?;
    if tp.len() != 3 { return None; }
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some((days * 86400 + tp[0] * 3600 + tp[1] * 60 + tp[2]) as f64 + frac)
}

pub fn update_with_gap(residual: &mut EngineResidual, gap_seconds: f64) {
    residual.history_gaps += 1;
    if gap_seconds > 3600.0 {
        residual.residual_confidence = 0.0f64.max(residual.residual_confidence - 0.05);
    }
}

pub fn isolated_check(residual: &mut EngineResidual, observation_ok: bool, digital_twin_agreement: f64, anomaly_detected: bool, burn_missing_increment: f64) {
    let now = now_utc();
    residual.last_confirmation = Some(now);
    residual.decayed_until = residual.last_confirmation;
    if residual.integrity == IntegrityState::Dropped {
        residual.residual_confidence = 0.0;
        return;
    }
    if anomaly_detected {
        residual.integrity = IntegrityState::Dropped;
        residual.residual_confidence = 0.0;
        return;
    }
    residual.burn_missing_box += burn_missing_increment;
    if residual.burn_missing_box > residual.burn_missing_limit {
        residual.integrity = IntegrityState::Dropped;
        residual.residual_confidence = 0.0;
        return;
    }
    if digital_twin_agreement >= residual.twin_boost_threshold && observation_ok {
        residual.residual_confidence = 1.0f64.min(residual.residual_confidence + 0.15);
    } else if observation_ok {
        residual.residual_confidence = 1.0f64.min(residual.residual_confidence + 0.05);
    } else {
        residual.residual_confidence = 0.0f64.max(residual.residual_confidence - 0.1);
    }
}

pub fn apply_time_decay(residual: &mut EngineResidual, now: Option<f64>) {
    if residual.integrity == IntegrityState::Dropped || residual.last_confirmation.is_none() {
        return;
    }
    let now = now.unwrap_or_else(now_utc);
    let start = residual.decayed_until.or(residual.last_confirmation).unwrap();
    let elapsed_days = (now - start) / 86400.0;
    if elapsed_days > 0.0 {
        residual.residual_confidence = 0.0f64.max(residual.residual_confidence - residual.decay_per_day * elapsed_days);
        residual.decayed_until = Some(now);
    }
}

pub fn needs_full_static_fire(residual: &EngineResidual) -> bool {
    residual.integrity == IntegrityState::Dropped || residual.residual_confidence < residual.fire_threshold
}

pub fn reset_after_static_fire(residual: &mut EngineResidual) {
    residual.integrity = IntegrityState::Intact;
    residual.residual_confidence = 1.0;
    residual.burn_missing_box = 0.0;
    let now = now_utc();
    residual.last_confirmation = Some(now);
    residual.decayed_until = residual.last_confirmation;
}

// ------------------------------------------------------------ calibration

#[derive(Clone, Debug, PartialEq)]
pub struct TwinCalibration {
    pub slope_bar_per_rpm: f64,
    pub ref_turbopump_rpm: f64,
    pub ref_chamber_pressure_bar: f64,
    pub residual_scale: f64,
    pub scale_updated: bool,
    pub scale_note: String,
    pub coverage: f64,
    pub e_allow_bar: Option<f64>,
    pub held_out_abs_residuals_bar: Vec<f64>,
    pub n_fit: usize,
    pub n_held_out: usize,
    pub data_label: String,
}

/// A calibration input item: a pair, a dict, or something invalid.
#[derive(Clone, Debug)]
pub enum PairItem {
    Pair(Value, Value),
    Short,
    Dict(Value),
    Other,
}
impl PairItem {
    pub fn nums(n: f64, p: f64) -> Self { PairItem::Pair(Value::from(n), Value::from(p)) }
}

fn num_reading(v: &Value) -> Result<f64, &'static str> {
    match v {
        Value::Bool(_) => Err("boolean"),
        Value::Number(n) => n.as_f64().ok_or("non-numeric"),
        Value::String(s) => s.trim().parse::<f64>().map_err(|_| "non-numeric"),
        _ => Err("non-numeric"),
    }
}

fn calibration_pairs(pairs: Option<&[PairItem]>, name: &str) -> Result<Vec<(f64, f64)>, String> {
    let items = pairs.ok_or(format!("cannot calibrate: {name} is missing"))?;
    if items.is_empty() {
        return Err(format!("cannot calibrate: {name} is empty"));
    }
    let mut out = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let (n, p) = match item {
            PairItem::Dict(d) => {
                let n = d.get("turbopump_rpm").filter(|v| !v.is_null()).or_else(|| d.get("rpm"));
                let p = d.get("chamber_pressure_bar").filter(|v| !v.is_null()).or_else(|| d.get("pressure"));
                match (n, p) {
                    (Some(n), Some(p)) if !n.is_null() && !p.is_null() => (n.clone(), p.clone()),
                    _ => return Err(format!("cannot calibrate: {name}[{idx}] is missing rpm or pressure")),
                }
            }
            PairItem::Pair(n, p) => (n.clone(), p.clone()),
            PairItem::Short | PairItem::Other => return Err(format!("cannot calibrate: {name}[{idx}] must be an (rpm, pressure) pair")),
        };
        if n.is_boolean() || p.is_boolean() {
            return Err(format!("cannot calibrate: {name}[{idx}] has a boolean reading"));
        }
        let (n, p) = match (num_reading(&n), num_reading(&p)) {
            (Ok(a), Ok(b)) => (a, b),
            _ => return Err(format!("cannot calibrate: {name}[{idx}] has a non-numeric reading")),
        };
        if !n.is_finite() || !p.is_finite() {
            return Err(format!("cannot calibrate: {name}[{idx}] has a non-finite reading (N={n:?}, p={p:?})"));
        }
        if n <= 0.0 {
            return Err(format!("cannot calibrate: {name}[{idx}] has N = {n:?} rpm <= 0 (engine not running)"));
        }
        if p < 0.0 {
            return Err(format!("cannot calibrate: {name}[{idx}] has negative pressure {p:?} bar"));
        }
        out.push((n, p));
    }
    Ok(out)
}

pub fn empirical_coverage_quantile(values: &[f64], coverage: f64) -> Result<f64, String> {
    let m = values.len();
    if m == 0 {
        return Err("cannot calibrate: no held-out residuals".into());
    }
    let mut ordered = values.to_vec();
    ordered.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut j = (coverage * m as f64 - 1e-9).ceil() as i64;
    j = j.max(1).min(m as i64);
    Ok(ordered[(j - 1) as usize])
}

pub fn calibrate_twin(fit_pairs: Option<&[PairItem]>, held_out_pairs: Option<&[PairItem]>, coverage: f64, ref_turbopump_rpm: f64, design_residual_scale: f64, boost_threshold: f64, data_label: &str) -> Result<TwinCalibration, String> {
    if !coverage.is_finite() || !(0.0 < coverage && coverage <= 1.0) {
        return Err(format!("cannot calibrate: coverage must be in (0, 1], got {coverage:?}"));
    }
    for (label, value) in [("reference speed", ref_turbopump_rpm), ("design residual scale", design_residual_scale)] {
        if !value.is_finite() || value <= 0.0 {
            return Err(format!("cannot calibrate: {label} must be positive and finite, got {value:?}"));
        }
    }
    if !boost_threshold.is_finite() || !(0.0 <= boost_threshold && boost_threshold < 1.0) {
        return Err(format!("cannot calibrate: boost threshold must be in [0, 1), got {boost_threshold:?}"));
    }
    let fit = calibration_pairs(fit_pairs, "fit_pairs")?;
    let np: Vec<(f64, f64)> = fit.clone();
    let nn: Vec<(f64, f64)> = fit.iter().map(|(n, _)| (*n, *n)).collect();
    let sum_np = exact_sum_products(&np);
    let sum_nn = exact_sum_products(&nn);
    if sum_nn <= 0.0 {
        return Err("cannot calibrate: sum of N^2 is zero".into());
    }
    let k = exact_ratio(sum_np, sum_nn);
    if !k.is_finite() || k <= 0.0 {
        return Err(format!("cannot calibrate: fitted slope k = {k:?} bar/rpm is not positive"));
    }
    let p_ref = k * ref_turbopump_rpm;
    if !p_ref.is_finite() || p_ref <= 0.0 {
        return Err("cannot calibrate: calibrated reference pressure is not positive and finite".into());
    }
    let mut s = design_residual_scale;
    let mut updated = false;
    let mut e_allow = None;
    let mut residuals: Vec<f64> = Vec::new();
    let mut n_held = 0;
    let note;
    if held_out_pairs.is_none() {
        note = "no held-out readings supplied; residual scale kept at the design value".to_string();
    } else {
        let held = calibration_pairs(held_out_pairs, "held_out_pairs")?;
        n_held = held.len();
        let mut abs_res = Vec::new();
        for (n, p) in held {
            let p_hat = k * n;
            let mut e = (p - p_hat).abs();
            if e <= TWIN_ZERO_RESIDUAL_REL_TOL * p.abs().max(p_hat.abs()) {
                e = 0.0;
            }
            abs_res.push(e);
        }
        residuals = abs_res.clone();
        residuals.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let ea = empirical_coverage_quantile(&abs_res, coverage)?;
        e_allow = Some(ea);
        if ea == 0.0 {
            note = "e_allow is zero (held-out readings lie on the fitted line at this coverage); residual scale kept at the design value".to_string();
        } else {
            let s_new = ea / ((1.0 - boost_threshold) * p_ref);
            if !s_new.is_finite() || s_new <= 0.0 {
                return Err("cannot calibrate: computed residual scale is not positive and finite".into());
            }
            s = s_new;
            updated = true;
            note = "residual scale computed from held-out healthy residuals".to_string();
        }
    }
    Ok(TwinCalibration {
        slope_bar_per_rpm: k,
        ref_turbopump_rpm,
        ref_chamber_pressure_bar: p_ref,
        residual_scale: s,
        scale_updated: updated,
        scale_note: note,
        coverage,
        e_allow_bar: e_allow,
        held_out_abs_residuals_bar: residuals,
        n_fit: fit.len(),
        n_held_out: n_held,
        data_label: data_label.into(),
    })
}

pub fn calibrate_default(fit: Option<&[PairItem]>, held: Option<&[PairItem]>, coverage: f64) -> Result<TwinCalibration, String> {
    calibrate_twin(fit, held, coverage, TWIN_REF_TURBOPUMP_RPM, TWIN_RESIDUAL_SCALE, TWIN_BOOST_THRESHOLD, "supplied paired readings, not verified as measured engine data")
}

// ------------------------------------------------------------ twin

#[derive(Clone, Debug, PartialEq)]
pub struct TwinResult {
    pub agreement: Option<f64>,
    pub status: String,
    pub chamber_pressure_bar: Option<f64>,
    pub turbopump_rpm: Option<f64>,
    pub predicted_pressure_bar: Option<f64>,
    pub residual_bar: Option<f64>,
    pub normalised_residual: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct SensorObservation {
    pub chamber_pressure_bar: Option<f64>,
    pub turbopump_rpm: Option<f64>,
    pub temperature_c: Option<f64>,
    pub chamber_pressure_range: Option<(f64, f64)>,
    pub turbopump_rpm_range: Option<(f64, f64)>,
    pub temperature_range: Option<(f64, f64)>,
}

#[derive(Clone, Debug)]
pub enum Observation {
    None,
    Sensor(SensorObservation),
    Dict(Value),
}

#[derive(Clone, Debug)]
pub struct DigitalTwin {
    pub fixed_agreement: Option<f64>,
    pub ref_chamber_pressure_bar: f64,
    pub ref_turbopump_rpm: f64,
    pub residual_scale: f64,
    design_ref_chamber_pressure_bar: f64,
    design_residual_scale: f64,
    pub calibration: Option<TwinCalibration>,
    pub slope_bar_per_rpm: f64,
}

impl DigitalTwin {
    pub fn new(fixed_agreement: Option<f64>, ref_chamber_pressure_bar: f64, ref_turbopump_rpm: f64, residual_scale: f64, calibration: Option<TwinCalibration>) -> Result<Self, String> {
        if !(ref_chamber_pressure_bar > 0.0) || !(ref_turbopump_rpm > 0.0) || !(residual_scale > 0.0) {
            return Err("twin reference pressure, reference speed and residual scale must be positive".into());
        }
        if let Some(f) = fixed_agreement {
            if !(0.0..=1.0).contains(&f) {
                return Err("fixed_agreement must be in [0, 1]".into());
            }
        }
        let mut t = DigitalTwin {
            fixed_agreement,
            ref_chamber_pressure_bar,
            ref_turbopump_rpm,
            residual_scale,
            design_ref_chamber_pressure_bar: ref_chamber_pressure_bar,
            design_residual_scale: residual_scale,
            calibration: None,
            slope_bar_per_rpm: ref_chamber_pressure_bar / ref_turbopump_rpm,
        };
        if let Some(c) = calibration {
            if c.ref_turbopump_rpm != t.ref_turbopump_rpm {
                return Err("calibration was made for a different reference speed".into());
            }
            t.slope_bar_per_rpm = c.slope_bar_per_rpm;
            t.ref_chamber_pressure_bar = c.ref_chamber_pressure_bar;
            t.residual_scale = c.residual_scale;
            t.calibration = Some(c);
        }
        Ok(t)
    }
    pub fn design() -> Self {
        Self::new(None, TWIN_REF_CHAMBER_PRESSURE_BAR, TWIN_REF_TURBOPUMP_RPM, TWIN_RESIDUAL_SCALE, None).unwrap()
    }
    pub fn calibrated(fit: Option<&[PairItem]>, held: Option<&[PairItem]>, coverage: f64, ref_turbopump_rpm: f64) -> Result<Self, String> {
        let cal = calibrate_twin(fit, held, coverage, ref_turbopump_rpm, TWIN_RESIDUAL_SCALE, TWIN_BOOST_THRESHOLD, "supplied paired readings, not verified as measured engine data")?;
        Self::new(None, TWIN_REF_CHAMBER_PRESSURE_BAR, ref_turbopump_rpm, TWIN_RESIDUAL_SCALE, Some(cal))
    }
    pub fn without_calibration(&self) -> DigitalTwin {
        DigitalTwin::new(self.fixed_agreement, self.design_ref_chamber_pressure_bar, self.ref_turbopump_rpm, self.design_residual_scale, None).unwrap()
    }
    fn reading(obs: &Observation, names: &[&str]) -> Result<Option<f64>, String> {
        for name in names {
            let v = match obs {
                Observation::None => None,
                Observation::Sensor(s) => match *name {
                    "chamber_pressure_bar" | "pressure" => s.chamber_pressure_bar,
                    "turbopump_rpm" | "rpm" => s.turbopump_rpm,
                    _ => None,
                },
                Observation::Dict(d) => d.get(*name).filter(|v| !v.is_null()).and_then(|v| v.as_f64()),
            };
            if let Some(v) = v {
                if !v.is_finite() {
                    return Err(format!("{name} must be finite, got {v:?}"));
                }
                return Ok(Some(v));
            }
        }
        Ok(None)
    }
    pub fn evaluate(&self, obs: &Observation) -> Result<TwinResult, String> {
        let p = Self::reading(obs, &["chamber_pressure_bar", "pressure"])?;
        let n = Self::reading(obs, &["turbopump_rpm", "rpm"])?;
        if let Some(p) = p {
            if p < 0.0 {
                return Err(format!("chamber pressure must be non-negative, got {p:?} bar"));
            }
        }
        let partial = |status: &str| TwinResult { agreement: None, status: status.into(), chamber_pressure_bar: p, turbopump_rpm: n, predicted_pressure_bar: None, residual_bar: None, normalised_residual: None };
        let (p, n) = match (p, n) {
            (Some(p), Some(n)) => (p, n),
            (p, n) => {
                let status = if p.is_none() && n.is_none() { "missing_both" } else if p.is_none() { "missing_pressure" } else { "missing_rpm" };
                return Ok(partial(status));
            }
        };
        if n <= 0.0 {
            return Ok(partial("not_running"));
        }
        let predicted = self.ref_chamber_pressure_bar * n / self.ref_turbopump_rpm;
        let residual = p - predicted;
        let r = residual / self.ref_chamber_pressure_bar;
        let agreement = 0.0f64.max(1.0 - r.abs() / self.residual_scale);
        Ok(TwinResult { agreement: Some(agreement), status: "computed".into(), chamber_pressure_bar: Some(p), turbopump_rpm: Some(n), predicted_pressure_bar: Some(predicted), residual_bar: Some(residual), normalised_residual: Some(r) })
    }
    pub fn agreement(&self, _engine_id: &str, obs: &Observation) -> Result<Option<f64>, String> {
        if self.fixed_agreement.is_some() {
            return Ok(self.fixed_agreement);
        }
        Ok(self.evaluate(obs)?.agreement)
    }
}

// ------------------------------------------------------------ sensors

pub fn hard_limits(low: f64, high: f64, margin: f64) -> Result<(f64, f64), String> {
    if high < low { return Err("soft range must satisfy low <= high".into()); }
    if margin < 0.0 { return Err("margin must be non-negative".into()); }
    Ok((low - margin * low.abs(), high + margin * high.abs()))
}

pub fn evaluate_sensors(obs: &SensorObservation) -> (bool, f64, String) {
    let mut reasons: Vec<String> = Vec::new();
    let mut anomaly = false;
    let mut burn = 0.0;
    let mut check = |name: &str, value: Option<f64>, range: (f64, f64)| {
        let Some(value) = value else { return };
        let (low, high) = range;
        let (hard_low, hard_high) = hard_limits(low, high, HARD_LIMIT_MARGIN).unwrap();
        if value < hard_low || value > hard_high {
            anomaly = true;
            reasons.push(format!("{name} hard limit"));
        } else if value < low || value > high {
            burn += 0.2;
            reasons.push(format!("{name} soft limit"));
        }
    };
    check("chamber_pressure", obs.chamber_pressure_bar, obs.chamber_pressure_range.unwrap_or((250.0, 350.0)));
    check("turbopump_rpm", obs.turbopump_rpm, obs.turbopump_rpm_range.unwrap_or((30000.0, 40000.0)));
    check("temperature", obs.temperature_c, obs.temperature_range.unwrap_or((-50.0, 120.0)));
    let reason = if reasons.is_empty() { "all sensors nominal".to_string() } else { reasons.join("; ") };
    (anomaly, burn, reason)
}

// ------------------------------------------------------------ log and stack

pub struct DecisionLog {
    pub path: PathBuf,
}
impl DecisionLog {
    pub fn new(path: impl AsRef<Path>) -> Self { Self { path: path.as_ref().to_path_buf() } }
    pub fn append(&self, residual: &EngineResidual, action: &str, detail: &str) -> std::io::Result<()> {
        use std::io::Write;
        let event = serde_json::json!({
            "timestamp": iso_utc(now_utc()),
            "engine_id": residual.engine_id,
            "action": action,
            "detail": detail,
            "residual_after": py_round(residual.residual_confidence, 4),
            "integrity_after": residual.integrity.value(),
            "force_fire": needs_full_static_fire(residual),
        });
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&self.path)?;
        writeln!(f, "{}", serde_json::to_string(&event).unwrap())
    }
    pub fn recent(&self, n: usize) -> Vec<Value> {
        if !self.path.exists() { return Vec::new(); }
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        let lines: Vec<&str> = text.trim().split('\n').filter(|l| !l.is_empty()).collect();
        let start = lines.len().saturating_sub(n);
        lines[start..].iter().map(|l| serde_json::from_str(l).unwrap()).collect()
    }
}

#[derive(Clone, Debug)]
pub struct EngineStack {
    pub engines: Vec<(String, EngineResidual)>,
    pub min_healthy: usize,
}
impl Default for EngineStack {
    fn default() -> Self { Self { engines: Vec::new(), min_healthy: 30 } }
}
impl EngineStack {
    pub fn index(&self, id: &str) -> Option<usize> { self.engines.iter().position(|(k, _)| k == id) }
    pub fn get(&self, id: &str) -> &EngineResidual { &self.engines[self.index(id).unwrap()].1 }
    pub fn get_mut(&mut self, id: &str) -> &mut EngineResidual { let i = self.index(id).unwrap(); &mut self.engines[i].1 }
    pub fn get_or_create(&mut self, engine_id: &str) -> &mut EngineResidual {
        let i = match self.index(engine_id) {
            Some(i) => i,
            None => { self.engines.push((engine_id.into(), EngineResidual::new(engine_id))); self.engines.len() - 1 }
        };
        &mut self.engines[i].1
    }
    pub fn healthy_count(&self) -> usize {
        self.engines.iter().filter(|(_, e)| !needs_full_static_fire(e)).count()
    }
    pub fn effective_min_healthy(&self) -> usize {
        self.min_healthy.min(self.engines.len())
    }
    pub fn needs_full_static_fire(&self) -> bool {
        if self.engines.is_empty() { return false; }
        self.healthy_count() < self.effective_min_healthy()
    }
    pub fn engines_requiring_fire(&self) -> Vec<String> {
        self.engines.iter().filter(|(_, e)| needs_full_static_fire(e)).map(|(k, _)| k.clone()).collect()
    }
    pub fn to_dict(&self) -> Value {
        let mut m = serde_json::Map::new();
        for (k, e) in &self.engines { m.insert(k.clone(), e.to_dict()); }
        Value::Object(m)
    }
    pub fn from_dict(d: &Value) -> EngineStack {
        let mut s = EngineStack::default();
        if let Some(o) = d.as_object() {
            for (k, v) in o { s.engines.push((k.clone(), EngineResidual::from_dict(v))); }
        }
        s
    }
    pub fn save(&self, path: impl AsRef<Path>) -> std::io::Result<()> {
        let path = path.as_ref();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let tmp = path.with_file_name(format!("{name}.tmp"));
        std::fs::write(&tmp, serde_json::to_string_pretty(&self.to_dict()).unwrap())?;
        std::fs::rename(&tmp, path)
    }
    pub fn load(path: impl AsRef<Path>) -> EngineStack {
        let path = path.as_ref();
        if !path.exists() { return EngineStack::default(); }
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        EngineStack::from_dict(&v)
    }
}

// ------------------------------------------------------------ telemetry

pub fn twin_agreement_for_event(ev: &Value) -> (f64, String) {
    if let Some(t) = ev.get("twin").filter(|v| !v.is_null()) {
        return (t.as_f64().unwrap(), "supplied".into());
    }
    let result = DigitalTwin::design().evaluate(&Observation::Dict(ev.clone())).unwrap();
    match result.agreement {
        None => (0.0, format!("unknown ({})", result.status)),
        Some(a) => (a, "computed".into()),
    }
}

pub fn apply_telemetry_stream(stack: &mut EngineStack, events: &[Value], log: Option<&DecisionLog>) {
    for ev in events {
        let engine_id = ev.get("engine_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
            .or_else(|| ev.get("engine").and_then(|v| v.as_str()).filter(|s| !s.is_empty()));
        let Some(engine_id) = engine_id.map(|s| s.to_string()) else { continue };
        stack.get_or_create(&engine_id);
        if let Some(g) = ev.get("gap_hours") {
            let truthy = match g { Value::Null => false, Value::Bool(b) => *b, Value::Number(n) => n.as_f64() != Some(0.0), _ => true };
            if truthy {
                update_with_gap(stack.get_mut(&engine_id), g.as_f64().unwrap() * 3600.0);
            }
        }
        let reading = |key: &str| ev.get(key).filter(|v| !v.is_null()).and_then(|v| v.as_f64());
        let obs = SensorObservation { chamber_pressure_bar: reading("pressure"), turbopump_rpm: reading("rpm"), temperature_c: reading("temp"), ..Default::default() };
        if obs.chamber_pressure_bar.is_none() && obs.turbopump_rpm.is_none() && obs.temperature_c.is_none() {
            if let Some(l) = log { let _ = l.append(stack.get(&engine_id), "telemetry", "no sensor readings; check not credited"); }
            continue;
        }
        let (anomaly, burn, reason) = evaluate_sensors(&obs);
        let (twin, twin_source) = twin_agreement_for_event(ev);
        isolated_check(stack.get_mut(&engine_id), !anomaly, twin, anomaly, burn);
        if let Some(l) = log {
            let _ = l.append(stack.get(&engine_id), "telemetry", &format!("{reason}; twin={twin:.3} ({twin_source})"));
        }
    }
}

pub fn sample_stream() -> Vec<Value> {
    vec![
        serde_json::json!({"engine_id": "R7", "pressure": 300, "rpm": 35000, "temp": 40, "twin": 0.85}),
        serde_json::json!({"engine_id": "R12", "gap_hours": 3.0, "pressure": 310, "rpm": 34800, "temp": 42}),
        serde_json::json!({"engine_id": "R5", "pressure": 450, "rpm": 35000, "temp": 40}),
        serde_json::json!({"engine_id": "R9", "pressure": 280, "rpm": 20000, "temp": 90}),
        serde_json::json!({"engine_id": "R20", "pressure": 305, "rpm": 35100, "temp": 41, "twin": 0.4}),
    ]
}
