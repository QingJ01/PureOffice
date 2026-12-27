//! pureoffice: probabilities and densities of the t, F, beta, gamma, Poisson,
//! binomial, negative binomial and hypergeometric distributions, in a bounded
//! number of steps whatever the parameters are.
//!
//! `statrs` is fine for everyday parameters, which get what they always got, to
//! the last bit. Beyond them its series for the gamma distribution takes forever
//! (shape 10^20) and its fraction for the beta distribution stops too early: with
//! 10^10 degrees of freedom, P(F <= 1) is -13.9. Its densities multiply numbers
//! that overflow, for the F distribution from 100 degrees of freedom on. So
//! everything else is an integral over `quantile::Curve`; see there.

use std::f64::consts::PI;
use std::ops::RangeInclusive;

use statrs::distribution::{
    Beta, Binomial, Continuous, ContinuousCDF, Discrete, DiscreteCDF, FisherSnedecor, Gamma,
    Hypergeometric, NegativeBinomial, Poisson, StudentsT,
};

use super::quantile::{integral, log_rest, stirling_rest, Curve};

/// With shapes in this range the cumulative functions of `statrs` have 9 digits
/// right.
const USUAL_SHAPES: RangeInclusive<f64> = 0.1..=1e4;
/// Less than this as 1 - P has lost too many digits.
const USUAL_REST: f64 = 1e-10;
/// The relative error up to which a density of `statrs` stays as it is.
const USUAL_ERROR: f64 = 1e-9;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Part {
    /// P(X <= x)
    Lower,
    /// P(X > x)
    Upper,
    /// The density at x, or P(X = x)
    Density,
}

impl Part {
    pub(super) fn of(cumulative: bool) -> Part {
        if cumulative {
            Part::Lower
        } else {
            Part::Density
        }
    }

    fn mirrored(self) -> Part {
        match self {
            Part::Lower => Part::Upper,
            Part::Upper => Part::Lower,
            Part::Density => Part::Density,
        }
    }
}

/// `Upper` as 1 - `lower`, and `lower` itself, where these are right.
fn usual_part(part: Part, lower: f64) -> Option<f64> {
    if part == Part::Lower {
        return Some(lower);
    }
    Some(1.0 - lower).filter(|rest| *rest >= USUAL_REST)
}

/// For where P is 0 or 1.
fn plain_part(part: Part, lower: f64) -> f64 {
    if part == Part::Upper {
        1.0 - lower
    } else {
        lower
    }
}

fn usual_density(usual: f64, exact: f64) -> f64 {
    if (usual - exact).abs() <= USUAL_ERROR * exact {
        usual
    } else {
        exact
    }
}

/// For `Density` that of u: divide it by the derivative of x by u.
fn curve_part(part: Part, u: f64, (curve, mirrored): (Curve, bool)) -> f64 {
    let (part, u) = if mirrored { (part.mirrored(), -u) } else { (part, u) };
    if part == Part::Density {
        return (curve.peak + curve.log_density(u)).exp();
    }
    // The tail that does not contain the peak
    let (outer, side) = if u < 0.0 { (Part::Lower, -1.0) } else { (Part::Upper, 1.0) };
    let tail = if u.is_infinite() || curve.log_density(u) == f64::NEG_INFINITY {
        0.0
    } else {
        curve.log_tail(u, side).0.exp().min(1.0)
    };
    if part == outer {
        tail
    } else {
        1.0 - tail
    }
}

/// ln(1 + `off`), where `off` has all its digits, or else `far`.
fn log_ratio(off: f64, far: impl Fn() -> f64) -> f64 {
    if off.abs() < 0.5 {
        off.ln_1p()
    } else {
        far()
    }
}

/// For the odds x / (1 - x), with x from Beta(a, b).
fn beta_part(part: Part, x: f64, a: f64, b: f64) -> f64 {
    // x / (1 - x) over a / b, less 1. For large shapes it is close to 0
    let rest = 1.0 - x;
    let product = rest * a;
    let off = (x.mul_add(b, -product) - rest.mul_add(a, -product)) / product;
    let u = log_ratio(off, || x.ln() - rest.ln() - (a.ln() - b.ln()));
    curve_part(part, u, Curve::odds(a, b))
}

fn gamma_part(part: Part, x: f64, shape: f64, scale: f64) -> f64 {
    let mean = shape * scale;
    let off = (x - mean - shape.mul_add(scale, -mean)) / mean;
    let u = log_ratio(off, || x.ln() - shape.ln() - scale.ln());
    curve_part(part, u, (Curve::gamma(shape), false))
}

pub(super) fn student_t(part: Part, t: f64, df: f64) -> f64 {
    let Ok(dist) = StudentsT::new(0.0, 1.0, df) else {
        return f64::NAN;
    };
    if t.is_nan() {
        return t;
    }
    // T² is from F(1, df), and either sign of T is as likely. The density at 0
    // is that at 1E-150
    let curve = Curve::odds(0.5, 0.5 * df);
    let u = 2.0 * t.abs().max(1e-150).ln();
    if part == Part::Density {
        return usual_density(dist.pdf(t), curve_part(part, u, curve) / t.abs().max(1e-150));
    }
    if USUAL_SHAPES.contains(&(0.5 * df)) && t.abs() <= 1e100 {
        if let Some(usual) = usual_part(part, dist.cdf(t)) {
            return usual;
        }
    }
    let beyond = 0.5 * curve_part(Part::Upper, u, curve);
    if (part == Part::Upper) == (t > 0.0) {
        beyond
    } else {
        1.0 - beyond
    }
}

pub(super) fn fisher(part: Part, x: f64, df1: f64, df2: f64) -> f64 {
    let Ok(dist) = FisherSnedecor::new(df1, df2) else {
        return f64::NAN;
    };
    if x <= 0.0 {
        return plain_part(part, 0.0);
    }
    let exact = || curve_part(part, x.ln(), Curve::odds(0.5 * df1, 0.5 * df2));
    if part == Part::Density {
        return usual_density(dist.pdf(x), exact() / x);
    }
    let odds = df1 * x / df2;
    if USUAL_SHAPES.contains(&(0.5 * df1))
        && USUAL_SHAPES.contains(&(0.5 * df2))
        && (1e-300..=1.0 / USUAL_REST).contains(&odds)
    {
        if let Some(usual) = usual_part(part, dist.cdf(x)) {
            return usual;
        }
    }
    exact()
}

pub(super) fn beta(part: Part, x: f64, a: f64, b: f64) -> f64 {
    let Ok(dist) = Beta::new(a, b) else {
        return f64::NAN;
    };
    let inside = x > 0.0 && x < 1.0;
    if part == Part::Density {
        let usual = dist.pdf(x);
        if !inside {
            return usual;
        }
        // The curve does not tell shapes under 1E-20 apart
        let exact = if a.max(b) < 1e-20 { a / (a + b) * b } else { beta_part(part, x, a, b) };
        return usual_density(usual, exact / (x * (1.0 - x)));
    }
    if !inside {
        return plain_part(part, dist.cdf(x));
    }
    if USUAL_SHAPES.contains(&a) && USUAL_SHAPES.contains(&b) {
        if let Some(usual) = usual_part(part, dist.cdf(x)) {
            return usual;
        }
    }
    beta_part(part, x, a, b)
}

/// Chi-squared is the one with shape df / 2 and scale 2.
pub(super) fn gamma(part: Part, x: f64, shape: f64, scale: f64) -> f64 {
    let Ok(dist) = Gamma::new(shape, 1.0 / scale) else {
        return f64::NAN;
    };
    if part == Part::Density {
        let usual = dist.pdf(x);
        if x <= 0.0 {
            return usual;
        }
        return usual_density(usual, gamma_part(part, x, shape, scale) / x);
    }
    let everyday = 1e-100..=1e100;
    if x <= 0.0
        || USUAL_SHAPES.contains(&shape) && everyday.contains(&scale) && everyday.contains(&x)
    {
        return if part == Part::Lower { dist.cdf(x) } else { dist.sf(x) };
    }
    gamma_part(part, x, shape, scale)
}

pub(super) fn poisson(part: Part, k: u64, mean: f64) -> f64 {
    // More than k events until `mean` is the same as less than `mean` until
    // event k + 1
    let shape = k as f64 + 1.0;
    if part == Part::Density {
        let Ok(dist) = Poisson::new(mean) else {
            return f64::NAN;
        };
        return usual_density(dist.pmf(k), gamma_part(part, mean, shape, 1.0) / mean);
    }
    gamma(part.mirrored(), mean, shape, 1.0)
}

pub(super) fn binomial(part: Part, k: u64, trials: u64, p: f64) -> f64 {
    let Ok(dist) = Binomial::new(p, trials) else {
        return f64::NAN;
    };
    let certain = k > trials || p <= 0.0 || p >= 1.0;
    let (a, b) = (k as f64 + 1.0, trials.saturating_sub(k) as f64);
    if part == Part::Density {
        let usual = dist.pmf(k);
        if certain {
            return usual;
        }
        let density = beta_part(part, p, a, b + 1.0) / (p * (1.0 - p));
        return usual_density(usual, density / (trials as f64 + 1.0));
    }
    if certain || k == trials {
        return plain_part(part, dist.cdf(k));
    }
    if USUAL_SHAPES.contains(&(trials as f64)) {
        if let Some(usual) = usual_part(part, dist.cdf(k)) {
            return usual;
        }
    }
    beta_part(part.mirrored(), p, a, b)
}

/// P(first <= X <= last)
pub(super) fn binomial_range(first: u64, last: u64, trials: u64, p: f64) -> f64 {
    if first == 0 {
        return binomial(Part::Lower, last, trials, p);
    }
    let between = |part: Part| {
        (binomial(part, last, trials, p) - binomial(part, first - 1, trials, p)).abs()
    };
    let usual = between(Part::Lower);
    if USUAL_SHAPES.contains(&(trials as f64)) && usual >= USUAL_REST {
        return usual;
    }
    if last - first < 1000 {
        return (first..=last).map(|k| binomial(Part::Density, k, trials, p)).sum();
    }
    if first as f64 > trials as f64 * p {
        between(Part::Upper)
    } else {
        usual
    }
}

/// `k` failures before success number `successes`.
pub(super) fn negative_binomial(part: Part, k: u64, successes: f64, p: f64) -> f64 {
    let Ok(dist) = NegativeBinomial::new(successes, p) else {
        return f64::NAN;
    };
    let b = k as f64 + 1.0;
    if part == Part::Density {
        let density = beta_part(part, p, successes, b) / (1.0 - p);
        return usual_density(dist.pmf(k), density / (successes + k as f64));
    }
    if USUAL_SHAPES.contains(&successes) && USUAL_SHAPES.contains(&b) {
        if let Some(usual) = usual_part(part, dist.cdf(k)) {
            return usual;
        }
    }
    beta_part(part, p, successes, b)
}

/// `k` successes among `draws` out of a population with `successes`.
pub(super) fn hypergeometric(
    part: Part,
    k: u64,
    draws: u64,
    successes: u64,
    population: u64,
) -> f64 {
    let Ok(dist) = Hypergeometric::new(population, successes, draws) else {
        return f64::NAN;
    };
    let fewest = draws.saturating_sub(population - successes);
    let most = draws.min(successes);
    if part == Part::Density {
        let exact = if (fewest..=most).contains(&k) {
            Table::new(k, draws, successes, population).log_probability(0.0).exp()
        } else {
            0.0
        };
        return usual_density(dist.pmf(k), exact);
    }
    if k < fewest || k >= most {
        return plain_part(part, if k < fewest { 0.0 } else { 1.0 });
    }
    if part == Part::Lower && USUAL_SHAPES.contains(&(population as f64)) {
        return dist.cdf(k);
    }
    let table = Table::new(k, draws, successes, population);
    let (outer, tail) = if table.off <= 0.0 {
        (Part::Lower, table.tail(-1.0))
    } else {
        (Part::Upper, Table::new(k + 1, draws, successes, population).tail(1.0))
    };
    if part == outer {
        tail
    } else {
        1.0 - tail
    }
}

/// How many of the drawn and of the others are successes and are not.
struct Table {
    /// Drawn successes, other successes, drawn failures, other failures.
    counts: [f64; 4],
    /// The counts to expect.
    means: [f64; 4],
    /// The first count less its mean. The others are off by as much.
    off: f64,
    /// The part of `log_probability` that is the same for all counts.
    margins: f64,
}

impl Table {
    const SIGNS: [f64; 4] = [1.0, -1.0, -1.0, 1.0];

    fn new(k: u64, draws: u64, successes: u64, population: u64) -> Table {
        let (others, failures) = (population - draws, population - successes);
        let all = population as f64;
        let product = |a: u64, b: u64| u128::from(a) * u128::from(b);
        let mean = |a: u64, b: u64| product(a, b) as f64 / all;
        // Exact: the counts can have 19 digits
        let (is, expected) = (product(k, population), product(draws, successes));
        let off = is.abs_diff(expected) as f64 / all;
        Table {
            counts: [k, successes - k, draws - k, failures - (draws - k)].map(|n| n as f64),
            means: [
                mean(draws, successes),
                mean(others, successes),
                mean(draws, failures),
                mean(others, failures),
            ],
            off: if is < expected { -off } else { off },
            margins: [draws, others, successes, failures]
                .map(|n| log_factorial_rest(n as f64))
                .iter()
                .sum::<f64>()
                - log_factorial_rest(all),
        }
    }

    /// ln P(X = k + more)
    fn log_probability(&self, more: f64) -> f64 {
        let mut log = self.margins;
        for ((count, mean), sign) in self.counts.iter().zip(self.means).zip(Table::SIGNS) {
            let count = count + sign * more;
            let off = sign * (self.off + more);
            if count < 0.0 {
                return f64::NEG_INFINITY;
            }
            // count ln(count / mean) - off, without cancellation
            log -= if count == 0.0 {
                mean
            } else if off.abs() > 0.3 * count {
                count * (count / mean).ln() - off
            } else {
                count * log_rest(-off / count)
            };
            log -= log_factorial_rest(count);
        }
        log
    }

    /// P(X >= k) for `side` 1 and k above the mean, P(X <= k) for -1.
    fn tail(&self, side: f64) -> f64 {
        let top = self.log_probability(0.0);
        let [mut a, mut b, mut c, mut d] = self.counts;
        if side < 0.0 {
            (a, b, c, d) = (b, a, d, c);
        }
        // Now b and c shrink
        let (mut term, mut sum) = (1.0, 1.0);
        for _ in 0..20_000 {
            term *= b * c / ((a + 1.0) * (d + 1.0));
            sum += term;
            if term <= 1e-17 * sum {
                return top.exp() * sum;
            }
            (a, b, c, d) = (a + 1.0, b - 1.0, c - 1.0, d + 1.0);
        }
        // This many terms are a smooth curve. By Euler and Maclaurin their sum
        // is the integral from half a term before, and 1/24 of the slope there
        let density = |more: f64| (self.log_probability(more) - top).exp();
        let slope_and_bend = |more: f64| {
            let counts = [0, 1, 2, 3].map(|i| self.counts[i] + Table::SIGNS[i] * more);
            let slope = ((counts[1] / counts[0]) * (counts[2] / counts[3])).ln();
            (slope.abs(), counts.iter().map(|count| 1.0 / count).sum())
        };
        let start = -0.5 * side;
        let area = integral(start, side, f64::INFINITY, density, slope_and_bend);
        top.exp() * (area + (1.0 - density(-side)) / 24.0)
    }
}

/// ln n! - (n ln n - n)
fn log_factorial_rest(n: f64) -> f64 {
    if n == 0.0 {
        return 0.0;
    }
    0.5 * (2.0 * PI * n).ln() + stirling_rest(n)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// Everything that is not beyond 1 - 1E-10 or under 1E-10 is as it was.
    #[test]
    fn everyday_parameters_give_what_statrs_gives() {
        let same = |what: &str, value: f64, usual: f64| {
            assert_eq!(value.to_bits(), usual.to_bits(), "{what}: {value:e}, not {usual:e}");
        };
        let shapes = [1.0, 2.0, 3.0, 5.0, 10.0, 30.0, 60.0, 120.0];
        for x in [0.2, 0.5, 0.9, 1.0, 1.1, 1.5, 2.0, 3.0] {
            for a in shapes {
                let what = format!("{x} {a}");
                let t = StudentsT::new(0.0, 1.0, a).unwrap();
                same(&what, student_t(Part::Lower, x, a), t.cdf(x));
                same(&what, student_t(Part::Upper, x, a), 1.0 - t.cdf(x));
                same(&what, student_t(Part::Density, -x, a), t.pdf(-x));
                let g = Gamma::new(a, 1.0 / 2.5).unwrap();
                same(&what, gamma(Part::Lower, x * a, a, 2.5), g.cdf(x * a));
                same(&what, gamma(Part::Upper, x * a, a, 2.5), g.sf(x * a));
                same(&what, gamma(Part::Density, x * a, a, 2.5), g.pdf(x * a));
                let k = (x * a) as u64;
                let events = Poisson::new(a).unwrap();
                same(&what, poisson(Part::Lower, k, a), events.cdf(k));
                same(&what, poisson(Part::Density, k, a), events.pmf(k));
                for b in shapes {
                    let what = format!("{x} {a} {b}");
                    let f = FisherSnedecor::new(a, b).unwrap();
                    same(&what, fisher(Part::Lower, x, a, b), f.cdf(x));
                    let share = Beta::new(a, b).unwrap();
                    same(&what, beta(Part::Lower, x / 3.1, a, b), share.cdf(x / 3.1));
                    same(&what, beta(Part::Density, x / 3.1, a, b), share.pdf(x / 3.1));
                    let (k, n) = (a as u64, (a + b) as u64);
                    let wins = Binomial::new(x / 3.1, n).unwrap();
                    same(&what, binomial(Part::Lower, k, n, x / 3.1), wins.cdf(k));
                    same(&what, binomial(Part::Density, k, n, x / 3.1), wins.pmf(k));
                    let failures = NegativeBinomial::new(b, x / 3.1).unwrap();
                    same(&what, negative_binomial(Part::Lower, k, b, x / 3.1), failures.cdf(k));
                    let urn = Hypergeometric::new(500, n, 100).unwrap();
                    same(&what, hypergeometric(Part::Lower, k, 100, n, 500), urn.cdf(k));
                    same(&what, hypergeometric(Part::Density, k, 100, n, 500), urn.pmf(k));
                }
            }
        }
    }

    /// Where `statrs` ends and `Curve` begins there is no step.
    #[test]
    fn both_ways_meet() {
        let near = |what: &str, value: f64, other: f64| {
            // As 1 - P a small one has fewer digits
            let error = (value - other).abs();
            assert!(error <= 1e-9 * other + 1e-15, "{what}: {value:e} and {other:e}");
        };
        let edge = *USUAL_SHAPES.end();
        for z in [-6.0, -2.0, -0.1, 0.0, 0.1, 2.0, 6.0] {
            let x = edge + z * edge.sqrt();
            for part in [Part::Lower, Part::Upper, Part::Density] {
                let share = 0.5 + 0.35 * z / edge.sqrt();
                let per = |unit: f64| if part == Part::Density { unit } else { 1.0 };
                let exact = gamma_part(part, x, edge, 1.0) / per(x);
                near("gamma", gamma(part, x, edge, 1.0), exact);
                let exact = beta_part(part, share, edge, edge) / per(share * (1.0 - share));
                near("beta", beta(part, share, edge, edge), exact);
            }
        }
    }

    /// Far more terms than are added one by one.
    #[test]
    fn many_terms_of_the_hypergeometric_distribution() {
        let (draws, successes, population) = (3_000_000_000, 500_000_000, 9_000_000_000);
        let first = 166_600_000;
        let step = 40_000;
        let lower = |k| hypergeometric(Part::Lower, k, draws, successes, population);
        for k in [first, first + step, first + 2 * step] {
            // The probabilities in between, added one by one
            let sum: f64 = (k + 1..=k + step)
                .map(|k| hypergeometric(Part::Density, k, draws, successes, population))
                .sum();
            let error = (lower(k + step) - lower(k) - sum).abs();
            assert!(error < 1e-13, "{k}: {error:e}");
        }
    }

    #[test]
    fn every_parameter_gives_a_probability() {
        let xs = [5e-324, 1e-300, 1e-9, 0.3, 1.0, 2.0, 1e9, 1e20, 1e300, f64::MAX];
        let shapes = [1e-300, 1e-20, 0.01, 0.5, 1.0, 40.0, 1e5, 1e10, 1e20, 1e300, f64::MAX];
        let check = |what: String, of: &dyn Fn(Part) -> f64| {
            let (lower, upper, density) = (of(Part::Lower), of(Part::Upper), of(Part::Density));
            assert!((0.0..=1.0).contains(&lower), "{what}: lower {lower:e}");
            assert!((0.0..=1.0).contains(&upper), "{what}: upper {upper:e}");
            assert!((lower + upper - 1.0).abs() < 1e-10, "{what}: {lower:e} and {upper:e}");
            assert!(density >= 0.0, "{what}: density {density:e}");
        };
        for x in xs {
            for a in shapes {
                if a >= 1.0 {
                    check(format!("t {x:e} {a:e}"), &|part| student_t(part, x, a));
                    check(format!("t -{x:e} {a:e}"), &|part| student_t(part, -x, a));
                }
                check(format!("poisson {x:e} {a:e}"), &|part| poisson(part, x as u64, a));
                for b in shapes {
                    let what = format!("{x:e} {a:e} {b:e}");
                    check(format!("gamma {what}"), &|part| gamma(part, x, a, b));
                    if a >= 1.0 && b >= 1.0 {
                        check(format!("f {what}"), &|part| fisher(part, x, a, b));
                    }
                    if x < 1.0 {
                        check(format!("beta {what}"), &|part| beta(part, x, a, b));
                        let (k, n) = (a as u64, (a as u64).saturating_add(b as u64));
                        check(format!("binomial {what}"), &|part| binomial(part, k, n, x));
                        if b >= 1.0 {
                            let of = |part| negative_binomial(part, k, b, x);
                            check(format!("negative binomial {what}"), &of);
                        }
                    }
                }
            }
        }
    }
}
