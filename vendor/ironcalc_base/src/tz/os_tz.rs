use crate::formatter::dates::date_to_serial_number;

#[derive(Clone)]
pub(crate) struct Tz(chrono_tz::Tz);

impl Tz {
    pub(crate) fn parse(s: &str) -> Result<Tz, String> {
        s.parse::<chrono_tz::Tz>()
            .map(Tz)
            .map_err(|_| format!("Invalid timezone: {s}"))
    }
}

pub fn get_all_timezone_names() -> Vec<String> {
    chrono_tz::TZ_VARIANTS
        .iter()
        .map(|t| t.name().to_string())
        .collect()
}

pub(crate) fn excel_serial_for_now(tz: &Tz) -> Option<f64> {
    use chrono::{DateTime, Datelike, Timelike};
    let seconds = crate::model::get_milliseconds_since_epoch() / 1000;
    DateTime::from_timestamp(seconds, 0).and_then(|dt| {
        let local = dt.with_timezone(&tz.0);
        let days = date_to_serial_number(local.day(), local.month(), local.year()).ok()?;
        let fraction = local.num_seconds_from_midnight() as f64 / (60.0 * 60.0 * 24.0);
        Some(days as f64 + fraction)
    })
}
