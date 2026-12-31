# Digital twin agreement: definition, derivation and checks

Status: the maths passed on the software. Ground tests on the development computer only; not proof for orbit.

## What changed

Before, `DigitalTwin.agreement(engine_id)` returned `0.75 + (sha256(engine_id) mod 20 − 10)/100`,
a fixed pseudo-random number in [0.65, 0.84] set by the engine name. It compared no model with
any measurement. It is replaced by an agreement computed from a reduced-order model and the
observed sensors.

## Symbols and units

| Symbol | Meaning | Unit |
|---|---|---|
| p_obs | observed chamber pressure | bar |
| N_obs | observed turbopump shaft speed | rpm (revolutions per minute) |
| p_ref | reference chamber pressure, 300 bar | bar |
| N_ref | reference turbopump speed, 35 000 rpm | rpm |
| p_hat | chamber pressure predicted by the twin at N_obs | bar |
| r | normalised residual (p_obs − p_hat) / p_ref | dimensionless |
| s | residual scale, 1.0 | dimensionless |
| A | twin agreement | dimensionless, in [0, 1] |

1 bar = 10^5 Pa. Pressure enters only as a ratio, so the unit cancels; bar is kept to match the sensor channel.

## Model

1. Pump affinity laws. For a turbopump of fixed geometry at similar operating points, the volume
   flow scales with shaft speed: Q / (N D^3) is constant, so Q is proportional to N
   (Dixon and Hall, *Fluid Mechanics and Thermodynamics of Turbomachinery*, similarity laws for pumps).
2. Choked nozzle. The chamber mass flow is m_dot = p_c A_t / c*, so at constant throat area and
   characteristic velocity c*, p_c is proportional to m_dot
   (Sutton and Biblarz, *Rocket Propulsion Elements*, nozzle flow and c*).
3. With propellant density approximately constant, m_dot is proportional to Q, hence to N. Combining:

       p_c is proportional to N.

   One reference point fixes the constant, and the line passes through the origin (no flow, no
   chamber pressure above ambient, in this idealisation):

       p_hat(N) = p_ref · N / N_ref        [bar]

## Agreement

    r = (p_obs − p_hat(N_obs)) / p_ref                   [-]
    A = max(0, 1 − |r| / s),   s = 1                     [-]

A = 1 when the measurement lies on the model line. A falls linearly with the size of the
residual and reaches 0 when |p_obs − p_hat| = s · p_ref = 300 bar. The existing decision rule
boosts residual confidence when A ≥ 0.7, which is equivalent to

    |p_obs − p_hat(N_obs)| ≤ (1 − 0.7) · s · p_ref = 0.3 · 300 bar = 90 bar.

The boundary is inclusive: A = 0.7 exactly at ±90 bar gets the boost.

## Reference point

p_ref = 300 bar and N_ref = 35 000 rpm are the centres of the taster's own nominal bands
(250–350 bar and 30 000–40 000 rpm). They are taster design values, not measured Raptor
operating points. s = 1 is a chosen normalisation. All three are unvalidated design parameters,
as are the 0.7 threshold and the nominal bands themselves.

## Missing or invalid data

- Pressure or rpm missing: A is unknown (None). The callers pass 0.0 on, so no twin boost is
  credited. Unknown is never treated as agreement, in line with "a missing sensor channel is
  treated as unknown".
- N_obs ≤ 0 (engine not running): the ratio model does not describe a stopped engine, so A is unknown.
- Negative pressure, or NaN/infinite readings: rejected with ValueError.
- A `twin` value supplied in a telemetry event or with `--twin` is an external agreement and is
  used as given (unchanged behaviour).

## Assumptions and limits

- Single shaft speed stands for the propellant flow. A full-flow staged-combustion engine has
  separate fuel and oxidiser turbopumps; if only one speed is measured, the model assumes the
  mixture ratio stays constant along the operating line.
- Density and c* are taken as constant. Real c* varies with mixture ratio and chamber temperature,
  so the true line is not exactly straight or exactly through the reference ratio.
- Throttle transients, start-up and shutdown are not modelled.
- The temperature channel (−50 to 120 °C) is not a combustion temperature and is not used.
- Not calibrated against engine telemetry. Validation against reference test data is still needed
  before the agreement can be relied on for flight decisions.

## Known-value checks (tests/test_residual.py)

| p_obs [bar] | N_obs [rpm] | p_hat [bar] | r [-] | A [-] |
|---|---|---|---|---|
| 300 | 35 000 | 300 | 0 | 1.0 |
| 390 | 35 000 | 300 | +0.3 | 0.7 |
| 210 | 35 000 | 300 | −0.3 | 0.7 |
| 390.3 | 35 000 | 300 | +0.301 | 0.699 |
| 450 | 35 000 | 300 | +0.5 | 0.5 |
| 600 | 35 000 | 300 | +1.0 | 0.0 |
| 700 | 35 000 | 300 | +1.333 | 0.0 (floored) |
| 342.857 | 40 000 | 342.857 | 0 | 1.0 |
| 300 | 40 000 | 342.857 | −0.14286 | 0.85714 |
| 310 | 34 800 | 298.286 | +0.03905 | 0.96095 |

Decision check: an engine at residual confidence 0.5 goes to 0.65 with A = 0.7 (twin boost +0.15)
and to 0.55 with A = 0.699 (ordinary check +0.05).

Prepared with assistance from Grok
