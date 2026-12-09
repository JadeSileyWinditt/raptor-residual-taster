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
rm -f stack.json decisions.jsonl report.json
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
"$PY" -c "
import json
d = json.load(open('report.json'))['stack_decision']
stack = 'REQUIRED' if d['requires_full_static_fire'] else 'not required'
print(f\"Taster complete. Stack full static fire: {stack} ({d['healthy_engines']} healthy, floor {d['min_healthy']}).\")
if d['engines_requiring_fire']:
    print('Engines requiring their own static fire: ' + ', '.join(d['engines_requiring_fire']))
"
echo "Files written: stack.json  decisions.jsonl  report.json"
