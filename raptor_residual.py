"""
Modular residual confidence verification for Raptor-style engines.

Explicit decision layer:
- Persistent residual confidence per engine
- Integrity field that only drops on clear anomaly or contradiction, and stays
  dropped until reset_after_static_fire() records a real static fire
- Missing history is never an error
- Isolated checks and DigitalTwin agreement can stand in for full static fire
- JSON persistence and multi-engine stack aggregation
"""

from __future__ import annotations

import math
from fractions import Fraction
import json
import os
from dataclasses import dataclass, field, asdict
from datetime import datetime, timezone
from typing import Optional, Dict, List, Tuple
from enum import Enum
from pathlib import Path


class IntegrityState(Enum):
    INTACT = "intact"
    DROPPED = "dropped"


@dataclass
class EngineResidual:
    engine_id: str
    residual_confidence: float = 1.0
    integrity: IntegrityState = IntegrityState.INTACT
    last_confirmation: Optional[datetime] = None
    burn_missing_box: float = 0.0
    burn_missing_limit: float = 1.0
    history_gaps: int = 0
    fire_threshold: float = 0.3
    decay_per_day: float = 0.04
    twin_boost_threshold: float = 0.7
    decayed_until: Optional[datetime] = None

    def to_dict(self) -> Dict:
        return {
            "engine_id": self.engine_id,
            "residual_confidence": self.residual_confidence,
            "integrity": self.integrity.value,
            "last_confirmation": self.last_confirmation.isoformat() if self.last_confirmation else None,
            "burn_missing_box": self.burn_missing_box,
            "burn_missing_limit": self.burn_missing_limit,
            "history_gaps": self.history_gaps,
            "fire_threshold": self.fire_threshold,
            "decay_per_day": self.decay_per_day,
            "twin_boost_threshold": self.twin_boost_threshold,
            "decayed_until": self.decayed_until.isoformat() if self.decayed_until else None,
        }

    @classmethod
    def from_dict(cls, data: Dict) -> "EngineResidual":
        last_conf = None
        if data.get("last_confirmation"):
            last_conf = datetime.fromisoformat(data["last_confirmation"])
        return cls(
            engine_id=data["engine_id"],
            residual_confidence=data.get("residual_confidence", 1.0),
            integrity=IntegrityState(data.get("integrity", "intact")),
            last_confirmation=last_conf,
            burn_missing_box=data.get("burn_missing_box", 0.0),
            burn_missing_limit=data.get("burn_missing_limit", 1.0),
            history_gaps=data.get("history_gaps", 0),
            fire_threshold=data.get("fire_threshold", 0.3),
            decay_per_day=data.get("decay_per_day", 0.04),
            twin_boost_threshold=data.get("twin_boost_threshold", 0.7),
            decayed_until=datetime.fromisoformat(data["decayed_until"]) if data.get("decayed_until") else None,
        )


def now_utc() -> datetime:
    return datetime.now(timezone.utc)


def update_with_gap(residual: EngineResidual, gap_seconds: float = 0.0) -> EngineResidual:
    residual.history_gaps += 1
    if gap_seconds > 3600:
        residual.residual_confidence = max(0.0, residual.residual_confidence - 0.05)
    return residual


def isolated_check(
    residual: EngineResidual,
    observation_ok: bool = True,
    digital_twin_agreement: float = 0.0,
    anomaly_detected: bool = False,
    burn_missing_increment: float = 0.0,
) -> EngineResidual:
    residual.last_confirmation = now_utc()
    residual.decayed_until = residual.last_confirmation
    if residual.integrity == IntegrityState.DROPPED:
        # A dropped engine stays dropped. Only reset_after_static_fire() clears it;
        # isolated checks cannot stand in for the static fire once integrity has dropped.
        residual.residual_confidence = 0.0
        return residual
    if anomaly_detected:
        residual.integrity = IntegrityState.DROPPED
        residual.residual_confidence = 0.0
        return residual
    residual.burn_missing_box += burn_missing_increment
    if residual.burn_missing_box > residual.burn_missing_limit:
        residual.integrity = IntegrityState.DROPPED
        residual.residual_confidence = 0.0
        return residual
    if digital_twin_agreement >= residual.twin_boost_threshold and observation_ok:
        residual.residual_confidence = min(1.0, residual.residual_confidence + 0.15)
    elif observation_ok:
        residual.residual_confidence = min(1.0, residual.residual_confidence + 0.05)
    else:
        residual.residual_confidence = max(0.0, residual.residual_confidence - 0.1)
    return residual


def apply_time_decay(residual: EngineResidual, now: Optional[datetime] = None) -> EngineResidual:
    if residual.integrity == IntegrityState.DROPPED or residual.last_confirmation is None:
        return residual
    now = now or now_utc()
    # Decay only the time not already decayed, so repeated calls do not double-count.
    start = residual.decayed_until or residual.last_confirmation
    elapsed_days = (now - start).total_seconds() / 86400.0
    if elapsed_days > 0:
        residual.residual_confidence = max(0.0, residual.residual_confidence - residual.decay_per_day * elapsed_days)
        residual.decayed_until = now
    return residual


def needs_full_static_fire(residual: EngineResidual) -> bool:
    return residual.integrity == IntegrityState.DROPPED or residual.residual_confidence < residual.fire_threshold


# Digital-twin reference point and normalisation (see docs/digital_twin_agreement.md).
# The reference is the centre of the taster's own nominal bands. It is a taster
# design value, not a measured Raptor operating point.
TWIN_REF_CHAMBER_PRESSURE_BAR = 300.0   # [bar]  centre of (250, 350) bar
TWIN_REF_TURBOPUMP_RPM = 35000.0        # [rpm]  centre of (30000, 40000) rpm
TWIN_RESIDUAL_SCALE = 1.0               # [-]    agreement reaches 0 when |residual| = 1.0 * p_ref


# ---------------------------------------------------------------------------
# Digital-twin calibration (see docs/digital_twin_calibration.md).
#
# Foundation model: p_hat(N) = k N, with k = p_ref / N_ref [bar/rpm].
# Upgrade: when paired readings (N_i, p_i) are supplied, k is the least-squares
# slope through the origin, k = sum(N_i p_i) / sum(N_i^2), and the residual
# scale s is set from held-out healthy residuals so that the existing boost
# band |p_obs - p_hat| <= (1 - 0.7) s p_ref equals e_allow.
# With no calibration data the twin keeps the design values exactly.
# ---------------------------------------------------------------------------

TWIN_BOOST_THRESHOLD = 0.7          # [-] existing decision threshold for the twin boost
TWIN_ZERO_RESIDUAL_REL_TOL = 1e-12  # [-] |e| <= tol * max(|p|, |k N|) counts as a zero residual


class TwinCalibrationError(ValueError):
    """Raised when supplied calibration data cannot be used. No value is invented."""


@dataclass(frozen=True)
class TwinCalibration:
    """Result of calibrating the twin from paired readings.

    slope_bar_per_rpm       [bar/rpm] k = sum(N_i p_i) / sum(N_i^2) over the fit pairs
    ref_turbopump_rpm       [rpm]     declared reference speed N_ref (kept from the design value)
    ref_chamber_pressure_bar [bar]    p_ref = k * N_ref
    residual_scale          [-]       s = e_allow / ((1 - 0.7) p_ref), or the design s when not updated
    scale_updated           True when s was computed from held-out residuals
    scale_note              why s was or was not updated
    coverage                [-]       stated share q in (0, 1] of held-out healthy residuals covered
    e_allow_bar             [bar]     empirical q-quantile of held-out |p_i - k N_i|; None if no held-out set
    held_out_abs_residuals_bar [bar]  sorted held-out absolute residuals
    n_fit, n_held_out       counts of pairs used
    data_label              caller's description of the data; default says it is not verified as measured
    """

    slope_bar_per_rpm: float
    ref_turbopump_rpm: float
    ref_chamber_pressure_bar: float
    residual_scale: float
    scale_updated: bool
    scale_note: str
    coverage: float
    e_allow_bar: Optional[float]
    held_out_abs_residuals_bar: Tuple[float, ...]
    n_fit: int
    n_held_out: int
    data_label: str


def _calibration_pairs(pairs, name: str) -> List[Tuple[float, float]]:
    """Validate paired readings. Each pair is (N_rpm, p_bar) or a dict with rpm/pressure keys."""
    if pairs is None:
        raise TwinCalibrationError(f"cannot calibrate: {name} is missing")
    if isinstance(pairs, (str, bytes, dict)):
        raise TwinCalibrationError(f"cannot calibrate: {name} must be a sequence of (rpm, pressure) pairs")
    try:
        items = list(pairs)
    except TypeError:
        raise TwinCalibrationError(f"cannot calibrate: {name} must be a sequence of (rpm, pressure) pairs")
    if not items:
        raise TwinCalibrationError(f"cannot calibrate: {name} is empty")
    out: List[Tuple[float, float]] = []
    for idx, item in enumerate(items):
        if isinstance(item, dict):
            n = item.get("turbopump_rpm", item.get("rpm"))
            p = item.get("chamber_pressure_bar", item.get("pressure"))
            if n is None or p is None:
                raise TwinCalibrationError(f"cannot calibrate: {name}[{idx}] is missing rpm or pressure")
        elif isinstance(item, (tuple, list)) and len(item) == 2:
            n, p = item
        else:
            raise TwinCalibrationError(f"cannot calibrate: {name}[{idx}] must be an (rpm, pressure) pair")
        if isinstance(n, bool) or isinstance(p, bool):
            raise TwinCalibrationError(f"cannot calibrate: {name}[{idx}] has a boolean reading")
        try:
            n = float(n)
            p = float(p)
        except (TypeError, ValueError):
            raise TwinCalibrationError(f"cannot calibrate: {name}[{idx}] has a non-numeric reading")
        if not math.isfinite(n) or not math.isfinite(p):
            raise TwinCalibrationError(f"cannot calibrate: {name}[{idx}] has a non-finite reading (N={n!r}, p={p!r})")
        if n <= 0:
            raise TwinCalibrationError(f"cannot calibrate: {name}[{idx}] has N = {n!r} rpm <= 0 (engine not running)")
        if p < 0:
            raise TwinCalibrationError(f"cannot calibrate: {name}[{idx}] has negative pressure {p!r} bar")
        out.append((n, p))
    return out


def empirical_coverage_quantile(values: List[float], coverage: float) -> float:
    """Smallest value v in `values` such that at least `coverage` of the values are <= v.

    With the values sorted v_(1) <= ... <= v_(m), return v_(j), j = ceil(coverage * m).
    This is the inverse empirical distribution function (empirical quantile).
    """
    m = len(values)
    if m == 0:
        raise TwinCalibrationError("cannot calibrate: no held-out residuals")
    ordered = sorted(values)
    j = math.ceil(coverage * m - 1e-9)
    j = min(max(j, 1), m)
    return ordered[j - 1]


def calibrate_twin(
    fit_pairs,
    held_out_pairs=None,
    coverage: float = 1.0,
    ref_turbopump_rpm: float = TWIN_REF_TURBOPUMP_RPM,
    design_residual_scale: float = TWIN_RESIDUAL_SCALE,
    boost_threshold: float = TWIN_BOOST_THRESHOLD,
    data_label: str = "supplied paired readings, not verified as measured engine data",
) -> TwinCalibration:
    """Fit the twin slope and residual scale from paired readings.

    fit_pairs       healthy paired readings (N_i [rpm], p_i [bar]) used to fit k
    held_out_pairs  healthy paired readings not used in the fit, used for e_allow;
                    if None, k is fitted and s stays at design_residual_scale
    coverage        stated share q in (0, 1]; e_allow is the smallest held-out
                    absolute residual that is >= at least q of them
    """
    if isinstance(coverage, bool) or not isinstance(coverage, (int, float)) or not math.isfinite(coverage) \
            or not 0.0 < coverage <= 1.0:
        raise TwinCalibrationError(f"cannot calibrate: coverage must be in (0, 1], got {coverage!r}")
    for label, value in (("reference speed", ref_turbopump_rpm), ("design residual scale", design_residual_scale)):
        if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value) or value <= 0:
            raise TwinCalibrationError(f"cannot calibrate: {label} must be positive and finite, got {value!r}")
    if not isinstance(boost_threshold, (int, float)) or not math.isfinite(boost_threshold) \
            or not 0.0 <= boost_threshold < 1.0:
        raise TwinCalibrationError(f"cannot calibrate: boost threshold must be in [0, 1), got {boost_threshold!r}")

    fit = _calibration_pairs(fit_pairs, "fit_pairs")
    # Exact rational sums of the stored readings, rounded once to float, so a fit
    # that should recover a slope is not moved by intermediate rounding.
    sum_np_exact = sum((Fraction(n) * Fraction(p) for n, p in fit), Fraction(0))
    sum_nn_exact = sum((Fraction(n) * Fraction(n) for n, _ in fit), Fraction(0))
    if sum_nn_exact <= 0:
        raise TwinCalibrationError("cannot calibrate: sum of N^2 is zero")
    try:
        k = float(sum_np_exact / sum_nn_exact)
    except OverflowError:
        raise TwinCalibrationError("cannot calibrate: fitted slope is not finite")
    if not math.isfinite(k) or k <= 0.0:
        raise TwinCalibrationError(f"cannot calibrate: fitted slope k = {k!r} bar/rpm is not positive")
    p_ref = k * ref_turbopump_rpm
    if not math.isfinite(p_ref) or p_ref <= 0.0:
        raise TwinCalibrationError("cannot calibrate: calibrated reference pressure is not positive and finite")

    s = float(design_residual_scale)
    updated = False
    e_allow: Optional[float] = None
    residuals: Tuple[float, ...] = ()
    n_held = 0
    if held_out_pairs is None:
        note = "no held-out readings supplied; residual scale kept at the design value"
    else:
        held = _calibration_pairs(held_out_pairs, "held_out_pairs")
        n_held = len(held)
        abs_res = []
        for n, p in held:
            p_hat = k * n
            e = abs(p - p_hat)
            if e <= TWIN_ZERO_RESIDUAL_REL_TOL * max(abs(p), abs(p_hat)):
                e = 0.0
            abs_res.append(e)
        residuals = tuple(sorted(abs_res))
        e_allow = empirical_coverage_quantile(abs_res, float(coverage))
        if e_allow == 0.0:
            # s = 0 would make A = 1 - |r| / s undefined. Keep the design scale.
            note = "e_allow is zero (held-out readings lie on the fitted line at this coverage); residual scale kept at the design value"
        else:
            s_new = e_allow / ((1.0 - boost_threshold) * p_ref)
            if not math.isfinite(s_new) or s_new <= 0.0:
                raise TwinCalibrationError("cannot calibrate: computed residual scale is not positive and finite")
            s = s_new
            updated = True
            note = "residual scale computed from held-out healthy residuals"

    return TwinCalibration(
        slope_bar_per_rpm=k,
        ref_turbopump_rpm=float(ref_turbopump_rpm),
        ref_chamber_pressure_bar=p_ref,
        residual_scale=s,
        scale_updated=updated,
        scale_note=note,
        coverage=float(coverage),
        e_allow_bar=e_allow,
        held_out_abs_residuals_bar=residuals,
        n_fit=len(fit),
        n_held_out=n_held,
        data_label=str(data_label),
    )



@dataclass(frozen=True)
class TwinResult:
    """Digital-twin agreement between the reduced-order model and the observed sensors.

    agreement              [-]    A in [0, 1]; None when it cannot be computed (a channel missing
                                  or the engine not running, N <= 0)
    status                 "computed" | "not_running" | "missing_pressure" | "missing_rpm" | "missing_both"
    chamber_pressure_bar   [bar]  observed chamber pressure
    turbopump_rpm          [rpm]  observed turbopump speed
    predicted_pressure_bar [bar]  model pressure p_hat = p_ref * N / N_ref
    residual_bar           [bar]  p_obs - p_hat
    normalised_residual    [-]    r = (p_obs - p_hat) / p_ref
    """

    agreement: Optional[float]
    status: str
    chamber_pressure_bar: Optional[float] = None
    turbopump_rpm: Optional[float] = None
    predicted_pressure_bar: Optional[float] = None
    residual_bar: Optional[float] = None
    normalised_residual: Optional[float] = None


class DigitalTwin:
    """Reduced-order digital twin: predicts chamber pressure from turbopump speed.

    Model. For a turbopump of fixed geometry the pump affinity laws give a volume
    flow Q proportional to shaft speed N (Q / (N D^3) constant at similar operating
    points; e.g. Dixon and Hall, Fluid Mechanics and Thermodynamics of
    Turbomachinery). For a choked nozzle the chamber pressure is proportional to
    mass flow, m_dot = p_c A_t / c* (Sutton and Biblarz, Rocket Propulsion
    Elements). With propellant density and c* approximately constant along the
    operating line,

        p_c  proportional to  m_dot  proportional to  N,

    so the twin is the straight line through the origin fixed by one reference point,

        p_hat_c(N) = p_ref * N / N_ref                       [bar].

    Agreement. With the residual normalised by the reference pressure,

        r = (p_obs - p_hat_c(N_obs)) / p_ref                 [-],
        A = max(0, 1 - |r| / s),   s = TWIN_RESIDUAL_SCALE   [-],

    A = 1 when the observed pressure equals the model, and A falls linearly to 0
    when the pressure residual reaches s * p_ref. With s = 1 and p_ref = 300 bar,
    A >= 0.7 exactly when |p_obs - p_hat_c| <= 90 bar.

    The temperature channel (-50..120 C) is not a combustion temperature (chamber
    gas is thousands of kelvin), so it has no model link here and is not used.

    Missing data is unknown, never agreement: if either channel is missing, or
    N <= 0 (engine not running), agreement is None and callers must not boost.
    """

    def __init__(
        self,
        fixed_agreement: Optional[float] = None,
        ref_chamber_pressure_bar: float = TWIN_REF_CHAMBER_PRESSURE_BAR,
        ref_turbopump_rpm: float = TWIN_REF_TURBOPUMP_RPM,
        residual_scale: float = TWIN_RESIDUAL_SCALE,
        calibration: Optional[TwinCalibration] = None,
    ):
        if not ref_chamber_pressure_bar > 0 or not ref_turbopump_rpm > 0 or not residual_scale > 0:
            raise ValueError("twin reference pressure, reference speed and residual scale must be positive")
        if fixed_agreement is not None and not 0.0 <= fixed_agreement <= 1.0:
            raise ValueError("fixed_agreement must be in [0, 1]")
        self.fixed_agreement = fixed_agreement
        self.ref_chamber_pressure_bar = float(ref_chamber_pressure_bar)
        self.ref_turbopump_rpm = float(ref_turbopump_rpm)
        self.residual_scale = float(residual_scale)
        self._design_ref_chamber_pressure_bar = self.ref_chamber_pressure_bar
        self._design_residual_scale = self.residual_scale
        # Calibration is used only when a TwinCalibration is supplied. Otherwise the
        # design values and the original arithmetic are kept exactly.
        self.calibration: Optional[TwinCalibration] = None
        self.slope_bar_per_rpm = self.ref_chamber_pressure_bar / self.ref_turbopump_rpm
        if calibration is not None:
            if not isinstance(calibration, TwinCalibration):
                raise TypeError("calibration must be a TwinCalibration from calibrate_twin()")
            if calibration.ref_turbopump_rpm != self.ref_turbopump_rpm:
                raise ValueError("calibration was made for a different reference speed")
            self.calibration = calibration
            self.slope_bar_per_rpm = calibration.slope_bar_per_rpm
            self.ref_chamber_pressure_bar = calibration.ref_chamber_pressure_bar
            self.residual_scale = calibration.residual_scale

    @classmethod
    def calibrated(
        cls,
        fit_pairs,
        held_out_pairs=None,
        coverage: float = 1.0,
        ref_turbopump_rpm: float = TWIN_REF_TURBOPUMP_RPM,
        data_label: str = "supplied paired readings, not verified as measured engine data",
    ) -> "DigitalTwin":
        """Twin using k and s fitted from paired readings. Raises TwinCalibrationError if they cannot be fitted."""
        cal = calibrate_twin(
            fit_pairs,
            held_out_pairs=held_out_pairs,
            coverage=coverage,
            ref_turbopump_rpm=ref_turbopump_rpm,
            data_label=data_label,
        )
        return cls(ref_turbopump_rpm=ref_turbopump_rpm, calibration=cal)

    def without_calibration(self) -> "DigitalTwin":
        """Foundation twin: design p_ref, N_ref and s, with any calibration removed."""
        return DigitalTwin(
            fixed_agreement=self.fixed_agreement,
            ref_chamber_pressure_bar=self._design_ref_chamber_pressure_bar,
            ref_turbopump_rpm=self.ref_turbopump_rpm,
            residual_scale=self._design_residual_scale,
        )

    @staticmethod
    def _reading(observation, *names: str) -> Optional[float]:
        if observation is None:
            return None
        for name in names:
            value = observation.get(name) if isinstance(observation, dict) else getattr(observation, name, None)
            if value is not None:
                value = float(value)
                if not math.isfinite(value):
                    raise ValueError(f"{name} must be finite, got {value!r}")
                return value
        return None

    def evaluate(self, observation=None) -> TwinResult:
        """Full twin result for a SensorObservation or a dict with pressure/rpm keys."""
        p = self._reading(observation, "chamber_pressure_bar", "pressure")
        n = self._reading(observation, "turbopump_rpm", "rpm")
        if p is not None and p < 0:
            raise ValueError(f"chamber pressure must be non-negative, got {p!r} bar")
        if p is None or n is None:
            status = "missing_both" if p is None and n is None else ("missing_pressure" if p is None else "missing_rpm")
            return TwinResult(None, status, p, n)
        if n <= 0:
            return TwinResult(None, "not_running", p, n)
        # Same expression with or without calibration. When a calibration recovers
        # the design reference pressure, the prediction is bit-identical to the design model.
        # p_ref / N_ref = k, so this is p_hat = k N.
        predicted = self.ref_chamber_pressure_bar * n / self.ref_turbopump_rpm
        residual = p - predicted
        r = residual / self.ref_chamber_pressure_bar
        agreement = max(0.0, 1.0 - abs(r) / self.residual_scale)
        return TwinResult(agreement, "computed", p, n, predicted, residual, r)

    def agreement(self, engine_id: str, observation=None) -> Optional[float]:
        """Agreement in [0, 1], or None when it cannot be computed from the observation.

        engine_id is kept for callers; the model is the same for every engine of
        the same type. fixed_agreement returns an externally supplied value.
        """
        if self.fixed_agreement is not None:
            return self.fixed_agreement
        return self.evaluate(observation).agreement


@dataclass
class SensorObservation:
    chamber_pressure_bar: Optional[float] = None
    turbopump_rpm: Optional[float] = None
    temperature_c: Optional[float] = None
    chamber_pressure_range: tuple = (250.0, 350.0)
    turbopump_rpm_range: tuple = (30000.0, 40000.0)
    temperature_range: tuple = (-50.0, 120.0)


HARD_LIMIT_MARGIN = 0.2


def hard_limits(low: float, high: float, margin: float = HARD_LIMIT_MARGIN) -> Tuple[float, float]:
    """Hard (anomaly) limits that sit ``margin`` beyond each soft bound, in the bound's own units.

        hard_low  = low  - margin * |low|
        hard_high = high + margin * |high|

    For positive bounds this equals the earlier low * 0.8 / high * 1.2, so the
    pressure and turbopump limits are unchanged. For a negative lower bound
    (e.g. -50 C) the earlier low * 0.8 gave -40 C, *inside* the soft band; this
    form gives -60 C, outside it. The ordering hard_low <= low <= high <= hard_high
    holds for any signs. Note the margin is relative to the bound's numerical
    value, so for an offset scale such as Celsius it depends on where zero sits.
    """
    if high < low:
        raise ValueError("soft range must satisfy low <= high")
    if margin < 0:
        raise ValueError("margin must be non-negative")
    return low - margin * abs(low), high + margin * abs(high)


def evaluate_sensors(obs: SensorObservation) -> tuple:
    reasons = []
    anomaly = False
    burn = 0.0

    def check(name: str, value: Optional[float], low: float, high: float):
        nonlocal anomaly, burn
        if value is None:
            return
        hard_low, hard_high = hard_limits(low, high)
        if value < hard_low or value > hard_high:
            anomaly = True
            reasons.append(f"{name} hard limit")
        elif value < low or value > high:
            burn += 0.2
            reasons.append(f"{name} soft limit")

    check("chamber_pressure", obs.chamber_pressure_bar, *obs.chamber_pressure_range)
    check("turbopump_rpm", obs.turbopump_rpm, *obs.turbopump_rpm_range)
    check("temperature", obs.temperature_c, *obs.temperature_range)

    reason = "; ".join(reasons) if reasons else "all sensors nominal"
    return anomaly, burn, reason


def reset_after_static_fire(residual: EngineResidual) -> EngineResidual:
    residual.integrity = IntegrityState.INTACT
    residual.residual_confidence = 1.0
    residual.burn_missing_box = 0.0
    residual.last_confirmation = now_utc()
    residual.decayed_until = residual.last_confirmation
    return residual


@dataclass
class DecisionEvent:
    timestamp: str
    engine_id: str
    action: str
    detail: str
    residual_after: float
    integrity_after: str
    force_fire: bool

    def to_dict(self) -> Dict:
        return asdict(self)


class DecisionLog:
    def __init__(self, path: str | Path = "decisions.jsonl"):
        self.path = Path(path)

    def append(self, residual: EngineResidual, action: str, detail: str) -> None:
        event = DecisionEvent(
            timestamp=now_utc().isoformat(),
            engine_id=residual.engine_id,
            action=action,
            detail=detail,
            residual_after=round(residual.residual_confidence, 4),
            integrity_after=residual.integrity.value,
            force_fire=needs_full_static_fire(residual),
        )
        with self.path.open("a") as f:
            f.write(json.dumps(event.to_dict()) + "\n")

    def recent(self, n: int = 20) -> List[Dict]:
        if not self.path.exists():
            return []
        lines = self.path.read_text().strip().splitlines()
        return [json.loads(line) for line in lines[-n:]]


@dataclass
class EngineStack:
    """Engines of one vehicle stack and the stack-level static-fire decision.

    Two rules, kept separate:

    * Engine level: every engine for which ``needs_full_static_fire(engine)`` is
      true is listed by ``engines_requiring_fire()`` and must be fired; this is
      never waived.
    * Stack level: the whole stack needs a full static fire when the number of
      healthy engines falls below the floor,
      ``effective_min_healthy = min(min_healthy, total_engines)``.
      The default 30 matches a 33-engine stack tolerating three engines out.
      Capping at the stack size means a stack smaller than the floor needs every
      engine healthy (the strictest reading), instead of always failing.
    """

    engines: Dict[str, EngineResidual] = field(default_factory=dict)
    min_healthy: int = 30

    def get_or_create(self, engine_id: str) -> EngineResidual:
        if engine_id not in self.engines:
            self.engines[engine_id] = EngineResidual(engine_id=engine_id)
        return self.engines[engine_id]

    def healthy_count(self) -> int:
        return sum(1 for eng in self.engines.values() if not needs_full_static_fire(eng))

    def effective_min_healthy(self) -> int:
        return min(self.min_healthy, len(self.engines))

    def needs_full_static_fire(self) -> bool:
        """True when healthy engines < effective floor. Per-engine fires: ``engines_requiring_fire``."""
        if not self.engines:
            return False
        return self.healthy_count() < self.effective_min_healthy()

    def engines_requiring_fire(self) -> List[str]:
        return [eid for eid, eng in self.engines.items() if needs_full_static_fire(eng)]

    def summary(self) -> Dict:
        return {
            "total_engines": len(self.engines),
            "healthy_engines": self.healthy_count(),
            "min_healthy": self.effective_min_healthy(),
            "requires_full_static_fire": self.needs_full_static_fire(),
            "engines_requiring_fire": self.engines_requiring_fire(),
            "min_residual": min((e.residual_confidence for e in self.engines.values()), default=1.0),
        }

    def to_dict(self) -> Dict:
        return {eid: eng.to_dict() for eid, eng in self.engines.items()}

    @classmethod
    def from_dict(cls, data: Dict) -> "EngineStack":
        stack = cls()
        for eid, eng_data in data.items():
            stack.engines[eid] = EngineResidual.from_dict(eng_data)
        return stack

    def save(self, path: str | Path) -> None:
        path = Path(path)
        tmp = path.with_name(path.name + ".tmp")
        tmp.write_text(json.dumps(self.to_dict(), indent=2))
        os.replace(tmp, path)

    @classmethod
    def load(cls, path: str | Path) -> "EngineStack":
        path = Path(path)
        if not path.exists():
            return cls()
        return cls.from_dict(json.loads(path.read_text()))
