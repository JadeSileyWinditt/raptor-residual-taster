# Raptor Residual Decision Layer — Controlled Taster

One-command demonstration of a restart-safe residual confidence decision layer for Raptor-style engines.

## Core idea

- Persistent residual confidence per engine
- Integrity field drops only on clear anomaly or contradiction, and stays dropped until a real static fire is recorded (`reset`)
- **Missing history is never an error**; a missing sensor channel is treated as unknown, never as a nominal reading
- While integrity is intact, isolated checks + DigitalTwin agreement (≥ 0.7) raise residual confidence and can stand in for a full static fire
- Engine-level rule: every engine that needs a static fire is listed and must be fired.
- Stack-level rule: the whole stack needs a full static fire when healthy engines fall below the floor, min(30, stack size) by default (30 of 33 tolerates three engines out; a smaller stack needs every engine healthy).
- Sensor limits: readings outside the normal range add a soft burn; readings more than 20 % of the bound beyond it (low − 0.2·|low|, high + 0.2·|high|) are hard anomalies.

## Run the taster

```bash
bash setup_and_run.sh
```

Requirements: Bash and Python 3.10 or newer (`python3` or `python` on PATH). There are no third-party packages.

It initialises a clean 33-engine stack, applies a short scenario (twin boost, gap, anomaly, hard-limit sensor reading), and prints the stack decision together with a recent decision log.

## Tests

```bash
pip install pytest
pytest -q
```

Two tests are marked `xfail`: they record threshold questions that are under review and are not yet decided.

## Telemetry example

A sample sensor stream is included (`sample_stream.json`).  
The adapter accepts simple JSON events and feeds them through the same isolated-check path (`python3 demo.py telemetry sample_stream.json`).

## License

Copyright © 2026 Jade Siley-Winditt. All rights reserved.

This taster is provided for evaluation only.  
The full implementation is **not open source**.  
Commercial licenses are available — contact jadeavsileywinditt@gmail.com for terms.

## Release Date

Prototype release scheduled for January 1, 2027.
