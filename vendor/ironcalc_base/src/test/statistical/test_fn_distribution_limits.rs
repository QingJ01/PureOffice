#![allow(clippy::unwrap_used)]
#![allow(clippy::panic)]

use crate::cell::CellValue;
use crate::test::util::{assert_values_in_time, evaluate_in_time};

#[test]
fn inverses_are_right_for_extreme_parameters() {
    assert_values_in_time(&[
        ("=CONFIDENCE.T(0.05,1,1E6)", 0.001_959_966_356_816_479),
        ("=CONFIDENCE.T(0.05,1,1E10)", 1.9599639847772815e-5),
        ("=CONFIDENCE.T(0.05,3,1E300)", 5.879891953620162e-150),
        ("=CONFIDENCE.T(1E-300,1,1E300)", 3.706578788077213e-149),
        ("=T.INV(1E-300,1E300)", -37.04709629936121),
        ("=T.INV(0.975,1E10)", 1.959963984777281),
        ("=T.INV.2T(0.05,1E8)", 1.9599640082627667),
        ("=T.INV.2T(1E-300,1000)", 54.34178214942202),
        ("=TINV(0.05,1E15)", 1.959963984540054),
        ("=CHISQ.INV(1E-300,3)", 2.4179879310247046e-200),
        ("=CHISQ.INV(0.975,1E10)", 10000277182.65917),
        ("=CHISQ.INV.RT(1E-300,3)", 1388.3367738546858),
        ("=CHIINV(1E-20,1E6)", 1013155.5114960591),
        ("=F.INV(0.95,1,1E300)", 3.841458820694124),
        ("=F.INV(0.05,1E8,1E8)", 0.999671083377982),
        ("=F.INV.RT(1E-300,5,10)", 3.2726010774973156e60),
        ("=FINV(1E-20,1E6,1E6)", 1.018697466124138),
        ("=GAMMA.INV(0.5,1E300,1)", 1e300),
        ("=GAMMA.INV(0.5,9,1E-12)", 8.668951184370372e-12),
        ("=GAMMAINV(1E-15,1E6,1)", 992079.3306128912),
        ("=BETA.INV(0.00001,0.1,0.1)", 8.869280655550274e-48),
        ("=BETA.INV(0.5,1E300,1E300)", 0.5),
        ("=BETAINV(0.975,1E8,0.5,1,3)", 1.0 + 2.0 * 0.9999999999950897),
    ]);
}

/// The expected values are from series and continued fractions computed with 50
/// digits.
#[test]
fn distributions_are_right_for_extreme_parameters() {
    assert_values_in_time(&[
        ("=GAMMA.DIST(1E10,1E10,1,TRUE)", 0.5000013298076014),
        ("=GAMMA.DIST(1E10,1E10,1,FALSE)", 3.989422803981082e-6),
        ("=GAMMA.DIST(1E20,1E20,1,TRUE)", 0.500000000013298),
        ("=GAMMA.DIST(1E20,1E20,1,FALSE)", 3.989422804014327e-11),
        ("=GAMMA.DIST(1E300,1E300,1,TRUE)", 0.5),
        ("=GAMMA.DIST(5,2,1E-310,TRUE)", 1.0),
        ("=GAMMADIST(10,150,0.01,FALSE)", 1.3326495128573067e-246),
        ("=CHISQ.DIST(1E10,1E10,TRUE)", 0.5000018806319452),
        ("=CHISQ.DIST(1500,100,FALSE)", 1.1803358960100939e-248),
        ("=CHIDIST(1.0001E10,1E10)", 7.700106542859515e-13),
        ("=CHISQ.TEST({1000,2},{500,502})", 4.86701017170062e-219),
        ("=POISSON.DIST(999000,1E6,TRUE)", 0.1587762998117256),
        ("=POISSON.DIST(1E10,1E10,TRUE)", 0.5000026596152026),
        ("=POISSON.DIST(1E8,1E8,FALSE)", 3.989422800689808e-5),
        ("=POISSON.DIST(1E18,1E18,FALSE)", 3.9894228040143266e-10),
        ("=POISSON.DIST(5,1E300,TRUE)", 0.0),
        ("=F.DIST(1,1E9,1E10,TRUE)", 0.5000051032867981),
        ("=F.DIST(2,1,1E10,TRUE)", 0.8427007929185818),
        ("=F.DIST(1,100,100,FALSE)", 1.989730934679469),
        ("=F.DIST(1.1,1000,2000,FALSE)", 1.4340233216563594),
        ("=F.DIST.RT(50,10,30)", 6.114705318904912e-16),
        ("=FDIST(1,1E300,1E300)", 0.5),
        ("=T.DIST(1.96,1E10,TRUE)", 0.9750021048379152),
        ("=T.DIST(1.96,1E7,FALSE)", 0.05844095320871509),
        ("=T.DIST(1.96,1E300,TRUE)", 0.9750021048517795),
        ("=T.DIST.RT(20,30)", 3.3745418328856433e-19),
        ("=T.DIST.2T(20,30)", 6.749083665771287e-19),
        ("=TDIST(1.96,1E10,2)", 2.0 * (1.0 - 0.9750021048379152)),
        ("=BETA.DIST(0.5,1E10,1.00001E10,TRUE)", 0.7602493896741624),
        ("=BETA.DIST(0.5,1E8,1E8,FALSE)", 11283.791656850386),
        ("=BETADIST(1E-10,1,1E10)", 0.6321205588469516),
        ("=BINOM.DIST(5E9,1E10,0.5,TRUE)", 0.5000039894228039),
        ("=BINOM.DIST(5E9,1E10,0.5,FALSE)", 7.978845607829183e-6),
        ("=BINOM.DIST(3,1E10,1E-10,TRUE)", 0.9810118431299775),
        ("=BINOM.DIST.RANGE(1000,0.5,700,1000)", 8.832839003975068e-38),
        ("=BINOM.DIST.RANGE(1E10,0.5,5E9,5.00005E9)", 0.34135115518649356),
        ("=BINOM.DIST.RANGE(1E10,0.5,5E9)", 7.978845607829183e-6),
        ("=NEGBINOM.DIST(1E10,1E10,0.5,TRUE)", 0.5000028209479177),
        ("=NEGBINOM.DIST(1E10,1E10,0.5,FALSE)", 2.8209479177035198e-6),
        ("=HYPGEOM.DIST(500,1000,1000,2000,FALSE)", 0.03566910390358188),
        ("=HYPGEOM.DIST(249000,1E6,5E5,2E6,TRUE)", 0.0005485653196051645),
        ("=HYPGEOM.DIST(251000,1E6,5E5,2E6,TRUE)", 0.9994577251926373),
        ("=HYPGEOM.DIST(24996000,1E8,5E7,2E8,TRUE)", 0.09573696756643112),
        ("=HYPGEOM.DIST(24996000,1E8,5E7,2E8,FALSE)", 5.550427986642966e-5),
    ]);
}

/// What they gave before the solvers were bounded.
#[test]
fn everyday_parameters_give_what_they_always_did() {
    assert_values_in_time(&[
        ("=CONFIDENCE.T(0.05,1,2)", 8.98464353209375),
        ("=CONFIDENCE.T(0.05,2.5,30)", 0.9335153418951071),
        ("=CONFIDENCE.T(0.01,50000,1000)", 4080.5392735979376),
        ("=T.INV(0.975,10)", 2.228138851986273),
        ("=T.INV(0.001,1)", -318.30883898555055),
        ("=T.INV.2T(0.05,30)", 2.042272456301077),
        ("=T.INV.2T(0.999,999)", 0.0012536281592890046),
        ("=TINV(0.01,120)", 2.6174211451068845),
        ("=CHISQ.INV(0.25,2)", 0.5753641443014741),
        ("=CHISQ.INV(0.95,1000)", 1074.679448803442),
        ("=CHISQ.INV.RT(0.05,1)", 3.841458820694131),
        ("=CHIINV(0.01,99)", 134.64161685578802),
        ("=F.INV(0.95,5,10)", 3.325834530413002),
        ("=F.INV(0.025,1,1000)", 0.0009825607571030419),
        ("=F.INV.RT(0.05,3,30)", 2.9222771906451865),
        ("=FINV(0.001,1000,1)", 636301.1604444467),
        ("=GAMMA.INV(0.25,1,1)", 0.28768207173927995),
        ("=GAMMA.INV(0.9,30,50000)", 1859925.1429842098),
        ("=GAMMAINV(0.1,2.5,2.5)", 2.012884983702907),
        ("=BETA.INV(0.1,3,10)", 0.09565290556860336),
        ("=BETA.INV(0.5,499,1)", 0.9986118918103116),
        ("=BETAINV(0.95,8.5,4.5,1,3)", 2.6977473712486835),
        ("=GAMMA.DIST(5,3,2.5,TRUE)", 0.32332358381693527),
        ("=GAMMA.DIST(5,3,2.5,FALSE)", 0.10826822658928982),
        ("=GAMMADIST(10,8.5,2.5,TRUE)", 0.03345333504685631),
        ("=CHISQ.DIST(10,5,TRUE)", 0.924764753853488),
        ("=CHISQ.DIST(10,5,FALSE)", 0.02833455534173439),
        ("=CHISQ.DIST.RT(15,8)", 0.059145459832684065),
        ("=POISSON.DIST(5,8,TRUE)", 0.19123606207962557),
        ("=POISSON.DIST(5,8,FALSE)", 0.09160366159257921),
        ("=F.DIST(3,5,10,TRUE)", 0.9344424379061563),
        ("=F.DIST(3,5,10,FALSE)", 0.05582673114557181),
        ("=F.DIST.RT(4,2,30)", 0.028844623295701255),
        ("=T.DIST(2,10,TRUE)", 0.9633059826146299),
        ("=T.DIST(1.96,120,FALSE)", 0.05916217670936369),
        ("=T.DIST.2T(2.5,20)", 0.021233545439133472),
        ("=BETA.DIST(0.3,2,3.5,TRUE)", 0.4117025023425667),
        ("=BETA.DIST(1.5,8,20,FALSE,1,3)", 2.291773549911985),
        ("=BINOM.DIST(33,100,0.3,TRUE)", 0.7792577612422363),
        ("=BINOM.DIST(33,100,0.3,FALSE)", 0.06853920493461213),
        ("=BINOM.DIST.RANGE(20,0.25,5,8)", 0.5442333297632588),
        ("=BINOM.INV(100,0.3,0.9)", 36.0),
        ("=NEGBINOM.DIST(10,20,0.7,TRUE)", 0.7303703863027124),
        ("=NEGBINOM.DIST(10,20,0.7,FALSE)", 0.09437446737467095),
        ("=HYPGEOM.DIST(2,10,4,20,TRUE)", 0.7089783281733733),
        ("=HYPGEOM.DIST(2,10,4,20,FALSE)", 0.4179566563467492),
    ]);
}

#[test]
fn every_inverse_comes_to_an_end() {
    let ps = ["1E-300", "1E-15", "0.05", "0.5", "0.999999999999999"];
    let shapes = ["1E-300", "0.1", "1", "2.5", "1E6", "1E10", "1E17", "1E300", "1.7E308"];
    let mut formulas = Vec::new();
    for shape in shapes {
        for p in ps {
            for function in ["T.INV", "T.INV.2T", "CHISQ.INV", "CHISQ.INV.RT"] {
                formulas.push(format!("={function}({p},{shape})"));
            }
            for scale in ["1E-300", "1", "1E300"] {
                formulas.push(format!("=CONFIDENCE.T({p},{scale},{shape})"));
                formulas.push(format!("=CONFIDENCE.NORM({p},{scale},{shape})"));
                formulas.push(format!("=GAMMA.INV({p},{shape},{scale})"));
                formulas.push(format!("=NORM.INV({p},{shape},{scale})"));
                formulas.push(format!("=LOGNORM.INV({p},{shape},{scale})"));
            }
            formulas.push(format!("=BINOM.INV({shape},0.3,{p})"));
            formulas.push(format!("=BINOM.INV({shape},1E-300,{p})"));
            for other in shapes {
                for function in ["F.INV", "F.INV.RT", "BETA.INV"] {
                    formulas.push(format!("={function}({p},{shape},{other})"));
                }
            }
        }
        formulas.push(format!("=NORM.S.INV({shape})"));
    }
    for some in formulas.chunks(200) {
        evaluate_in_time(some);
    }
}

#[test]
fn every_distribution_comes_to_an_end() {
    let xs = ["0", "1E-300", "0.5", "3", "1E6", "1E10", "1E17", "1.8E19", "1E300"];
    let shapes = ["1E-300", "0.1", "1", "1E6", "1E10", "1E17", "1.8E19", "1E300", "1.7E308"];
    let mut formulas = Vec::new();
    for x in xs {
        for shape in shapes {
            for function in ["T.DIST.RT", "T.DIST.2T", "CHISQ.DIST.RT"] {
                formulas.push(format!("={function}({x},{shape})"));
            }
            for kind in ["TRUE", "FALSE"] {
                for function in ["T.DIST", "CHISQ.DIST", "POISSON.DIST"] {
                    formulas.push(format!("={function}({x},{shape},{kind})"));
                }
                for other in shapes {
                    for function in ["GAMMA.DIST", "F.DIST", "WEIBULL.DIST"] {
                        formulas.push(format!("={function}({x},{shape},{other},{kind})"));
                    }
                    formulas.push(format!("=BETA.DIST(0.5,{shape},{other},{kind})"));
                    formulas.push(format!("=HYPGEOM.DIST({x},{shape},{other},1.8E19,{kind})"));
                }
                for p in ["1E-300", "0.3", "0.999999999999999"] {
                    for function in ["BINOM.DIST", "NEGBINOM.DIST"] {
                        formulas.push(format!("={function}({x},{shape},{p},{kind})"));
                    }
                }
            }
            formulas.push(format!("=BINOM.DIST.RANGE({shape},0.3,{x},{shape})"));
        }
    }
    let cumulative = |formula: &str| !formula.ends_with("FALSE)");
    for some in formulas.chunks(200) {
        for (formula, value) in some.iter().zip(evaluate_in_time(some)) {
            if let CellValue::Number(value) = value {
                assert!(value >= 0.0, "{formula} gives {value:e}");
                assert!(!cumulative(formula) || value <= 1.0, "{formula} gives {value:e}");
            }
        }
    }
}
