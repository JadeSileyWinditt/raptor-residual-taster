"""
Lightweight telemetry adapter for the Raptor residual decision layer.

Accepts a simple JSON stream of sensor readings and feeds them through
the existing isolated-check / sensor path. Missing history remains never an error.
"""

import json
from datetime import datetime
from pathlib import Path
from typing import List, Dict, Optional

from raptor_residual import (
    EngineStack,
    SensorObservation,
    evaluate_sensors,
    isolated_check,
    update_with_gap,
    DecisionLog,
    DigitalTwin,
    now_utc,
)

TWIN = DigitalTwin()


def twin_agreement_for_event(ev: Dict) -> tuple:
    # Twin agreement for one telemetry event.

    # An explicit twin value in the event is an externally supplied agreement and
    # is used as given. Otherwise the agreement is computed by the digital twin from
    # the event's chamber pressure [bar] and turbopump speed [rpm]. If it cannot be
    # computed (a channel missing, or the engine not running) the agreement is
    # unknown and 0.0 is passed on, so no twin boost is credited.
    # Returns (agreement_used, source).
    if ev.get("twin") is not None:
        return float(ev["twin"]), "supplied"
    result = TWIN.evaluate(ev)
    if result.agreement is None:
        return 0.0, f"unknown ({result.status})"
    return result.agreement, "computed"



def load_stream(path: Path) -> List[Dict]:
    """Load a JSON list of sensor events."""
    data = json.loads(path.read_text())
    if not isinstance(data, list):
        raise ValueError("Telemetry stream must be a JSON list of events")
    return data


def apply_telemetry_stream(
    stack: EngineStack,
    events: List[Dict],
    log: Optional[DecisionLog] = None,
) -> EngineStack:
    """
    Apply a sequence of sensor events to the stack.
    Each event is a dict with at least:
      - engine_id
      - optional: pressure [bar], rpm, temp [degC], twin (externally supplied agreement), gap_hours
    When twin is absent, the digital twin computes the agreement from pressure and rpm.
    """
    for ev in events:
        engine_id = ev.get("engine_id") or ev.get("engine")
        if not engine_id:
            continue
        eng = stack.get_or_create(engine_id)

        # Optional explicit gap
        if "gap_hours" in ev and ev["gap_hours"]:
            update_with_gap(eng, gap_seconds=float(ev["gap_hours"]) * 3600)

        # Sensor reading. An absent channel is unknown, not nominal.
        def reading(key: str) -> Optional[float]:
            value = ev.get(key)
            return None if value is None else float(value)

        obs = SensorObservation(
            chamber_pressure_bar=reading("pressure"),
            turbopump_rpm=reading("rpm"),
            temperature_c=reading("temp"),
        )
        if obs.chamber_pressure_bar is None and obs.turbopump_rpm is None and obs.temperature_c is None:
            # No readings at all: nothing was observed, so no isolated check is credited.
            if log:
                log.append(eng, "telemetry", "no sensor readings; check not credited")
            continue
        anomaly, burn, reason = evaluate_sensors(obs)
        twin, twin_source = twin_agreement_for_event(ev)

        isolated_check(
            eng,
            observation_ok=not anomaly,
            digital_twin_agreement=twin,
            anomaly_detected=anomaly,
            burn_missing_increment=burn,
        )

        if log:
            log.append(eng, "telemetry", f"{reason}; twin={twin:.3f} ({twin_source})")

    return stack


def sample_stream() -> List[Dict]:
    """Small example stream for the taster."""
    return [
        {"engine_id": "R7", "pressure": 300, "rpm": 35000, "temp": 40, "twin": 0.85},
        {"engine_id": "R12", "gap_hours": 3.0, "pressure": 310, "rpm": 34800, "temp": 42},
        {"engine_id": "R5", "pressure": 450, "rpm": 35000, "temp": 40},
        {"engine_id": "R9", "pressure": 280, "rpm": 20000, "temp": 90},
        {"engine_id": "R20", "pressure": 305, "rpm": 35100, "temp": 41, "twin": 0.4},
    ]
