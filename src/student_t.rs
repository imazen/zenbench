//! Student's t-distribution inverse CDF (quantile function).
//!
//! Pure safe Rust replacement for `statrs::distribution::StudentsT::inverse_cdf`,
//! verified against SciPy across fractional and large degrees of freedom.

use std::f64::consts::{FRAC_2_SQRT_PI, LN_2, PI, SQRT_2};

/// Quantile `t` such that `P(T_df <= t) = p` for Student's t-distribution.
///
/// Returns `None` if `df` is not finite and strictly positive, or if `p` is not
/// strictly inside `(0.0, 1.0)`.
pub(crate) fn inverse_cdf(df: f64, p: f64) -> Option<f64> {
    if !df.is_finite() || df <= 0.0 || !p.is_finite() || !(p > 0.0 && p < 1.0) {
        return None;
    }
    if p == 0.5 {
        return Some(0.0);
    }
    if p < 0.5 {
        return inverse_cdf(df, 1.0 - p).map(|t| -t);
    }

    // Two-sided upper tail q = 2 * (1 - p) in (0, 1), and central mass r = 2*p - 1 = 1 - q.
    let one_minus_p = 1.0 - p;
    let q = 2.0 * one_minus_p;
    if q <= 0.0 {
        return None;
    }

    // Exact closed forms for df = 1 (Cauchy) and df = 2.
    if df == 1.0 {
        let t = 1.0 / (one_minus_p * PI).tan();
        return t.is_finite().then_some(t);
    }
    if df == 2.0 {
        let t = (1.0 - q) / (2.0 * p * one_minus_p).sqrt();
        return t.is_finite().then_some(t);
    }

    // For very large df, the 4-term Cornish-Fisher expansion from the exact
    // normal quantile is accurate to < 1e-14 relative error and avoids large-a
    // incomplete beta cancellation.
    let z = normal_inverse_cdf(p)?;
    if df >= 1e5 {
        let t = cornish_fisher_t(z, df);
        return t.is_finite().then_some(t);
    }

    let a = 0.5 * df;
    let ln_beta = ln_beta_a_half(a);
    let ln_two_pdf_const = LN_2 - 0.5 * df.ln() - ln_beta;

    // Initial guess in log-space u = ln(t).
    let t0 = if df >= 2.0 {
        cornish_fisher_t(z, df).max(1e-12)
    } else {
        // Asymptotic tail inversion: q ~ (df / t^2)^(df/2) / (a * B(a, 1/2))
        let ln_x0 = ((q * a).ln() + ln_beta) / a;
        if ln_x0 < -1e-6 {
            let x0 = ln_x0.exp().clamp(1e-300, 1.0 - 1e-12);
            (df * (1.0 - x0) / x0).sqrt()
        } else {
            cornish_fisher_t(z, 2.0).max(1e-6)
        }
    };
    let mut u = t0.ln();

    // Solve in u = ln(t):
    // - For q <= 0.5 (upper tail): ln Q(e^u) = ln(q), strictly decreasing in u.
    // - For q >  0.5 (near median): ln P(e^u) = ln(2p - 1), strictly increasing in u.
    let use_upper_tail = q <= 0.5;
    let target_ln = if use_upper_tail {
        q.ln()
    } else {
        (2.0 * p - 1.0).ln()
    };

    let mut lo = f64::NEG_INFINITY;
    let mut hi = f64::INFINITY;

    for _ in 0..80 {
        let t = u.exp();
        if !t.is_finite() {
            hi = u;
            u = if lo.is_finite() {
                0.5 * (lo + hi)
            } else {
                u - 4.0
            };
            continue;
        }
        let t2 = t * t;
        // Compute x = df / (df + t^2) and y = t^2 / (df + t^2) without cancellation.
        let (x, y) = if t2.is_finite() {
            let denom = df + t2;
            (df / denom, t2 / denom)
        } else {
            (0.0, 1.0)
        };

        let val = if use_upper_tail {
            reg_inc_beta(a, 0.5, x, y, ln_beta)
        } else {
            reg_inc_beta(0.5, a, y, x, ln_beta)
        };

        // Update bracket based on monotonicity.
        let target = if use_upper_tail { q } else { 2.0 * p - 1.0 };
        if use_upper_tail {
            if val > target {
                lo = u;
            } else {
                hi = u;
            }
        } else if val < target {
            lo = u;
        } else {
            hi = u;
        }

        if val <= 0.0 || !val.is_finite() {
            u = step_in_bracket(u, lo, hi, use_upper_tail, false);
            continue;
        }

        let err = val.ln() - target_ln;
        if err.abs() <= 2e-14 {
            return Some(t);
        }

        // Exact derivative d/du ln(val) = (+/-) 2 * t * pdf(t) / val.
        let ln_one_plus = if t2 / df < 1e8 {
            (t2 / df).ln_1p()
        } else {
            2.0 * u - df.ln()
        };
        let ln_two_t_pdf = ln_two_pdf_const + u - 0.5 * (df + 1.0) * ln_one_plus;
        let mag_deriv = (ln_two_t_pdf - val.ln()).exp();

        let next_u = if mag_deriv.is_finite() && mag_deriv > 1e-300 {
            let slope = if use_upper_tail {
                -mag_deriv
            } else {
                mag_deriv
            };
            let cand = u - err / slope;
            if cand > lo && cand < hi {
                cand
            } else if lo.is_finite() && hi.is_finite() {
                0.5 * (lo + hi)
            } else {
                u - (err / slope).clamp(-8.0, 8.0)
            }
        } else {
            step_in_bracket(u, lo, hi, use_upper_tail, true)
        };

        if (next_u - u).abs() <= 1e-15 * (1.0 + u.abs()) {
            let result = next_u.exp();
            return result.is_finite().then_some(result);
        }
        u = next_u;
    }

    let result = u.exp();
    result.is_finite().then_some(result)
}

fn step_in_bracket(u: f64, lo: f64, hi: f64, decreasing: bool, too_small_deriv: bool) -> f64 {
    if lo.is_finite() && hi.is_finite() {
        0.5 * (lo + hi)
    } else if lo.is_finite() {
        u + if too_small_deriv { 2.0 } else { 4.0 }
    } else if hi.is_finite() {
        u - if too_small_deriv { 2.0 } else { 4.0 }
    } else if decreasing {
        u - 4.0
    } else {
        u + 4.0
    }
}

/// 4-term Cornish-Fisher expansion for Student's t quantile from normal z.
fn cornish_fisher_t(z: f64, df: f64) -> f64 {
    let z2 = z * z;
    let z3 = z2 * z;
    let z5 = z3 * z2;
    let z7 = z5 * z2;
    let z9 = z7 * z2;
    let inv = 1.0 / df;
    let g1 = (z3 + z) / 4.0;
    let g2 = (5.0 * z5 + 16.0 * z3 + 3.0 * z) / 96.0;
    let g3 = (3.0 * z7 + 19.0 * z5 + 17.0 * z3 - 15.0 * z) / 384.0;
    let g4 = (79.0 * z9 + 776.0 * z7 + 1482.0 * z5 - 1920.0 * z3 - 945.0 * z) / 92_160.0;
    z + inv * (g1 + inv * (g2 + inv * (g3 + inv * g4)))
}

/// Standard normal inverse CDF accurate to ~1e-15 across (0, 1).
/// Uses Acklam's rational approximation followed by Halley refinement via `erfc`.
fn normal_inverse_cdf(p: f64) -> Option<f64> {
    if !p.is_finite() || !(p > 0.0 && p < 1.0) {
        return None;
    }
    let mut z = acklam_normal_inv(p);
    // One or two Halley steps using erfc refine ~1e-9 to full f64 precision.
    let target_tail = 1.0 - p;
    for _ in 0..2 {
        let err = if p >= 0.5 {
            0.5 * erfc(z / SQRT_2) - target_tail
        } else {
            0.5 * erfc(-z / SQRT_2) - p
        };
        let pdf = (-0.5 * z * z).exp() / (2.0 * PI).sqrt();
        if pdf == 0.0 {
            break;
        }
        // For p >= 0.5, d/dz (0.5 * erfc(z / sqrt(2))) = -pdf.
        let step = if p >= 0.5 { err / pdf } else { -err / pdf };
        let denom = 1.0 - 0.5 * z * step;
        let dz = if denom.abs() > 0.1 {
            step / denom
        } else {
            step
        };
        z += dz;
        if dz.abs() <= 1e-15 * (1.0 + z.abs()) {
            break;
        }
    }
    z.is_finite().then_some(z)
}

/// Peter J. Acklam's rational approximation to the standard normal quantile (< 1.15e-9 error).
fn acklam_normal_inv(p: f64) -> f64 {
    const A: [f64; 6] = [
        -3.969_683_028_665_376e1,
        2.209_460_984_245_205e2,
        -2.759_285_104_469_687e2,
        1.383_577_518_672_69e2,
        -3.066_479_806_614_716e1,
        2.506_628_277_459_239e0,
    ];
    const B: [f64; 5] = [
        -5.447_609_879_822_406e1,
        1.615_858_368_580_409e2,
        -1.556_989_798_598_866e2,
        6.680_131_188_771_972e1,
        -1.328_068_155_288_572e1,
    ];
    const C: [f64; 6] = [
        -7.784_894_002_430_293e-3,
        -3.223_964_580_411_365e-1,
        -2.400_758_277_161_838e0,
        -2.549_732_539_343_734e0,
        4.374_664_141_464_968e0,
        2.938_163_982_698_783e0,
    ];
    const D: [f64; 4] = [
        7.784_695_709_041_462e-3,
        3.224_671_290_700_398e-1,
        2.445_134_137_142_996e0,
        3.754_408_661_907_416e0,
    ];
    const P_LOW: f64 = 0.02425;
    const P_HIGH: f64 = 1.0 - P_LOW;

    if p < P_LOW {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= P_HIGH {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    }
}

/// Complementary error function `erfc(x)` for `x >= 0` to full `f64` precision.
fn erfc(x: f64) -> f64 {
    if x < 0.0 {
        return 2.0 - erfc(-x);
    }
    if x == 0.0 {
        return 1.0;
    }
    if x < 2.2 {
        // Positive-term power series for erf(x) = (2/sqrt(pi)) * exp(-x^2) * sum (2^k x^(2k+1)) / (2k+1)!!
        let x2 = x * x;
        let mut term = x;
        let mut sum = term;
        for k in 1..64 {
            term *= 2.0 * x2 / (2 * k + 1) as f64;
            sum += term;
            if term <= sum * 1e-16 {
                break;
            }
        }
        1.0 - FRAC_2_SQRT_PI * (-x2).exp() * sum
    } else {
        // Laplace continued fraction: erfc(x) = exp(-x^2) / (sqrt(pi) * g),
        // where g = x + (1/2) / (x + (2/2) / (x + (3/2) / ...)), via modified Lentz.
        const TINY: f64 = 1e-300;
        let mut f = x;
        let mut c = x;
        let mut d = 0.0;
        for k in 1..200 {
            let a = 0.5 * k as f64;
            d = x + a * d;
            if d.abs() < TINY {
                d = TINY;
            }
            c = x + a / c;
            if c.abs() < TINY {
                c = TINY;
            }
            d = 1.0 / d;
            let delta = c * d;
            f *= delta;
            if (delta - 1.0).abs() < 1e-15 {
                break;
            }
        }
        0.5 * FRAC_2_SQRT_PI * (-x * x).exp() / f
    }
}

/// Lanczos approximation to `ln(Gamma(z))` for `z > 0` (g = 7, n = 9).
fn ln_gamma(z: f64) -> f64 {
    const COEFFS: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    if z < 0.5 {
        PI.ln() - (PI * z).sin().ln() - ln_gamma(1.0 - z)
    } else {
        let zm1 = z - 1.0;
        let mut x = COEFFS[0];
        for (i, &c) in COEFFS.iter().enumerate().skip(1) {
            x += c / (zm1 + i as f64);
        }
        let t = zm1 + 7.5;
        0.5 * (2.0 * PI).ln() + (zm1 + 0.5) * t.ln() - t + x.ln()
    }
}

/// `ln(B(a, 1/2)) = ln(sqrt(pi)) - ln(Gamma(a + 1/2) / Gamma(a))`.
/// Uses the asymptotic odd-power Stirling ratio for `a >= 20` to avoid
/// cancellation in `ln_gamma(a + 0.5) - ln_gamma(a)`.
fn ln_beta_a_half(a: f64) -> f64 {
    let half_ln_pi = 0.5 * PI.ln();
    if a >= 20.0 {
        let inv = 1.0 / a;
        let inv2 = inv * inv;
        let ln_ratio = 0.5 * a.ln()
            + inv
                * (-0.125
                    + inv2 * (1.0 / 192.0 + inv2 * (-1.0 / 640.0 + inv2 * (17.0 / 14_336.0))));
        half_ln_pi - ln_ratio
    } else {
        ln_gamma(a) + half_ln_pi - ln_gamma(a + 0.5)
    }
}

/// Regularized incomplete beta function `I_x(a, b)` where `x + y = 1.0`
/// and `ln_beta = ln(B(a, b))`.
fn reg_inc_beta(a: f64, b: f64, x: f64, y: f64, ln_beta: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if y <= 0.0 {
        return 1.0;
    }
    let ln_x = if y < 0.5 { (-y).ln_1p() } else { x.ln() };
    let ln_y = if x < 0.5 { (-x).ln_1p() } else { y.ln() };
    let ln_bt = -ln_beta + a * ln_x + b * ln_y;
    let bt = ln_bt.exp();
    if x < (a + 1.0) / (a + b + 2.0) {
        bt * betacf(a, b, x) / a
    } else {
        1.0 - bt * betacf(b, a, y) / b
    }
}

/// Continued fraction for incomplete beta function via modified Lentz's method.
fn betacf(a: f64, b: f64, x: f64) -> f64 {
    const TINY: f64 = 1e-300;
    let qab = a + b;
    let qap = a + 1.0;
    let qam = a - 1.0;

    let mut c = 1.0;
    let mut d = 1.0 - qab * x / qap;
    if d.abs() < TINY {
        d = TINY;
    }
    d = 1.0 / d;
    let mut h = d;

    for m in 1..400 {
        let mf = m as f64;
        let m2 = 2.0 * mf;

        // Even step
        let aa = mf * (b - mf) * x / ((qam + m2) * (a + m2));
        d = 1.0 + aa * d;
        if d.abs() < TINY {
            d = TINY;
        }
        c = 1.0 + aa / c;
        if c.abs() < TINY {
            c = TINY;
        }
        d = 1.0 / d;
        h *= d * c;

        // Odd step
        let aa = -(a + mf) * (qab + mf) * x / ((a + m2) * (qap + m2));
        d = 1.0 + aa * d;
        if d.abs() < TINY {
            d = TINY;
        }
        c = 1.0 + aa / c;
        if c.abs() < TINY {
            c = TINY;
        }
        d = 1.0 / d;
        let del = d * c;
        h *= del;
        if (del - 1.0).abs() < 3e-15 {
            break;
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_inputs() {
        assert_eq!(inverse_cdf(0.0, 0.975), None);
        assert_eq!(inverse_cdf(-1.0, 0.975), None);
        assert_eq!(inverse_cdf(f64::NAN, 0.975), None);
        assert_eq!(inverse_cdf(f64::INFINITY, 0.975), None);
        assert_eq!(inverse_cdf(5.0, 0.0), None);
        assert_eq!(inverse_cdf(5.0, 1.0), None);
        assert_eq!(inverse_cdf(5.0, -0.1), None);
        assert_eq!(inverse_cdf(5.0, 1.1), None);
        assert_eq!(inverse_cdf(5.0, f64::NAN), None);
        assert_eq!(inverse_cdf(5.0, 0.5), Some(0.0));
    }

    #[test]
    #[allow(clippy::excessive_precision)]
    fn matches_scipy_reference_grid() {
        // Golden values computed via scipy.stats.t.ppf(p, df).
        const CASES: &[(f64, f64, f64)] = &[
            (0.5, 0.025, -1.645_576_734_804_884_6e2),
            (0.5, 0.75, 1.553_773_974_030_038_3e0),
            (0.5, 0.975, 1.645_576_734_804_881_8e2),
            (0.5, 0.999, 1.028_491_156_301_753_8e5),
            (0.5, 0.999_999_99, 1.028_491_145_980_499_3e15),
            (1.0, 0.025, -1.270_620_473_617_470_5e1),
            (1.0, 0.75, 1.000_000_000_000_000_2e0),
            (1.0, 0.975, 1.270_620_473_617_469_4e1),
            (1.0, 0.999, 3.183_088_389_855_501_5e2),
            (1.0, 0.999_999_99, 3.183_098_845_843_600_9e7),
            (1.5, 0.025, -6.016_663_104_427_933_3e0),
            (1.5, 0.75, 8.725_946_625_415_715_9e-1),
            (1.5, 0.975, 6.016_663_104_427_928_8e0),
            (1.5, 0.999, 5.218_443_000_899_262_8e1),
            (1.5, 0.999_999_99, 1.124_500_595_968_676_8e5),
            (2.0, 0.025, -4.302_652_729_749_463_7e0),
            (2.0, 0.75, 8.164_965_809_277_261_5e-1),
            (2.0, 0.975, 4.302_652_729_749_461_9e0),
            (2.0, 0.999, 2.232_712_477_011_986_6e1),
            (2.0, 0.999_999_99, 7.071_067_688_034_250_8e3),
            (2.5, 0.025, -3.574_654_842_003_683_4e0),
            (2.5, 0.75, 7.850_136_829_922_992_3e-1),
            (2.5, 0.975, 3.574_654_842_003_681_7e0),
            (2.5, 0.999, 1.382_219_311_086_596_0e1),
            (2.5, 0.999_999_99, 1.389_227_580_235_321_7e3),
            (3.7, 0.025, -2.867_520_707_191_190_3e0),
            (3.7, 0.75, 7.464_851_534_824_539_2e-1),
            (3.7, 0.975, 2.867_520_707_191_189_5e0),
            (3.7, 0.999, 7.795_183_875_029_165_3e0),
            (3.7, 0.999_999_99, 1.793_720_920_774_110_0e2),
            (4.0, 0.025, -2.776_445_105_197_794_3e0),
            (4.0, 0.75, 7.406_970_841_126_828_7e-1),
            (4.0, 0.975, 2.776_445_105_197_793_4e0),
            (4.0, 0.999, 7.173_182_219_782_306_8e0),
            (4.0, 0.999_999_99, 1.315_947_367_752_837_6e2),
            (9.0, 0.025, -2.262_157_162_798_205_3e0),
            (9.0, 0.75, 7.027_221_467_513_263_8e-1),
            (9.0, 0.975, 2.262_157_162_798_204_9e0),
            (9.0, 0.999, 4.296_805_662_729_918_0e0),
            (9.0, 0.999_999_99, 1.828_396_744_545_324_6e1),
            (19.0, 0.025, -2.093_024_054_408_310_1e0),
            (19.0, 0.75, 6.876_214_602_039_602_0e-1),
            (19.0, 0.975, 2.093_024_054_408_308_7e0),
            (19.0, 0.999, 3.579_400_148_954_715_4e0),
            (19.0, 0.999_999_99, 9.194_475_881_437_103_5e0),
            (30.5, 0.025, -2.040_869_445_186_320_5e0),
            (30.5, 0.75, 6.826_187_687_672_801_2e-1),
            (30.5, 0.975, 2.040_869_445_186_320_1e0),
            (30.5, 0.999, 3.379_950_951_523_575_9e0),
            (30.5, 0.999_999_99, 7.516_551_141_483_884_8e0),
            (100.0, 0.025, -1.983_971_518_523_552_0e0),
            (100.0, 0.75, 6.769_510_430_114_716_9e-1),
            (100.0, 0.975, 1.983_971_518_523_551_8e0),
            (100.0, 0.999, 3.173_739_493_738_783_1e0),
            (100.0, 0.999_999_99, 6.101_573_470_927_392_3e0),
            (1000.0, 0.025, -1.962_339_080_826_408_5e0),
            (1000.0, 0.75, 6.747_351_646_070_093_3e-1),
            (1000.0, 0.975, 1.962_339_080_826_408_3e0),
            (1000.0, 0.999, 3.098_402_163_912_923_3e0),
            (1000.0, 0.999_999_99, 5.657_912_336_788_832_0e0),
            (10_000.0, 0.025, -1.960_201_239_890_626_3e0),
            (10_000.0, 0.75, 6.745_142_844_835_927_4e-1),
            (10_000.0, 0.975, 1.960_201_239_890_625_9e0),
            (10_000.0, 0.999, 3.091_047_516_030_612_1e0),
            (10_000.0, 0.999_999_99, 5.616_563_428_045_505_9e0),
            (1e6, 0.025, -1.959_966_356_814_107_3e0),
            (1e6, 0.75, 6.744_899_955_310_874_6e-1),
            (1e6, 0.975, 1.959_966_356_814_107_0e0),
            (1e6, 0.999, 3.090_240_456_316_519_8e0),
            (1e6, 0.999_999_99, 5.612_046_833_499_977_8e0),
            (1e9, 0.025, -1.959_963_986_912_325_3e0),
            (1e9, 0.75, 6.744_897_504_414_163_5e-1),
            (1e9, 0.975, 1.959_963_986_912_325_1e0),
            (1e9, 0.999, 3.090_232_314_317_942_7e0),
            (1e9, 0.999_999_99, 5.612_001_288_895_380_8e0),
        ];

        for &(df, p, expected) in CASES {
            let got = inverse_cdf(df, p)
                .unwrap_or_else(|| panic!("expected finite quantile for df={df}, p={p}"));
            let rel_err = (got - expected).abs() / expected.abs();
            assert!(
                rel_err < 1e-12,
                "df={df}, p={p}: got={got:.17e}, expected={expected:.17e}, rel_err={rel_err:.3e}"
            );
        }
    }
}
