# Digital twin calibration: derivation, coverage and ground-test results

Status: the calibration method was merged to main on 28 December 2026 at 6244e5e, after the known-value checks held and Jade said "If the maths work then yes". Ground tests on this computer only; not proof for orbit. Not a measured Raptor calibration. The design-value label stays until paired measured pressure and speed readings are supplied.

This note is on `main` of `JadeSileyWinditt/raptor-residual-taster`. The earlier public release `v0.1.2-taster` points at `44bddad`.

## Foundation

From the pump affinity laws and a choked nozzle, chamber pressure is proportional to turbopump shaft speed (see `docs/digital_twin_agreement.md`):

    p_hat(N) = k N,    k = p_ref / N_ref        [bar],  k in bar/rpm

Design values, unchanged: p_ref = 300 bar, N_ref = 35 000 rpm, s = 1. These are the centres of the taster's own nominal bands, not measured Raptor operating points.

    k_design = 300 / 35000 = 0.008571428571428572 bar/rpm

## Upgrade: slope from paired readings

For paired healthy readings (N_i, p_i), N_i > 0, the slope through the origin that minimises sum_i (p_i - k N_i)^2 follows from d/dk of that sum set to zero:

    -2 sum_i N_i (p_i - k N_i) = 0
    k = sum_i (N_i p_i) / sum_i (N_i^2)          [bar/rpm]

If every pair lies on one line through the origin, p_i = k_true N_i, then k = k_true.

The declared reference speed is kept, and the matching reference pressure is

    p_ref = k N_ref                              [bar]

The sums are formed exactly from the stored floating-point readings (rational arithmetic) and rounded once to float. A plain floating-point sum put the design-line fit one unit in the last place low (k = 0.00857142857142857, p_ref = 299.99999999999994 bar), which moved the inclusive A = 0.7 boundary to 0.6999999999999997. The exact sums recover k = 300/35000 and p_ref = 300 bar exactly.

The prediction uses the same expression as the design model, p_hat = p_ref N / N_ref, which equals k N because p_ref = k N_ref. When a calibration recovers p_ref = 300 bar, the prediction is bit-identical to the design model.

## Upgrade: residual scale from held-out healthy readings

On held-out healthy readings, not used to fit k,

    e_i = |p_i - k N_i|                          [bar]

Coverage definition. With the m held-out absolute residuals sorted e_(1) <= ... <= e_(m), and a stated share q in (0, 1],

    e_allow = e_(j),    j = ceil(q m)            [bar]

This is the smallest held-out absolute residual such that at least a fraction q of the held-out residuals are <= e_allow (the inverse empirical distribution function). Default q = 1, which takes the largest held-out absolute residual, so the boost band covers every held-out healthy reading. q is a stated choice, not a measured quantity.

The existing boost rule is A >= 0.7, which holds exactly when

    |p_obs - p_hat| <= (1 - 0.7) s p_ref = 0.3 s p_ref

Setting that band equal to e_allow:

    s = e_allow / (0.3 p_ref)                    [-]

Then A >= 0.7 exactly when |p_obs - p_hat| <= e_allow, and A reaches 0 when |p_obs - p_hat| = s p_ref = e_allow / 0.3.

## Zero residual

If e_allow = 0, then s = 0 and A = max(0, 1 - |r| / s) is undefined. Choice implemented: keep s at the design value 1 and record that the scale was not updated. The slope is still updated. A zero held-out residual does not justify a zero band, because it only says the held-out points lie on the fitted line to within rounding.

A residual is treated as zero when

    |p_i - k N_i| <= 1e-12 max(|p_i|, |k N_i|)

because readings that lie on the design line can differ from k N by a few units in the last place (up to 5.7e-14 bar in the known-value set). 1e-12 is far below any engineering residual in bar and far above that rounding.

## No held-out set

If fit pairs are supplied and no held-out set is supplied, k and p_ref are fitted and s stays at the design value 1. The scale is not taken from the fit residuals, because in-sample residuals are smaller than residuals on unseen readings.

## Return to the foundation

With no calibration supplied, `DigitalTwin()` keeps p_ref = 300 bar, N_ref = 35 000 rpm, s = 1 and the original arithmetic. `without_calibration()` returns a twin with the design values that were in force before calibration, including a caller-supplied design reference.

## Refused inputs

Calibration raises `TwinCalibrationError` and invents no value when:

- the fit pairs are missing or empty
- a supplied held-out set is empty
- any N <= 0
- any pressure < 0
- any reading is NaN or infinite, non-numeric, boolean, or missing
- sum of N^2 is zero (already excluded by N > 0)
- the fitted slope is not positive (for example every pressure is 0), because p_ref would not be positive
- coverage is outside (0, 1] or not finite
- the reference speed or design scale is not positive and finite

A calibration made for a different N_ref is refused by the twin.

## Data label

The default label is "supplied paired readings, not verified as measured engine data". `sample_stream.json` is five scenario rows, not measured engine data, and was not used as calibration data. R7 and R20 in that file supply an external twin value.

## Known-value checks (synthetic, not engine measurements)

All pairs below were chosen for hand calculation. They are not engine measurements.

### Pairs on the design line

Fit: (30000 rpm, 257.14285714285717 bar), (35000 rpm, 300 bar), (40000 rpm, 342.85714285714283 bar).
Held-out: (20000 rpm, 171.42857142857142 bar), (34800 rpm, 298.2857142857143 bar), (35100 rpm, 300.85714285714283 bar).

| Quantity | Result |
|---|---|
| k | 0.008571428571428572 bar/rpm, equal to 300/35000 |
| p_ref | 300.0 bar |
| held-out absolute residuals | 0, 0, 0 after the rounding rule |
| e_allow (q = 1) | 0 bar |
| s | 1.0, scale not updated |

The calibrated twin matched the design twin bit for bit on a grid of 130 pressure and speed pairs, including A = 0.7 at 390 bar and 35 000 rpm.

### Off-line set

Fit: (10000 rpm, 100 bar), (20000 rpm, 180 bar), (30000 rpm, 300 bar).

    sum(N p) = 1 000 000 + 3 600 000 + 9 000 000 = 13 600 000 bar rpm
    sum(N^2) = 100 000 000 + 400 000 000 + 900 000 000 = 1 400 000 000 rpm^2
    k = 13 600 000 / 1 400 000 000 = 17/1750 = 0.009714285714285714 bar/rpm
    p_ref = k * 35000 = 340 bar

Held-out residuals against k N: +10, -20, +30, -40, +5 bar. Sorted absolute residuals: 5, 10, 20, 30, 40 bar. m = 5.

| q | j = ceil(q m) | e_allow [bar] | s = e_allow / (0.3 * 340) |
|---|---|---|---|
| 0.2 | 1 | 5 | 0.04901960784313725 |
| 0.4 | 2 | 10 | 0.0980392156862745 |
| 0.5 | 3 | 20 | 0.196078431372549 |
| 0.6 | 3 | 20 | 0.196078431372549 |
| 0.8 | 4 | 30 | 0.2941176470588235 = 5/17 |
| 0.95 | 5 | 40 | 0.392156862745098 |
| 1.0 | 5 | 40 | 0.392156862745098 |

Computed k = 0.009714285714285713 bar/rpm, which is 17/1750 rounded to float. Computed p_ref = 340.0 bar.

At q = 0.8, N = 35 000 rpm, p_hat = 340 bar:

| p_obs - p_hat [bar] | A |
|---|---|
| 0 | 1.0 |
| +30 | 0.7 |
| -30 | 0.7 |
| +30.001 | 0.6999900000000002 |
| +100 | 0.0 |

s p_ref = 100 bar, so A reaches 0 at a residual of 100 bar.

### No calibration data

The existing 45 tests pass. `docs/digital_twin_agreement.md` is unchanged. On 131 observations (a pressure and speed grid, plus both channels missing) the scratch twin without calibration matched the original `44bddad` twin field for field.

### Removing calibration

After an off-line calibration, `without_calibration()` restored p_ref = 300 bar, s = 1, and the design agreement, including A = 0.7 at 390 bar and 35 000 rpm.

## Test counts

- Existing suite `tests/test_residual.py`: 45 passed
- New checks `tests/test_twin_calibration.py`: 37 passed
- Full suite: 82 passed

## Limits and the next step

- No paired measured engine readings were used. The reference stays a taster design value until such readings are supplied. Solution: supply paired healthy chamber-pressure and turbopump-speed readings, split into a fit set and a held-out set, state the coverage q, and rerun these checks.
- The caller decides which readings are healthy. The calibration does not classify them.
- Reusing the fit pairs as the held-out set makes e_allow optimistic. Solution: hold out readings that were not used to fit k.
- With few held-out readings the empirical quantile moves in steps of one reading. Solution: use enough held-out healthy readings for the stated coverage to be meaningful.
- The model still uses one shaft speed and assumes constant density and c*. Those limits in `docs/digital_twin_agreement.md` remain.

Prepared with assistance from Grok
