#![allow(clippy::unwrap_used)]

use crate::cell::CellValue;
use crate::expressions::token::Error;
use crate::test::util::{assert_values_in_time, evaluate_in_time};

#[test]
fn factorials_and_combinations_are_right_for_large_numbers() {
    assert_values_in_time(&[
        ("=FACT(170)", 7.257415615307999e306),
        ("=FACTDOUBLE(300)", 8.154414069380594e307),
        ("=COMBIN(1E15,2)", 4.999999999999995e29),
        ("=COMBIN(1E15,1E15-3)", 1.6666666666666617e44),
        ("=COMBIN(2000,1990)", 2.7589878594600562e26),
        ("=COMBIN(1029,514)", 1.429820686498904e308),
        ("=COMBIN(1030,1028)", 529935.0),
        ("=COMBIN(1E300,1E300)", 1.0),
        ("=COMBINA(1,1E300)", 1.0),
        ("=COMBINA(2,1E15)", 1e15 + 1.0),
        ("=COMBINA(3,1E9)", 5.000000015e17),
        ("=COMBINA(5,2000)", 670005837501.0),
        ("=COMBINA(1E15,2)", 5.000000000000005e29),
        ("=PERMUT(170,170)", 7.257415615307999e306),
        ("=PERMUT(1E15,3)", 9.99999999999997e44),
        ("=PERMUT(1E300,0)", 1.0),
        ("=PERMUT(1E300,1)", 1e300),
        ("=PERMUTATIONA(1E300,1)", 1e300),
        ("=MULTINOMIAL(1E300)", 1.0),
        ("=MULTINOMIAL(1E15,1)", 1e15 + 1.0),
        ("=MULTINOMIAL(2,1E10)", 5.0000000015e19),
        ("=MULTINOMIAL(10,10,10)", 5550996791340.0),
    ]);
}

#[test]
fn bessel_functions_of_a_large_order() {
    assert_values_in_time(&[
        ("=BESSELJ(1,1E15)", 0.0),
        ("=BESSELJ(1E8,1.1E8)", 0.0),
        ("=BESSELJ(1E-10,13)", 1.9603324996120134e-144),
        ("=BESSELI(10,2E9)", 0.0),
        ("=BESSELI(-1000,2E9)", 0.0),
        ("=BESSELK(800,1000)", 2.1873066580240859e-103),
        ("=BESSELK(1000,1200)", 3.8848631089238795e-151),
        ("=BESSELK(1000,2000)", 1.726566212716972e281),
        // As before there was a limit
        ("=BESSELJ(1E10,1E7)", -7.246248016092656e-6),
        ("=BESSELY(1E10,1E7)", -3.3397453132013418e-6),
        ("=BESSELJ(2.5,5)", 0.01950162513450322),
        ("=BESSELK(700,1000)", 6.515619793605414e-31),
    ]);
}

#[test]
fn numbers_that_are_too_large_come_to_an_end() {
    let formulas = [
        "=FACT(171)",
        "=FACT(1E300)",
        "=FACTDOUBLE(301)",
        "=FACTDOUBLE(1E15)",
        "=COMBIN(1E15,5E14)",
        "=COMBIN(1030,515)",
        "=COMBINA(1E15,5E14)",
        "=COMBINA(2000,1E300)",
        "=PERMUT(1E15,1E14)",
        "=PERMUT(1E300,1E300)",
        "=PERMUTATIONA(1E300,1E300)",
        "=MULTINOMIAL(1E15,1E15)",
        "=MULTINOMIAL(1E300,1E300,1E300)",
        "=BESSELJ(2E9,2E9)",
        "=BESSELJ(1E10,1E9)",
        "=BESSELY(1,1E15)",
        "=BESSELY(1E15,1E15)",
        "=BESSELI(1E9,5E8)",
        "=BESSELK(1,1E15)",
        "=BESSELK(700,2E9)",
        "=BESSELK(1E9,2E9)",
    ]
    .map(String::from);
    for (formula, value) in formulas.iter().zip(evaluate_in_time(&formulas)) {
        assert_eq!(value, CellValue::String(Error::NUM.to_string()), "{formula}");
    }
}

#[test]
fn long_schedules_are_right() {
    assert_values_in_time(&[
        ("=CUMIPMT(1E-7,1000000000,1000,1,1000000000,0)", -99000.0),
        ("=CUMPRINC(1E-7,1000000000,1000,500000000,1000000000,1)", -999.99990000001),
        ("=CUMIPMT(1E-10,1000000000,1000,1,1000000,0)", -0.09995245680305843),
        ("=CUMIPMT(0.0001,1000000,1000,1,1000000,1)", -98990.00099990002),
        ("=CUMPRINC(0.0001,1000000,1000,1,1000000,1)", -1000.0),
        ("=CUMIPMT(0.001,300000,1000,1,200000,0)", -200000.0),
        ("=CUMPRINC(1E-13,1000000000000,1000,100000000000,200000000000,0)", -96.52072196790382),
        ("=VDB(10000,1,250000,0,250000,2,TRUE)", 8646.657994470968),
        ("=VDB(10000,1000,250000,0,150000,0.5,FALSE)", 5400.0),
        ("=VDB(100,200,250000,0,150000,2,FALSE)", -60.0),
        ("=VDB(10000,1,1E12,0,1E11,2,FALSE)", 1812.6924692218188),
        ("=VDB(10000,1,1E12,1E11,9E11,2,FALSE)", 7450.748675628707),
        ("=VDB(10000,3000,1E12,0,9E11,2,TRUE)", 7000.0),
        ("=VDB(10000,1,1E300,0,1E299)", 1812.6924692201814),
        ("=DB(10000,1,1E12,1E11)", 0.0),
        ("=DB(1,1E300,1E12,1E11)", 0.0),
        ("=AMORLINC(1E9,40000,40100,1,1E11,1E-12)", 0.001),
        ("=AMORLINC(1E9,40000,40100,3E8,699999,1E-6)", 1000.0),
        ("=AMORLINC(1E9,40000,40100,3E8,800000,1E-6)", 0.0),
        ("=AMORDEGRC(1E15,40000,40100,1,1E11,1E-12)", 1947.0),
        ("=AMORDEGRC(1E12,40000,40100,1,999997,1E-6)", 205214.0),
        ("=AMORDEGRC(1E12,40000,40100,1,999999,1E-6)", 41042650942.0),
        ("=AMORDEGRC(1E12,40000,40100,5E11,3E5,1E-6)", 0.0),
    ]);
}

#[test]
fn fixed_and_dollar_with_many_digits() {
    let zeros = "0".repeat(126);
    let cases = [
        ("=FIXED(0.5,20)", "0.50000000000000000000"),
        ("=FIXED(-0.05,21)", "-0.050000000000000000000"),
        ("=FIXED(1E20)", "100,000,000,000,000,000,000.00"),
        ("=FIXED(1E20,-2,TRUE)", "100000000000000000000"),
        ("=DOLLAR(-1.5E20,0)", "($150,000,000,000,000,000,000)"),
        ("=FIXED(1.5,127)", &format!("1.5{zeros}")),
        ("=FIXED(1.5,-1E15)", "0"),
        // What Excel does
        ("=FIXED(1.5,128)", "#VALUE!"),
        ("=FIXED(1,70000)", "#VALUE!"),
        ("=DOLLAR(1,1E15)", "#VALUE!"),
    ];
    let formulas = cases.map(|(formula, _)| formula.to_string());
    for ((formula, text), value) in cases.iter().zip(evaluate_in_time(&formulas)) {
        assert_eq!(value, CellValue::String(text.to_string()), "{formula}");
    }
}

#[test]
fn arguments_that_were_a_panic() {
    let cases = [
        ("=XNPV(0.1,1)", "#ERROR!"),
        ("=BASE(0,3,1E15)", "#NUM!"),
        ("=BASE(5,2,256)", "#NUM!"),
        ("=BASE(5,2,8)", "00000101"),
        ("=CHOOSECOLS({1,2,3},-1E300)", "#VALUE!"),
        ("=CHOOSEROWS({1;2;3},-1E300)", "#VALUE!"),
        ("=TEXT(LAMBDA(x,x),\"0\")", "#VALUE!"),
    ];
    let formulas = cases.map(|(formula, _)| formula.to_string());
    for ((formula, text), value) in cases.iter().zip(evaluate_in_time(&formulas)) {
        assert_eq!(value, CellValue::String(text.to_string()), "{formula}");
    }
}
