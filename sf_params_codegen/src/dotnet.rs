//! Writes the dotnet wrapper's view of `PARAM_DEFS` as JSON. The output is
//! committed at `sf_params_spec/generated/dotnet.json` and compiled into the
//! dotnet driver by `dotnet/src/Snowflake.Data.Generators`. Regenerate it with
//! `cargo run -p sf_params_codegen --bin dotnet_param_defs_export > sf_params_spec/generated/dotnet.json`.

use std::collections::HashMap;
use std::fmt::Write as _;

use sf_params_spec::{AliasUnit, ParamDef, ValueType, Wrapper};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DotnetParam {
    pub canonical_name: String,
    pub dotnet_name: String,
    pub alternative_names: Vec<String>,
    pub value_type: ValueType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DotnetResolveError {
    AliasWithUnit {
        canonical_name: String,
        alias: String,
    },
    DuplicateName {
        name: String,
        first: String,
        second: String,
    },
}

impl std::fmt::Display for DotnetResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AliasWithUnit {
                canonical_name,
                alias,
            } => write!(
                f,
                "dotnet alias '{alias}' of '{canonical_name}' converts units; the dotnet wrapper forwards values under the canonical name, which skips the conversion"
            ),
            Self::DuplicateName {
                name,
                first,
                second,
            } => write!(
                f,
                "dotnet name '{name}' resolves to both '{first}' and '{second}'"
            ),
        }
    }
}

impl std::error::Error for DotnetResolveError {}

pub fn resolve(params: &[ParamDef]) -> Result<Vec<DotnetParam>, DotnetResolveError> {
    let mut resolved = Vec::new();
    let mut owner_by_name: HashMap<String, String> = HashMap::new();
    for param in params
        .iter()
        .filter(|p| p.is_visible_to(Wrapper::DotNet) && !p.ignored)
    {
        let dotnet_aliases: Vec<_> = param
            .aliases
            .iter()
            .filter(|a| a.wrapper.is_none() || a.wrapper == Some(Wrapper::DotNet))
            .collect();
        for alias in &dotnet_aliases {
            if alias.unit != AliasUnit::Native {
                return Err(DotnetResolveError::AliasWithUnit {
                    canonical_name: param.canonical_name.to_string(),
                    alias: alias.name.to_string(),
                });
            }
        }

        let dotnet_name = dotnet_aliases
            .iter()
            .find(|a| a.wrapper == Some(Wrapper::DotNet))
            .map_or(param.canonical_name.as_str(), |a| a.name)
            .to_ascii_uppercase();

        let mut alternative_names: Vec<String> = Vec::new();
        for name in std::iter::once(param.canonical_name.as_str())
            .chain(dotnet_aliases.iter().map(|a| a.name))
        {
            let is_new = !name.eq_ignore_ascii_case(&dotnet_name)
                && !alternative_names
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(name));
            if is_new {
                alternative_names.push(name.to_string());
            }
        }

        for name in std::iter::once(&dotnet_name).chain(alternative_names.iter()) {
            let key = name.to_ascii_lowercase();
            if let Some(first) = owner_by_name.insert(key, param.canonical_name.to_string()) {
                return Err(DotnetResolveError::DuplicateName {
                    name: name.clone(),
                    first,
                    second: param.canonical_name.to_string(),
                });
            }
        }

        resolved.push(DotnetParam {
            canonical_name: param.canonical_name.to_string(),
            dotnet_name,
            alternative_names,
            value_type: param.value_type,
        });
    }
    resolved.sort_by(|a, b| a.canonical_name.cmp(&b.canonical_name));
    Ok(resolved)
}

pub const GENERATED_MARKER: &str = "Auto-generated from PARAM_DEFS in sf_params_spec by the generate-dotnet-param-defs pre-commit hook (cargo run -p sf_params_codegen --bin dotnet_param_defs_export). DO NOT EDIT.";

pub fn generate(params: &[ParamDef]) -> Result<String, DotnetResolveError> {
    let resolved = resolve(params)?;
    let mut out = format!(
        "{{\n  \"comment\": {},\n  \"params\": [",
        json_string(GENERATED_MARKER)
    );
    for (i, param) in resolved.iter().enumerate() {
        let alternatives = param
            .alternative_names
            .iter()
            .map(|n| json_string(n))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(if i == 0 { "\n" } else { ",\n" });
        let _ = write!(
            out,
            "    {{\n      \"alternative_names\": [{alternatives}],\n      \"canonical_name\": {},\n      \"dotnet_name\": {},\n      \"value_type\": {}\n    }}",
            json_string(&param.canonical_name),
            json_string(&param.dotnet_name),
            json_string(value_type_name(param.value_type)),
        );
    }
    out.push_str(if resolved.is_empty() {
        "]\n}\n"
    } else {
        "\n  ]\n}\n"
    });
    Ok(out)
}

fn value_type_name(value_type: ValueType) -> &'static str {
    match value_type {
        ValueType::String => "string",
        ValueType::Int => "int",
        ValueType::Double => "double",
        ValueType::Bytes => "bytes",
        ValueType::Bool => "bool",
        ValueType::StringList => "string_list",
    }
}

fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use sf_params_spec::{Alias, ParamKey, ParamScope, VisibleTo, param_names};

    const fn param(canonical_name: ParamKey, aliases: &'static [Alias]) -> ParamDef {
        ParamDef::builder()
            .canonical_name(canonical_name)
            .aliases(aliases)
            .value_type(ValueType::String)
            .sensitive(false)
            .auth(false)
            .description("test")
            .scopes(&[ParamScope::Connection])
            .mutable_after_connect(false)
            .build()
    }

    fn names(resolved: &[DotnetParam]) -> Vec<&str> {
        resolved.iter().map(|p| p.canonical_name.as_str()).collect()
    }

    #[test]
    fn upper_cases_canonical_name_without_dotnet_alias() {
        let params = [param(param_names::SCHEMA, &[])];

        let resolved = resolve(&params).unwrap();

        assert_eq!(
            resolved,
            vec![DotnetParam {
                canonical_name: param_names::SCHEMA.into(),
                dotnet_name: "SCHEMA".to_string(),
                alternative_names: vec![],
                value_type: ValueType::String,
            }]
        );
    }

    #[test]
    fn uses_first_dotnet_alias_upper_cased_as_dotnet_name() {
        static ALIASES: [Alias; 3] = [
            Alias::scoped(Wrapper::Odbc, "SERVER"),
            Alias::scoped(Wrapper::DotNet, "workload_impersonation_path"),
            Alias::scoped(Wrapper::DotNet, "IMPERSONATION"),
        ];
        let params = [param(
            param_names::WORKLOAD_IDENTITY_IMPERSONATION_PATH,
            &ALIASES,
        )];

        let resolved = resolve(&params).unwrap();

        assert_eq!(resolved[0].dotnet_name, "WORKLOAD_IMPERSONATION_PATH");
        assert_eq!(
            resolved[0].alternative_names,
            vec!["workload_identity_impersonation_path", "IMPERSONATION"]
        );
    }

    #[test]
    fn skips_alternative_name_equal_to_dotnet_name_ignoring_case() {
        static ALIASES: [Alias; 1] = [Alias::scoped(Wrapper::DotNet, "PRIVATE_KEY_PWD")];
        let params = [param(ParamKey::new("private_key_pwd"), &ALIASES)];

        let resolved = resolve(&params).unwrap();

        assert_eq!(resolved[0].dotnet_name, "PRIVATE_KEY_PWD");
        assert!(resolved[0].alternative_names.is_empty());
    }

    #[test]
    fn leaves_out_params_hidden_from_dotnet_or_ignored() {
        let visible = param(ParamKey::new("visible"), &[]);
        let mut hidden = param(ParamKey::new("hidden"), &[]);
        hidden.visible_to = VisibleTo::AllExcept(&[Wrapper::DotNet]);
        let mut other_wrapper = param(ParamKey::new("other_wrapper"), &[]);
        other_wrapper.visible_to = VisibleTo::Only(&[Wrapper::Odbc]);
        let mut only_dotnet = param(ParamKey::new("only_dotnet"), &[]);
        only_dotnet.visible_to = VisibleTo::Only(&[Wrapper::DotNet]);
        let mut ignored = param(ParamKey::new("ignored"), &[]);
        ignored.ignored = true;
        let params = [visible, hidden, other_wrapper, only_dotnet, ignored];

        let resolved = resolve(&params).unwrap();

        assert_eq!(names(&resolved), vec!["only_dotnet", "visible"]);
    }

    #[test]
    fn ignores_alias_of_another_wrapper() {
        static ALIASES: [Alias; 1] = [Alias::scoped(Wrapper::NodeJs, "username")];
        let params = [param(param_names::USER, &ALIASES)];

        let resolved = resolve(&params).unwrap();

        assert_eq!(resolved[0].dotnet_name, "USER");
    }

    #[test]
    fn rejects_dotnet_alias_with_unit() {
        static ALIASES: [Alias; 1] = [Alias::scoped_millis(Wrapper::DotNet, "TIMEOUT_MS")];
        let params = [param(ParamKey::new("timeout"), &ALIASES)];

        let error = resolve(&params).unwrap_err();

        assert_eq!(
            error,
            DotnetResolveError::AliasWithUnit {
                canonical_name: "timeout".to_string(),
                alias: "TIMEOUT_MS".to_string(),
            }
        );
    }

    #[test]
    fn rejects_dotnet_name_shared_by_two_params() {
        static ALIASES: [Alias; 1] = [Alias::scoped(Wrapper::DotNet, "first")];
        let params = [
            param(ParamKey::new("first"), &[]),
            param(ParamKey::new("second"), &ALIASES),
        ];

        let error = resolve(&params).unwrap_err();

        assert_eq!(
            error,
            DotnetResolveError::DuplicateName {
                name: "FIRST".to_string(),
                first: "first".to_string(),
                second: "second".to_string(),
            }
        );
    }

    #[test]
    fn sorts_by_canonical_name() {
        let params = [
            param(ParamKey::new("b"), &[]),
            param(ParamKey::new("c"), &[]),
            param(ParamKey::new("a"), &[]),
        ];

        let resolved = resolve(&params).unwrap();

        assert_eq!(names(&resolved), vec!["a", "b", "c"]);
    }

    #[test]
    fn writes_json_of_resolved_params() {
        static ALIASES: [Alias; 1] = [Alias::scoped(Wrapper::DotNet, "DB")];
        let mut port = param(param_names::PORT, &[]);
        port.value_type = ValueType::Int;
        let params = [port, param(param_names::DATABASE, &ALIASES)];

        let json = generate(&params).unwrap();

        assert_eq!(
            json,
            format!(
                r#"{{
  "comment": "{GENERATED_MARKER}",
  "params": [
    {{
      "alternative_names": ["database"],
      "canonical_name": "database",
      "dotnet_name": "DB",
      "value_type": "string"
    }},
    {{
      "alternative_names": [],
      "canonical_name": "port",
      "dotnet_name": "PORT",
      "value_type": "int"
    }}
  ]
}}
"#
            )
        );
    }

    #[test]
    fn writes_empty_params_without_params() {
        assert_eq!(
            generate(&[]).unwrap(),
            format!("{{\n  \"comment\": \"{GENERATED_MARKER}\",\n  \"params\": []\n}}\n")
        );
    }

    #[test]
    fn escapes_json_string_specials() {
        assert_eq!(json_string("a\"b\\c\nd\u{1}"), r#""a\"b\\c\nd\u0001""#);
    }

    #[test]
    fn writes_registry_without_error() {
        let json = generate(sf_params_spec::registry().all_params()).unwrap();

        assert!(json.contains("\"dotnet_name\": \"DB\""));
    }
}
