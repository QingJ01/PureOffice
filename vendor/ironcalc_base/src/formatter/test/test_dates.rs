#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]

use crate::{
    formatter::format::{format_number, parse_date},
    locale::{get_locale, Locale},
};

fn get_default_locale() -> &'static Locale {
    get_locale("de").unwrap()
}

#[test]
fn simple_test() {
    let locale = get_default_locale();
    let b = format_number(46015.0, "m.d.yy", locale);
    assert_eq!(b.text, "12.24.25");
}

#[test]
fn excel_1900_dates_format_and_parse_without_fabricated_gregorian_dates() {
    let locale = get_default_locale();
    assert_eq!(format_number(0.0, "yyyy-mm-dd", locale).text, "1900-01-00");
    assert_eq!(format_number(1.0, "yyyy-mm-dd", locale).text, "1900-01-01");
    assert_eq!(format_number(60.0, "yyyy-mm-dd", locale).text, "1900-02-29");
    assert_eq!(format_number(60.5, "yyyy-mm-dd h:mm", locale).text, "1900-02-29 12:00");
    assert_eq!(format_number(2_958_465.0, "yyyy-mm-dd", locale).text, "9999-12-31");
    assert_eq!(format_number(0.5, "h:mm", locale).text, "12:00");
    assert!(format_number(-0.5, "yyyy-mm-dd", locale).error.is_some());

    assert_eq!(parse_date("1900-01-01", locale).unwrap().0, 1);
    assert_eq!(parse_date("1900-02-29", locale).unwrap().0, 60);
    assert!(parse_date("1900-01-00", locale).is_err());
}
