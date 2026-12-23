#[path = "support/date_cases.rs"]
mod date_cases;

use sf_output_format::datetime::DateTimeFormat;

#[test]
fn every_shared_date_case_renders_its_expected_text() {
    let mismatches: Vec<String> = date_cases::date_cases()
        .iter()
        .filter_map(|case| {
            let actual = DateTimeFormat::compile(&case.format).format(&case.value());
            (actual != case.expected).then(|| {
                format!(
                    "{:?} on {}: expected {:?}, got {actual:?}",
                    case.format, case.date, case.expected
                )
            })
        })
        .collect();

    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
