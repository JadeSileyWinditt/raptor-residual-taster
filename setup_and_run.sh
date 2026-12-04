#!/usr/bin/env bash
# One-command taster for the Raptor residual decision layer.
# Creates a fresh stack, runs a short scenario, and prints the decision.

set -e
cd "$(dirname "$0")"

PY=$(command -v python3 || command -v python || true)
if [ -z "$PY" ]; then
  echo "Python 3 is required (python3 or python on PATH)." >&2
  exit 1
fi

echo "=== Raptor Residual — one-command taster ==="
echo "Initialising clean 33-engine stack..."
"$PY" demo.py init

echo
echo "--- Scenario ---"
"$PY" demo.py check R7 --twin 0.85
"$PY" demo.py gap R12 --hours 4
"$PY" demo.py anomaly R5
"$PY" demo.py sensors R9 --pressure 450 --rpm 35000 --temp 40

echo
echo "--- Stack decision ---"
"$PY" demo.py status -v

echo
echo "--- Recent decision log ---"
"$PY" demo.py log -n 6

echo
"$PY" demo.py report
echo
echo "Taster complete. Full static fire is required because of the anomaly and hard-limit sensor reading."
echo "Files written: stack.json  decisions.jsonl  report.json"
