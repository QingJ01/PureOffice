//! pureoffice: quantiles of the t, F, beta, gamma and chi-squared
//! distributions, in a bounded number of steps whatever the parameters are.
//!
//! The solvers of `statrs` are fine for everyday parameters and wrong or
//! endless beyond them: from 10^8 degrees of freedom on, the one for the t
//! distribution never returns, at 10^7 it gives 1.83 for 1.96, and for a
//! probability like 1E-300 it panics.
//!
//! So everyday parameters (`usual_beta`, `usual_gamma`) get what they always
//! got, to the last bit. Everything else goes to `Curve`. All of these
//! distributions are one: with X from Beta(a, b), look at u, the logarithm of
//! the odds X / (1 - X) over their most likely value a / b. Then
//!
//! * F is e^u, with a and b half the degrees of freedom,
//! * t² is e^u, with a = 1/2 and b half the degrees of freedom,
//! * gamma is a e^u, with b infinite,
//!
//! which loses no digits, be it for 1 or 10^300 degrees of freedom. The density
//! of u is smooth and its logarithm is concave, for any a and b. Hence a few
//! panels of Gauss-Legendre integrate a tail, and the logarithm of a tail is
//! concave too: Newton's method cannot miss the root.

use std::f64::consts::PI;

use statrs::distribution::{Beta, Continuous, ContinuousCDF, Gamma};

/// Less than this in a tail is not for `statrs`.
const USUAL_TAIL: f64 = 1e-6;
/// The relative error up to which a result of `statrs` stays as it is. Mostly
/// it is 1E-12 or less, but F.INV(0.999,5,1) for one has 9 digits right.
const USUAL_ERROR: f64 = 1e-6;
/// Closer to 1 a result of `usual_beta` has lost too many digits of 1 - x.
const USUAL_REST: f64 = 1e-10;

/// The t for which P(T <= t) = p.
pub(super) fn student_t(p: f64, df: f64) -> f64 {
    let tail = if p >= 0.5 { 1.0 - p } else { p };
    let t = match usual_t(tail, df) {
        Some(t) => t,
        None => t_from_tails(1.0 - 2.0 * tail, 2.0 * tail, df),
    };
    if p >= 0.5 {
        t
    } else {
        -t
    }
}

/// The t for which P(|T| > t) = alpha.
pub(super) fn student_t_two_tailed(alpha: f64, df: f64) -> f64 {
    match usual_t(1.0 - (1.0 - alpha / 2.0), df) {
        Some(t) => t,
        None => t_from_tails(1.0 - alpha, alpha, df),
    }
}

fn usual_t(tail: f64, df: f64) -> Option<f64> {
    // As in `StudentsT::inverse_cdf`
    let y = usual_beta(2.0 * tail, 1.0 - 2.0 * tail, 0.5 * df, 0.5)?;
    (1.0 - y >= USUAL_REST).then(|| (df * (1.0 - y) / y).sqrt())
}

fn t_from_tails(within: f64, beyond: f64, df: f64) -> f64 {
    (0.5 * log_odds(within, beyond, 0.5, 0.5 * df)).exp()
}

/// The x for which P(F <= x) = lower and P(F > x) = upper. Callers know one of
/// the two exactly, and it matters which when it is small.
pub(super) fn fisher(lower: f64, upper: f64, df1: f64, df2: f64) -> f64 {
    match usual_beta(lower, upper, df1 / 2.0, df2 / 2.0) {
        // As in `FisherSnedecor::inverse_cdf`
        Some(z) if 1.0 - z >= USUAL_REST => df2 / (df1 * (1.0 / z - 1.0)),
        _ => log_odds(lower, upper, 0.5 * df1, 0.5 * df2).exp(),
    }
}

/// The x for which P(X <= x) = p, for X from Beta(a, b).
pub(super) fn beta(p: f64, a: f64, b: f64) -> f64 {
    if let Some(x) = usual_beta(p, 1.0 - p, a, b) {
        return x;
    }
    let u = log_odds(p, 1.0 - p, a, b);
    let ratio = a / b;
    let odds = if ratio.is_normal() {
        ratio * u.exp()
    } else {
        (a.ln() - b.ln() + u).exp()
    };
    if odds <= 1.0 {
        odds / (1.0 + odds)
    } else {
        1.0 / (1.0 + 1.0 / odds)
    }
}

/// The x for which P(X <= x) = lower and P(X > x) = upper, for X from the gamma
/// distribution. Chi-squared is the one with shape df / 2 and scale 2.
pub(super) fn gamma(lower: f64, upper: f64, shape: f64, scale: f64) -> f64 {
    if let Some(x) = usual_gamma(lower, upper, shape, scale) {
        return x;
    }
    if !(shape > 0.0 && scale > 0.0) {
        return f64::NAN;
    }
    // In two halves: e^u can be out of range where the product is not
    let half = (0.5 * Curve::gamma(shape).quantile(lower, upper)).exp();
    shape * half * scale * half
}

/// ln(X / (1 - X)) - ln(a / b) at the quantile of Beta(a, b).
fn log_odds(lower: f64, upper: f64, a: f64, b: f64) -> f64 {
    if !(a > 0.0 && b > 0.0) {
        return f64::NAN;
    }
    match Curve::odds(a, b) {
        (curve, false) => curve.quantile(lower, upper),
        (curve, true) => -curve.quantile(upper, lower),
    }
}

/// `Beta::inverse_cdf` of `statrs`, for the parameters it is right for.
///
/// Its loop is endless when it comes by an x with a density under e^-709. With
/// these parameters it stays above e^-56, in 45 million random samples.
fn usual_beta(lower: f64, upper: f64, a: f64, b: f64) -> Option<f64> {
    let shapes = 0.5..=500.0;
    if lower.min(upper) < USUAL_TAIL || !shapes.contains(&a) || !shapes.contains(&b) {
        return None;
    }
    let dist = Beta::new(a, b).ok()?;
    let x = dist.inverse_cdf(lower);
    let error = (dist.cdf(x) - lower) / dist.ln_pdf(x).exp();
    (error.abs() <= USUAL_ERROR * x * (1.0 - x)).then_some(x)
}

/// `Gamma::inverse_cdf` of `statrs`, for the parameters it is right for. It
/// never gives less than 9.3E-10, and for shapes from 10^17 on it is endless.
fn usual_gamma(lower: f64, upper: f64, shape: f64, scale: f64) -> Option<f64> {
    if lower.min(upper) < USUAL_TAIL
        || !(0.5..=1e5).contains(&shape)
        || !(1e-100..=1e100).contains(&scale)
    {
        return None;
    }
    let dist = Gamma::new(shape, 1.0 / scale).ok()?;
    let x = dist.inverse_cdf(lower);
    let error = (dist.cdf(x) - lower) / dist.ln_pdf(x).exp();
    (error.abs() <= USUAL_ERROR * x).then_some(x)
}

/// The density of u, see the top of this file. Its logarithm is
/// a u - (a + b) ln(1 + x0 (e^u - 1)), or a (u - (e^u - 1)) for the gamma
/// distribution, less `peak`, its value at u = 0, where it is highest.
pub(super) struct Curve {
    a: f64,
    /// Infinite for the gamma distribution.
    b: f64,
    /// a / (a + b)
    x0: f64,
    /// b / (a + b)
    y0: f64,
    pub(super) peak: f64,
}

impl Curve {
    // Shapes out of this range give the same results as its ends, but overflow
    const SHAPES: (f64, f64) = (1e-280, 1e300);

    pub(super) fn gamma(a: f64) -> Curve {
        let a = a.clamp(Curve::SHAPES.0, Curve::SHAPES.1);
        Curve {
            a,
            b: f64::INFINITY,
            x0: 0.0,
            y0: 1.0,
            peak: 0.5 * (a / (2.0 * PI)).ln() - stirling_rest(a),
        }
    }

    fn beta(a: f64, b: f64) -> Curve {
        let a = a.clamp(Curve::SHAPES.0, Curve::SHAPES.1);
        let b = b.clamp(Curve::SHAPES.0, Curve::SHAPES.1);
        let y0 = 1.0 / (1.0 + a / b);
        Curve {
            a,
            b,
            x0: 1.0 / (1.0 + b / a),
            y0,
            peak: 0.5 * (a * y0 / (2.0 * PI)).ln() + stirling_rest(a + b)
                - stirling_rest(a)
                - stirling_rest(b),
        }
    }

    /// The curve for any two shapes of a beta distribution, and whether it is
    /// the one of -u.
    pub(super) fn odds(a: f64, b: f64) -> (Curve, bool) {
        // X is either 0 or 1 then, and only a / b matters
        let tiny = (a.max(b) / 1e-20).min(1.0);
        let (a, b) = (a / tiny, b / tiny);
        if b > 1e20 && b / a > 1e280 {
            (Curve::gamma(a), false)
        } else if a > 1e20 && a / b > 1e280 {
            (Curve::gamma(b), true)
        } else {
            (Curve::beta(a, b), false)
        }
    }

    /// The logarithm of the density at u over that at 0. Every form is used
    /// only where its terms do not cancel.
    pub(super) fn log_density(&self, u: f64) -> f64 {
        let Curve { a, b, x0, y0, .. } = *self;
        if b.is_infinite() {
            return -a * exp_rest(u);
        }
        if u.abs() <= 0.5 {
            let e = u.exp_m1();
            let mix = 1.0 + x0 * e;
            return -a * log_rest(y0 * e / mix) - b * log_rest(-x0 * e / mix);
        }
        // ln(1 + x (e^u - 1))
        let log_mix = |x: f64, u: f64| {
            if u < 700.0 {
                return (x * u.exp_m1()).ln_1p();
            }
            let log = x.ln() + u;
            if log < 700.0 {
                log.exp().ln_1p()
            } else {
                log
            }
        };
        if a <= b {
            a * u - (a + b) * log_mix(x0, u)
        } else {
            -b * u - (a + b) * log_mix(y0, -u)
        }
    }

    /// How steep `log_density` is at u, and how much it bends.
    fn slope_and_bend(&self, u: f64) -> (f64, f64) {
        let Curve { a, b, x0, y0, .. } = *self;
        if b.is_infinite() {
            return ((a * u.exp_m1()).abs(), a * u.exp());
        }
        let slope = if a <= b {
            a * y0 / (x0 + 1.0 / u.exp_m1())
        } else {
            b * x0 / (y0 + 1.0 / (-u).exp_m1())
        };
        let log = a.ln() - b.ln() + u;
        let bend = (a + b) / (1.0 + log.exp()) / (1.0 + (-log).exp());
        (slope.abs(), bend)
    }

    /// ln P(U > u) for `side` 1 and u >= 0, ln P(U < u) for -1 and u <= 0.
    /// Also P over the density at u.
    pub(super) fn log_tail(&self, u: f64, side: f64) -> (f64, f64) {
        let top = self.log_density(u);
        let density = |v: f64| (self.log_density(v) - top).exp();
        let sum = integral(u, side, 1.0, density, |v| self.slope_and_bend(v));
        (self.peak + top + sum.ln(), sum)
    }

    /// The u for which P(U <= u) = lower and P(U > u) = upper.
    fn quantile(&self, lower: f64, upper: f64) -> f64 {
        // Always solved for the tail that does not contain the peak
        let (at_peak, over_density) = self.log_tail(0.0, -1.0);
        let (side, target, (mut log_tail, mut over_density)) = if lower.ln() <= at_peak {
            (-1.0, lower.ln(), (at_peak, over_density))
        } else {
            (1.0, upper.ln(), self.log_tail(0.0, 1.0))
        };
        if target == f64::NEG_INFINITY {
            return side * f64::INFINITY;
        }
        // u is the distance from the peak, and always between these two
        let (mut near, mut far) = (0.0, f64::MAX);
        let mut u = 0.0;
        for _ in 0..100 {
            if log_tail >= target {
                near = u;
            } else {
                far = u;
            }
            // Newton for ln P = target lands beyond the root and closes in from
            // there. That is slow where P falls like e^(-e^u): there, use
            // Newton for ln(-ln P) = ln(-target).
            let newton = u + (log_tail - target) * over_density;
            let bent = u - log_tail * (target / log_tail).ln() * over_density;
            let next = if log_tail < -1.0 && near < bent && bent < far {
                bent
            } else if (near..=far).contains(&newton) {
                newton
            } else {
                near + 0.5 * (far - near)
            };
            let moved = (next - u).abs();
            u = next;
            // The next step would be the square of this one
            if moved <= 1e-9 * over_density || moved <= 1e-16 * u {
                break;
            }
            (log_tail, over_density) = self.log_tail(side * u, side);
        }
        side * u
    }
}

/// The integral of a density from `start` to where it ends, up for `side` 1 and
/// down for -1. Its logarithm must be concave, and fall from `start` on.
pub(super) fn integral(
    start: f64,
    side: f64,
    widest: f64,
    density: impl Fn(f64) -> f64,
    slope_and_bend: impl Fn(f64) -> (f64, f64),
) -> f64 {
    let mut v = start;
    let mut sum = 0.0;
    // The longest way is 800 panels, down a slope that is flat to 1E-300
    for _ in 0..1000 {
        let (slope, bend) = slope_and_bend(v);
        if bend <= 1e-17 * slope {
            // From here on it is straight
            sum += density(v) / slope;
            break;
        }
        let half = 0.5 * side * (2.0 / bend.sqrt()).min(3.0 / slope).min(widest);
        let middle = v + half;
        let part = half.abs()
            * GAUSS_LEGENDRE
                .iter()
                .map(|(x, w)| w * (density(middle - half * x) + density(middle + half * x)))
                .sum::<f64>();
        sum += part;
        if part <= 1e-17 * sum {
            break;
        }
        v = middle + half;
    }
    sum
}

/// The nodes above 0 of the 16-point rule on [-1, 1], and their weights.
const GAUSS_LEGENDRE: [(f64, f64); 8] = [
    (0.09501250983763744, 0.1894506104550685),
    (0.2816035507792589, 0.18260341504492358),
    (0.45801677765722737, 0.16915651939500254),
    (0.6178762444026438, 0.14959598881657674),
    (0.755404408355003, 0.12462897125553388),
    (0.8656312023878318, 0.09515851168249279),
    (0.9445750230732326, 0.062253523938647894),
    (0.9894009349916499, 0.027152459411754096),
];

/// x - ln(1 + x)
pub(super) fn log_rest(x: f64) -> f64 {
    if x.abs() > 0.3 {
        return x - x.ln_1p();
    }
    // ln(1 + x) = 2 atanh(r), and x - 2 r = r x
    let r = x / (2.0 + x);
    let square = r * r;
    let series = (1..=12).rev().fold(0.0, |sum, k| sum * square + 1.0 / f64::from(2 * k + 1));
    r * x - 2.0 * r * square * series
}

/// e^u - 1 - u
fn exp_rest(u: f64) -> f64 {
    if u.abs() > 0.5 {
        return u.exp_m1() - u;
    }
    0.5 * u * u * (3..=16).rev().fold(1.0, |sum, k| 1.0 + sum * u / f64::from(k))
}

/// ln Γ(z) - ((z - 1/2) ln z - z + ln(2π) / 2)
pub(super) fn stirling_rest(z: f64) -> f64 {
    let mut z = z;
    let mut rest = 0.0;
    while z < 10.0 {
        rest += (z + 0.5) * (1.0 / z).ln_1p() - 1.0;
        z += 1.0;
    }
    let w = 1.0 / (z * z);
    let series = [
        -1.0 / 156.0,
        691.0 / 360360.0,
        -1.0 / 1188.0,
        1.0 / 1680.0,
        -1.0 / 1260.0,
        1.0 / 360.0,
        -1.0 / 12.0,
    ];
    rest - series.iter().fold(0.0, |sum, term| sum * w + term) / z
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use statrs::distribution::{ChiSquared, FisherSnedecor, StudentsT};

    use super::*;

    fn assert_close(what: &str, value: f64, expected: f64) {
        let error = ((value - expected) / expected).abs();
        assert!(error <= 1e-12, "{what}: {value:e}, not {expected:e}");
    }

    // The expected values are from the continued fractions and series of the
    // incomplete beta and gamma functions, computed with 50 digits.

    #[test]
    fn t_and_f_far_from_everyday() {
        for (alpha, df, expected) in [
            (0.05, 999999.0, 1.9599663568164793),
            (0.05, 1e8, 1.9599640082627667),
            (1e-15, 1e8, 8.026860195537466),
            (1e-300, 1e8, 37.06591528298065),
            (1e-10, 10.0, 27.31872487426254),
            (1e-300, 1000.0, 54.34178214942202),
            // The normal distribution
            (0.05, 1e15, 1.959963984540054),
            (0.05, 1e300, 1.959963984540054),
            (0.05, f64::MAX, 1.959963984540054),
            (0.05, f64::INFINITY, 1.959963984540054),
        ] {
            let what = format!("two-tailed t {alpha:e} {df:e}");
            assert_close(&what, student_t_two_tailed(alpha, df), expected);
        }
        for (p, df, expected) in [
            (1e-20, 1.0, -1.0 / (PI * 1e-20)),
            (1e-300, 5.0, -1.5683925590993378e+60),
            (1e-15, 1e7, -7.94135804523866),
            (0.3, 1e7, -0.5244005294232538),
            (1e-300, 1e300, -37.04709629936121),
        ] {
            assert_close(&format!("t {p:e} {df:e}"), student_t(p, df), expected);
        }
        for (p, df1, df2, expected) in [
            (0.05, 1e8, 1e8, 0.999671083377982),
            (0.975, 1.0, 1e8, 5.023886338631484),
            (0.975, 1e8, 1.0, 1018.2582646233769),
            (1e-15, 3.0, 1e7, 8.059959367474175e-11),
            (1e-300, 5.0, 10.0, 5.660982999329144e-121),
            // Chi-squared with 1 degree of freedom, and its inverse
            (0.95, 1.0, 1e300, 3.841458820694124),
            (0.05, 1e300, 1.0, 1.0 / 3.841458820694124),
            (0.01, 1e300, 1e300, 1.0),
        ] {
            let what = format!("F {p:e} {df1:e} {df2:e}");
            assert_close(&what, fisher(p, 1.0 - p, df1, df2), expected);
        }
        let far = fisher(1.0, 1e-300, 5.0, 10.0);
        assert_close("F with 1E-300 above", far, 3.2726010774973156e60);
        let far = fisher(1.0, 1e-20, 1e6, 1e6);
        assert_close("F with 1E-20 above", far, 1.018697466124138);
    }

    #[test]
    fn gamma_and_beta_far_from_everyday() {
        for (p, shape, scale, expected) in [
            (1e-300, 1.5, 2.0, 2.4179879310247046e-200),
            (1e-10, 0.5, 2.0, 1.5707963267948968e-20),
            (0.975, 5e9, 2.0, 10000277182.65917),
            (1e-300, 5e7, 2.0, 99476988.86683384),
            (0.5, 9.0, 1e-12, 8.668951184370372e-12),
            (0.1, 0.01, 1.0, 5.6607381470619397e-101),
            (0.975, 1e9, 1e-9, 1.000061980450378),
            (1e-15, 1e6, 1.0, 992079.3306128912),
            (0.5, 1.0, 1e-300, 2f64.ln() * 1e-300),
            (0.5, 1.0, 1e300, 2f64.ln() * 1e300),
            (0.5, 1e20, 1.0, 1e20),
            (0.5, 1e300, 1.0, 1e300),
        ] {
            let what = format!("gamma {p:e} {shape:e} {scale:e}");
            assert_close(&what, gamma(p, 1.0 - p, shape, scale), expected);
        }
        let far = gamma(1.0, 1e-300, 1.5, 2.0);
        assert_close("chi-squared with 1E-300 above", far, 1388.3367738546858);
        for (p, a, b, expected) in [
            (1e-5, 0.1, 0.1, 8.869280655550274e-48),
            (0.7, 0.01, 0.5, 1.272983942918635e-15),
            (0.5, 1e8, 1e8, 0.5),
            (0.975, 1e8, 0.5, 0.9999999999950897),
            (1e-300, 5.0, 5.0, 3.8012452545008436e-61),
            (0.3, 1e300, 1e300, 0.5),
            (0.3, 1e300, 1.0, 1.0),
            // Either 0 or 1, and 1 in a / (a + b) of the cases
            (0.6, 3e-300, 1e-300, 1.0),
            (0.6, 3e-30, 1e-30, 1.0),
        ] {
            assert_close(&format!("beta {p:e} {a:e} {b:e}"), beta(p, a, b), expected);
        }
        assert_eq!(beta(0.2, 3e-300, 1e-300), 0.0);
        assert_eq!(beta(0.3, 1e-300, 1e300), 0.0);
    }

    #[test]
    fn everyday_parameters_give_what_statrs_gives() {
        let same = |what: String, value: f64, old: f64| {
            assert_eq!(value.to_bits(), old.to_bits(), "{what}: {value:e}, was {old:e}");
        };
        for p in [0.001, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 0.75, 0.9, 0.95, 0.975, 0.99] {
            for df in [1, 2, 3, 4, 5, 7, 10, 15, 20, 30, 50, 99, 100, 200, 500, 1000] {
                let df = f64::from(df);
                let what = format!("{p} {df}");
                let t = StudentsT::new(0.0, 1.0, df).unwrap();
                same(format!("t {what}"), student_t(p, df), t.inverse_cdf(p));
                let two_tailed = student_t_two_tailed(p, df);
                same(format!("2T {what}"), two_tailed, t.inverse_cdf(1.0 - p / 2.0));
                let old = ChiSquared::new(df).unwrap().inverse_cdf(p);
                same(format!("chi {what}"), gamma(p, 1.0 - p, df / 2.0, 2.0), old);
                for other in [1.0, 2.0, 6.0, 12.0, 60.0, 120.0] {
                    let what = format!("{p} {df} {other}");
                    let old = FisherSnedecor::new(df, other).unwrap().inverse_cdf(p);
                    same(format!("F {what}"), fisher(p, 1.0 - p, df, other), old);
                    let old = Beta::new(df / 2.0, other / 2.0).unwrap().inverse_cdf(p);
                    same(format!("beta {what}"), beta(p, df / 2.0, other / 2.0), old);
                    let old = Gamma::new(df, 1.0 / other).unwrap().inverse_cdf(p);
                    same(format!("gamma {what}"), gamma(p, 1.0 - p, df, other), old);
                }
            }
        }
    }

    #[test]
    fn every_parameter_gives_a_quantile() {
        let least = f64::from_bits(1);
        let ps = [
            0.0,
            least,
            1e-300,
            1e-20,
            1e-7,
            1e-6,
            0.3,
            0.5,
            0.7,
            1.0 - 1e-6,
            1.0 - 1e-16,
            1.0,
        ];
        let small = [least, 1e-300, 1e-150, 1e-20, 1e-5, 0.3, 0.5, 1.0, 7.5];
        let large = [500.0, 501.0, 1e5, 1e8, 1e17, 1e20, 1e150, 1e300, f64::MAX];
        let shapes = || small.into_iter().chain(large);
        // Grows with p, give or take the last digits where one solver takes over
        let grows = |what: String, quantile: &dyn Fn(f64) -> f64| {
            let mut last = f64::NEG_INFINITY;
            for p in ps {
                let x = quantile(p);
                let slack = if last.is_finite() { 1e-6 * last.abs() } else { 0.0 };
                assert!(x >= last - slack, "{what} at {p:e}: {x:e} after {last:e}");
                last = x;
            }
        };
        // Degrees of freedom are 1 or more
        for a in shapes() {
            if a >= 1.0 {
                grows(format!("t {a:e}"), &|p| student_t(p, a));
            }
            for b in shapes() {
                if a >= 1.0 && b >= 1.0 {
                    grows(format!("F {a:e} {b:e}"), &|p| fisher(p, 1.0 - p, a, b));
                }
                grows(format!("beta {a:e} {b:e}"), &|p| beta(p, a, b));
                grows(format!("gamma {a:e} {b:e}"), &|p| gamma(p, 1.0 - p, a, b));
            }
        }
        assert!(student_t(0.3, f64::NAN).is_nan());
        assert!(gamma(0.3, 0.7, f64::NAN, 1.0).is_nan());
    }
}
