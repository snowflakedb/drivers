//! The DATE cases in `tests/date_cases.json`. The .NET driver's `SnowflakeDateFormatTest` reads the same file.

use chrono::NaiveDate;
use serde::Deserialize;
use sf_output_format::datetime::{DateTimeValue, Zone};

#[derive(Deserialize)]
pub struct DateCase {
    pub format: String,
    pub date: String,
    pub expected: String,
}

impl DateCase {
    pub fn value(&self) -> DateTimeValue {
        DateTimeValue {
            local: NaiveDate::parse_from_str(&self.date, "%Y-%m-%d")
                .unwrap()
                .and_hms_opt(0, 0, 0)
                .unwrap(),
            offset_minutes: 0,
            scale: 0,
            zone: Zone::Named("GMT"),
        }
    }
}

pub fn date_cases() -> Vec<DateCase> {
    serde_json::from_str(include_str!("../date_cases.json")).unwrap()
}
