//! Stage-file listing for XP-mode PUT/GET, ported from python connector 3.x XP
//! code.
//!
//! `ls` reports names in its own form: lower-cased identifiers without the
//! user's database/schema qualifiers, or the external URL for an external
//! stage. GET and the `OVERWRITE=FALSE` check need the stage path the user
//! wrote, so each name is mapped back onto the stage name from the statement.
//!
//! Every function here takes a normalized stage location: unquoted, and
//! starting with `@` or `snow://`.

use std::sync::LazyLock;

use regex::Regex;

use crate::xp_backend::BackendError;

pub(crate) const NESTED_STAGE_PREFIX: &str = "snow://";

const IDENTIFIER: &str = r#"(?:[a-zA-Z_][\w$]*|"(?:[^"]|"")+")"#;

static STAGE_NAME: LazyLock<Regex> = LazyLock::new(|| compiled(&format!("%?{IDENTIFIER}")));

static NESTED_STAGE: LazyLock<Regex> = LazyLock::new(|| {
    compiled(&format!(
        r"^snow://{IDENTIFIER}/{IDENTIFIER}?\.?{IDENTIFIER}?\.?{IDENTIFIER}"
    ))
});

static QUALIFIED_IDENTIFIER: LazyLock<Regex> = LazyLock::new(|| {
    compiled(&format!(
        r"^(?:{IDENTIFIER}(?:\.{IDENTIFIER}){{0,2}}|{IDENTIFIER}\.\.{IDENTIFIER})$"
    ))
});

fn compiled(pattern: &str) -> Regex {
    Regex::new(pattern).expect("the stage name patterns are constant and valid")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StageType {
    Internal,
    Table,
    Nested,
}

fn is_double_quoted(name: &str) -> bool {
    name.len() >= 2 && name.starts_with('"') && name.ends_with('"')
}

/// The stage path as an `ls` operand: single-quoted, with `\` and `'` escaped.
pub(crate) fn normalize_stage_path(path: &str) -> String {
    format!("'{}'", path.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// Length in characters of the stage-name prefix of `stage_location`, and the
/// stage's type.
pub(crate) fn stage_name_length_and_type(
    stage_location: &str,
) -> Result<(usize, StageType), BackendError> {
    if stage_location.starts_with(NESTED_STAGE_PREFIX) {
        let nested = NESTED_STAGE.find(stage_location).ok_or_else(|| {
            BackendError::invalid_argument(format!(
                "Invalid nested stage notation stage_location={stage_location}"
            ))
        })?;
        return Ok((
            stage_location[..nested.end()].chars().count(),
            StageType::Nested,
        ));
    }

    if stage_location.starts_with("@~") {
        return Ok((2, StageType::Internal));
    }

    let mut quoted = false;
    let mut full_stage_name = stage_location;
    for (index, c) in stage_location.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '/' if !quoted => {
                full_stage_name = &stage_location[..index];
                break;
            }
            _ => {}
        }
    }

    let stage_name = STAGE_NAME
        .find_iter(full_stage_name)
        .last()
        .ok_or_else(|| BackendError::invalid_argument(format!("Invalid stage {stage_location}")))?;
    let stage_type = if stage_name.as_str().starts_with('%') {
        StageType::Table
    } else {
        StageType::Internal
    };
    Ok((full_stage_name.chars().count(), stage_type))
}

/// The name `desc stage` takes for `stage_name` (the stage-name prefix of a
/// location), or `None` when the stage has no URL to describe or the name is
/// not a qualified identifier.
pub(crate) fn describable_stage_name(stage_name: &str, stage_type: StageType) -> Option<&str> {
    if stage_type != StageType::Internal || stage_name == "@~" {
        return None;
    }
    stage_name
        .strip_prefix('@')
        .filter(|name| QUALIFIED_IDENTIFIER.is_match(name))
}

/// Length of the unqualified stage identifier in `qualified_stage_name` (the
/// part after the last unquoted '.'), counting a `""` pair as one character and
/// not counting enclosing double quotes.
pub(crate) fn stage_identifier_length(qualified_stage_name: &str) -> usize {
    let chars: Vec<char> = qualified_stage_name.chars().collect();
    let mut quoted = false;
    let mut start = 0;
    for index in (0..chars.len()).rev() {
        match chars[index] {
            '"' => quoted = !quoted,
            '.' if !quoted => {
                start = index + 1;
                break;
            }
            _ => {}
        }
    }
    let name: String = chars[start..].iter().collect();
    identifier_length(&name)
}

fn identifier_length(stage_name: &str) -> usize {
    let inner = if is_double_quoted(stage_name) {
        &stage_name[1..stage_name.len() - 1]
    } else {
        stage_name
    };
    inner.chars().count() - inner.matches("\"\"").count()
}

/// Maps one `ls` name back onto the stage name the user wrote.
pub(crate) fn original_file_name(
    ls_file_name: &str,
    stage_name: &str,
    stage_identifier_length: usize,
    stage_type: StageType,
    stage_url: Option<&str>,
) -> Result<String, BackendError> {
    if matches!(stage_type, StageType::Table | StageType::Nested) {
        return Ok(format!("{stage_name}/{ls_file_name}"));
    }

    if let Some(url) = stage_url.filter(|url| !url.is_empty()) {
        let relative = strip_prefix_ignore_ascii_case(ls_file_name, url).ok_or_else(|| {
            BackendError::protocol(format!(
                "ls reported {ls_file_name}, which is not under the stage URL {url}"
            ))
        })?;
        return Ok(format!("{stage_name}/{}", relative.trim_start_matches('/')));
    }

    // `ls @~` reports names with or without the `~/` prefix.
    if stage_name == "@~" {
        return Ok(match ls_file_name.strip_prefix("~/") {
            Some(_) => format!("@{ls_file_name}"),
            None => format!("@~/{ls_file_name}"),
        });
    }

    let relative: String = ls_file_name.chars().skip(stage_identifier_length).collect();
    Ok(format!("{stage_name}{relative}"))
}

fn strip_prefix_ignore_ascii_case<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &value[prefix.len()..])
}

/// The external URL of a stage from its `desc stage` rows, or `None` for an
/// internal stage. Columns are (parent_property, property, property_type,
/// property_value, property_default).
pub(crate) fn url_from_describe_rows(rows: &[Vec<(String, String)>]) -> Option<String> {
    let column = |row: &[(String, String)], name: &str| {
        row.iter()
            .find(|(column, _)| column.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
    };
    for row in rows {
        if column(row, "property").as_deref() != Some("URL") {
            continue;
        }
        let value = column(row, "property_value").unwrap_or_default();
        if Some(&value) == column(row, "property_default").as_ref() {
            continue;
        }
        // e.g. '["s3://bucket/dir/"]'; a stage has at most one URL.
        let urls: Vec<String> = serde_json::from_str(&value).ok()?;
        return match urls.as_slice() {
            [url] => Some(url.clone()),
            _ => None,
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_and_escapes_the_ls_operand() {
        assert_eq!(normalize_stage_path("@foo/bar"), "'@foo/bar'");
        assert_eq!(normalize_stage_path("@fo'o"), r"'@fo\'o'");
        assert_eq!(normalize_stage_path(r"@a\"), r"'@a\\'");
        assert_eq!(normalize_stage_path(r"@a\' x"), r"'@a\\\' x'");
    }

    #[test]
    fn finds_the_stage_name_and_type() {
        let err = stage_name_length_and_type("snow://abc+-+").expect_err("invalid nested stage");
        assert_eq!(
            err.message,
            "Invalid nested stage notation stage_location=snow://abc+-+"
        );

        let nested = "snow://foo/bar.abc.xyz";
        assert_eq!(
            stage_name_length_and_type(&format!("{nested}/a.txt")).unwrap(),
            (nested.len(), StageType::Nested)
        );

        assert_eq!(
            stage_name_length_and_type("@~/a.txt").unwrap(),
            (2, StageType::Internal)
        );

        let stage = "@db_x.schm_a.stage_alpha";
        assert_eq!(
            stage_name_length_and_type(&format!("{stage}/dir_x/test.txt")).unwrap(),
            (stage.len(), StageType::Internal)
        );
        assert_eq!(
            stage_name_length_and_type(stage).unwrap(),
            (stage.len(), StageType::Internal)
        );

        let table = "@db_x.schm_a.%stage_alpha";
        assert_eq!(
            stage_name_length_and_type(&format!("{table}/dir_x/test.txt")).unwrap(),
            (table.len(), StageType::Table)
        );

        let quoted = r#"@"my/stage""x""#;
        assert_eq!(
            stage_name_length_and_type(&format!("{quoted}/a.txt")).unwrap(),
            (quoted.chars().count(), StageType::Internal)
        );

        let unicode = "@db.sch.étape";
        assert_eq!(
            stage_name_length_and_type(&format!("{unicode}/a.txt")).unwrap(),
            (unicode.chars().count(), StageType::Internal)
        );

        let err =
            stage_name_length_and_type("@123.456.890/dir_x/test.txt").expect_err("no identifier");
        assert_eq!(err.message, "Invalid stage @123.456.890/dir_x/test.txt");
    }

    #[test]
    fn describes_only_named_stages_spelled_as_identifiers() {
        for (stage_name, described) in [
            ("@st", Some("st")),
            ("@db.sch.MyStage", Some("db.sch.MyStage")),
            ("@db..st", Some("db..st")),
            (
                r#"@db.sch."my ""odd"" stage""#,
                Some(r#"db.sch."my ""odd"" stage""#),
            ),
            ("@~", None),
            ("@st; drop table t", None),
            ("@st x", None),
            ("@a.b.c.d", None),
            ("@", None),
        ] {
            assert_eq!(
                describable_stage_name(stage_name, StageType::Internal),
                described,
                "{stage_name}"
            );
        }
        assert_eq!(describable_stage_name("@%t", StageType::Table), None);
        assert_eq!(
            describable_stage_name("snow://a/b", StageType::Nested),
            None
        );
    }

    #[test]
    fn measures_the_unqualified_identifier() {
        assert_eq!(stage_identifier_length("db_x.schm_a.foo"), 3);
        assert_eq!(stage_identifier_length("foo"), 3);
        assert_eq!(stage_identifier_length(r#""foo""#), 3);
        assert_eq!(stage_identifier_length(r#"fo""o"#), 4);
        assert_eq!(stage_identifier_length(r#"db."a.b""#), 3);
        assert_eq!(stage_identifier_length(r#"""#), 1);
    }

    #[test]
    fn maps_ls_names_back_onto_the_stage_name() {
        assert_eq!(
            original_file_name(
                "dir/a.txt",
                "@%foo",
                123321,
                StageType::Table,
                Some("http://whatever/stage/url")
            )
            .unwrap(),
            "@%foo/dir/a.txt"
        );
        assert_eq!(
            original_file_name("dir/a.txt", "snow://a/b", 123321, StageType::Nested, None).unwrap(),
            "snow://a/b/dir/a.txt"
        );
        assert_eq!(
            original_file_name(
                "mystage/dir/a.csv",
                "@db.sch.MyStage",
                7,
                StageType::Internal,
                None
            )
            .unwrap(),
            "@db.sch.MyStage/dir/a.csv"
        );
    }

    #[test]
    fn maps_external_stage_names_relative_to_the_stage_url() {
        let mapped = |ls_name: &str, url: &str| {
            original_file_name(ls_name, "@ext", 3, StageType::Internal, Some(url))
        };
        assert_eq!(
            mapped("s3://bucket/dir/a.txt", "s3://bucket/dir/").unwrap(),
            "@ext/a.txt"
        );
        assert_eq!(
            mapped("s3://bucket/dir/sub/a.txt", "s3://bucket/dir").unwrap(),
            "@ext/sub/a.txt"
        );
        assert_eq!(
            mapped("S3://bucket/dir/a.txt", "s3://bucket/dir/").unwrap(),
            "@ext/a.txt"
        );
        let err = mapped("azure://acct/c/a.txt", "https://acct/c/")
            .expect_err("a name outside the URL must not map to a guessed path");
        assert_eq!(
            err.message,
            "ls reported azure://acct/c/a.txt, which is not under the stage URL https://acct/c/"
        );
    }

    #[test]
    fn normalizes_both_user_stage_ls_forms() {
        for ls_name in ["~/test_abc.txt", "test_abc.txt"] {
            assert_eq!(
                original_file_name(ls_name, "@~", 1, StageType::Internal, None).unwrap(),
                "@~/test_abc.txt"
            );
        }
    }

    fn row(values: &[(&str, &str)]) -> Vec<(String, String)> {
        values
            .iter()
            .map(|(column, value)| (column.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn reads_the_external_url_from_describe_rows() {
        let rows = vec![row(&[
            ("parent_property", "STAGE_LOCATION"),
            ("property", "URL"),
            ("property_value", r#"["s3://bucket/dir/"]"#),
            ("property_default", ""),
        ])];
        assert_eq!(
            url_from_describe_rows(&rows).as_deref(),
            Some("s3://bucket/dir/")
        );

        let internal = vec![row(&[
            ("property", "URL"),
            ("property_value", ""),
            ("property_default", ""),
        ])];
        assert_eq!(url_from_describe_rows(&internal), None);
    }
}
