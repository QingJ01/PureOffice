use chrono::Datelike;
use chrono::Duration;
use chrono::NaiveDate;
use chrono::Weekday;

use crate::constants::MAXIMUM_DATE_SERIAL_NUMBER;

pub const DATE_OUT_OF_RANGE_MESSAGE: &str = "Out of range parameters for date";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExcelDate {
    serial: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExcelDateParts {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl ExcelDate {
    pub fn from_serial(serial: i64) -> Result<Self, String> {
        if !(0..=MAXIMUM_DATE_SERIAL_NUMBER as i64).contains(&serial) {
            return Err(format!("Excel date serial {serial} is out of range"));
        }
        Ok(Self { serial })
    }

    pub fn serial(self) -> i64 {
        self.serial
    }

    #[allow(clippy::expect_used)]
    pub fn parts(self) -> ExcelDateParts {
        match self.serial {
            0 => ExcelDateParts { year: 1900, month: 1, day: 0 },
            60 => ExcelDateParts { year: 1900, month: 2, day: 29 },
            1..=59 => {
                let base = NaiveDate::from_ymd_opt(1900, 1, 1).expect("valid Excel epoch");
                let date = base + Duration::days(self.serial - 1);
                ExcelDateParts { year: date.year(), month: date.month(), day: date.day() }
            }
            _ => {
                let base = NaiveDate::from_ymd_opt(1900, 1, 1).expect("valid Excel epoch");
                let date = base + Duration::days(self.serial - 2);
                ExcelDateParts { year: date.year(), month: date.month(), day: date.day() }
            }
        }
    }

    pub fn year(self) -> i32 {
        self.parts().year
    }

    pub fn month(self) -> u32 {
        self.parts().month
    }

    pub fn day(self) -> u32 {
        self.parts().day
    }

    pub fn weekday(self) -> Weekday {
        match ((self.serial - 1).rem_euclid(7) + 1) as u32 {
            1 => Weekday::Sun,
            2 => Weekday::Mon,
            3 => Weekday::Tue,
            4 => Weekday::Wed,
            5 => Weekday::Thu,
            6 => Weekday::Fri,
            _ => Weekday::Sat,
        }
    }

    pub fn to_naive_date(self) -> Result<NaiveDate, String> {
        if self.serial == 0 || self.serial == 60 {
            return Err(format!("Excel date serial {} has no Gregorian date", self.serial));
        }
        let parts = self.parts();
        NaiveDate::from_ymd_opt(parts.year, parts.month, parts.day)
            .ok_or_else(|| format!("Excel date serial {} has no Gregorian date", self.serial))
    }

    pub fn add_months(self, months: i64) -> Result<Self, String> {
        let parts = self.parts();
        let month_index = (parts.year as i64 - 1900)
            .checked_mul(12)
            .and_then(|n| n.checked_add(parts.month as i64 - 1))
            .and_then(|n| n.checked_add(months))
            .ok_or_else(|| DATE_OUT_OF_RANGE_MESSAGE.to_string())?;
        let year = 1900i64 + month_index.div_euclid(12);
        let month = month_index.rem_euclid(12) + 1;
        if !(1900..=9999).contains(&year) {
            return Err(DATE_OUT_OF_RANGE_MESSAGE.to_string());
        }
        let day = parts.day.min(days_in_month(year as i32, month as u32)?);
        let serial = permissive_date_to_serial_number(day as i32, month as i32, year as i32)?;
        Self::from_serial(serial as i64)
    }

    pub fn end_of_month(self, months: i64) -> Result<Self, String> {
        let parts = self.parts();
        let month_index = (parts.year as i64 - 1900)
            .checked_mul(12)
            .and_then(|n| n.checked_add(parts.month as i64 - 1))
            .and_then(|n| n.checked_add(months))
            .ok_or_else(|| DATE_OUT_OF_RANGE_MESSAGE.to_string())?;
        let year = 1900i64 + month_index.div_euclid(12);
        let month = month_index.rem_euclid(12) + 1;
        if !(1900..=9999).contains(&year) {
            return Err(DATE_OUT_OF_RANGE_MESSAGE.to_string());
        }
        let day = days_in_month(year as i32, month as u32)?;
        let serial = date_to_serial_number(day, month as u32, year as i32)?;
        Self::from_serial(serial as i64)
    }
}

fn days_in_month(year: i32, month: u32) -> Result<u32, String> {
    match month {
        2 if year == 1900 => Ok(29),
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => Ok(29),
        2 => Ok(28),
        4 | 6 | 9 | 11 => Ok(30),
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Ok(31),
        _ => Err(DATE_OUT_OF_RANGE_MESSAGE.to_string()),
    }
}

#[allow(clippy::expect_used)]
pub fn from_excel_date(days: i64) -> Result<NaiveDate, String> {
    ExcelDate::from_serial(days)?.to_naive_date()
}

#[allow(clippy::expect_used)]
pub fn date_to_serial_number(day: u32, month: u32, year: i32) -> Result<i32, String> {
    if year == 1900 && month == 2 && day == 29 {
        return Ok(60);
    }
    if !(1900..=9999).contains(&year) {
        return Err(DATE_OUT_OF_RANGE_MESSAGE.to_string());
    }
    let date = NaiveDate::from_ymd_opt(year, month, day)
        .ok_or_else(|| DATE_OUT_OF_RANGE_MESSAGE.to_string())?;
    let epoch = NaiveDate::from_ymd_opt(1900, 1, 1).expect("valid Excel epoch");
    let mut serial = (date - epoch).num_days() + 1;
    if date >= NaiveDate::from_ymd_opt(1900, 3, 1).expect("valid Excel leap boundary") {
        serial += 1;
    }
    if !(1..=MAXIMUM_DATE_SERIAL_NUMBER as i64).contains(&serial) {
        return Err(DATE_OUT_OF_RANGE_MESSAGE.to_string());
    }
    Ok(serial as i32)
}

pub fn permissive_date_to_serial_number(day: i32, month: i32, year: i32) -> Result<i32, String> {
    if !(1900..=9999).contains(&year) {
        return Err(DATE_OUT_OF_RANGE_MESSAGE.to_string());
    }
    let month_index = (year as i64 - 1900)
        .checked_mul(12)
        .and_then(|n| n.checked_add(month as i64 - 1))
        .ok_or_else(|| DATE_OUT_OF_RANGE_MESSAGE.to_string())?;
    let normalized_year = 1900i64 + month_index.div_euclid(12);
    let normalized_month = month_index.rem_euclid(12) + 1;
    if !(1900..=9999).contains(&normalized_year) {
        return Err(DATE_OUT_OF_RANGE_MESSAGE.to_string());
    }
    let month_start = date_to_serial_number(1, normalized_month as u32, normalized_year as i32)?;
    let serial = (month_start as i64)
        .checked_add(day as i64 - 1)
        .ok_or_else(|| DATE_OUT_OF_RANGE_MESSAGE.to_string())?;
    if !(0..=MAXIMUM_DATE_SERIAL_NUMBER as i64).contains(&serial) {
        return Err(DATE_OUT_OF_RANGE_MESSAGE.to_string());
    }
    Ok(serial as i32)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    #![allow(clippy::expect_used)]

    use super::*;

    #[test]
    fn excel_serial_boundaries_have_explicit_components_and_weekdays() {
        let cases = [
            (0, 1900, 1, 0),
            (1, 1900, 1, 1),
            (31, 1900, 1, 31),
            (32, 1900, 2, 1),
            (59, 1900, 2, 28),
            (60, 1900, 2, 29),
            (61, 1900, 3, 1),
            (1462, 1904, 1, 1),
            (43890, 2020, 2, 29),
            (MAXIMUM_DATE_SERIAL_NUMBER as i64, 9999, 12, 31),
        ];
        for (serial, year, month, day) in cases {
            let date = ExcelDate::from_serial(serial).unwrap();
            let parts = date.parts();
            assert_eq!((parts.year, parts.month, parts.day), (year, month, day));
        }
        assert_eq!(ExcelDate::from_serial(1).unwrap().weekday(), Weekday::Sun);
        assert_eq!(ExcelDate::from_serial(60).unwrap().weekday(), Weekday::Wed);
        assert_eq!(ExcelDate::from_serial(61).unwrap().weekday(), Weekday::Thu);
        assert!(ExcelDate::from_serial(-1).is_err());
        assert!(ExcelDate::from_serial(MAXIMUM_DATE_SERIAL_NUMBER as i64 + 1).is_err());
    }

    #[test]
    fn naive_date_adapter_rejects_virtual_serials_and_maps_real_dates() {
        assert_eq!(from_excel_date(1), Ok(NaiveDate::from_ymd_opt(1900, 1, 1).unwrap()));
        assert_eq!(from_excel_date(59), Ok(NaiveDate::from_ymd_opt(1900, 2, 28).unwrap()));
        assert_eq!(from_excel_date(61), Ok(NaiveDate::from_ymd_opt(1900, 3, 1).unwrap()));
        assert!(from_excel_date(0).is_err());
        assert!(from_excel_date(60).is_err());
    }

    #[test]
    fn forward_and_permissive_dates_follow_excel_serials() {
        assert_eq!(date_to_serial_number(1, 1, 1900), Ok(1));
        assert_eq!(date_to_serial_number(28, 2, 1900), Ok(59));
        assert_eq!(date_to_serial_number(29, 2, 1900), Ok(60));
        assert_eq!(date_to_serial_number(1, 3, 1900), Ok(61));
        assert_eq!(date_to_serial_number(1, 1, 1904), Ok(1462));
        assert_eq!(date_to_serial_number(29, 2, 2020), Ok(43890));
        assert_eq!(date_to_serial_number(31, 12, 9999), Ok(MAXIMUM_DATE_SERIAL_NUMBER));
        assert!(date_to_serial_number(0, 1, 1900).is_err());
        assert_eq!(permissive_date_to_serial_number(0, 1, 1900), Ok(0));
        assert_eq!(permissive_date_to_serial_number(0, 3, 1900), Ok(60));
        assert_eq!(permissive_date_to_serial_number(60, 1, 1900), Ok(60));
        assert_eq!(permissive_date_to_serial_number(32, 1, 1900), Ok(32));
        assert_eq!(permissive_date_to_serial_number(42, 42, 2002), date_to_serial_number(12, 7, 2005));
        assert_eq!(permissive_date_to_serial_number(1, 42, 2002), date_to_serial_number(1, 6, 2005));
        assert_eq!(permissive_date_to_serial_number(1, 15, 2000), date_to_serial_number(1, 3, 2001));
        assert_eq!(permissive_date_to_serial_number(1, 49, 2000), date_to_serial_number(1, 1, 2004));
        assert_eq!(permissive_date_to_serial_number(31, 49, 2000), date_to_serial_number(31, 1, 2004));
        assert_eq!(permissive_date_to_serial_number(256, 49, 2000), date_to_serial_number(12, 9, 2004));
        assert_eq!(permissive_date_to_serial_number(256, 1, 2004), date_to_serial_number(12, 9, 2004));
        assert_eq!(permissive_date_to_serial_number(31, 12, 9999), Ok(MAXIMUM_DATE_SERIAL_NUMBER));
        assert!(permissive_date_to_serial_number(31, 12, 1899).is_err());
    }

    #[test]
    fn date_normalization_is_bounded_for_extreme_inputs() {
        assert!(permissive_date_to_serial_number(1, 1, 10000).is_err());
        assert!(permissive_date_to_serial_number(1, 13, 9999).is_err());
        assert!(permissive_date_to_serial_number(-1, 1, 1900).is_err());
        assert!(permissive_date_to_serial_number(i32::MIN, 1, 1900).is_err());
        assert!(permissive_date_to_serial_number(1, i32::MIN, 1900).is_err());
        assert!(permissive_date_to_serial_number(i32::MAX, i32::MAX, 1900).is_err());
    }

    #[test]
    fn month_shifts_use_excel_calendar_and_boundaries() {
        let fake = ExcelDate::from_serial(60).unwrap();
        assert_eq!(fake.add_months(1).unwrap().serial(), 89);
        assert_eq!(fake.end_of_month(0).unwrap().serial(), 60);
        assert_eq!(ExcelDate::from_serial(61).unwrap().add_months(-1).unwrap().serial(), 32);
        assert!(ExcelDate::from_serial(1).unwrap().add_months(-1).is_err());
        assert!(ExcelDate::from_serial(MAXIMUM_DATE_SERIAL_NUMBER as i64).unwrap().add_months(1).is_err());
    }
}
