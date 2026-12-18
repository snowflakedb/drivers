use std::path::Path;

use prost::Message;
use snafu::{Whatever, prelude::*};

use crate::generator::{GeneratedFile, GenerationResult};
use crate::protobuf::{FileDescriptorSet, MethodDescriptorProto};

pub(super) fn to_rust_message_name(package: &String, name: &str) -> String {
    let segments = name.split('.').collect::<Vec<&str>>();

    if segments.len() == 2 {
        return segments[1].to_string();
    }

    if segments[1] == package {
        return segments[2..].join("::");
    }

    segments[1..].join("::")
}

pub(super) fn camel_to_snake_case(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }

    let mut result = String::with_capacity(s.len() + s.len() / 2);
    let mut chars = s.chars().peekable();

    while let Some(current_char) = chars.next() {
        // Add the current character in lowercase
        result.extend(current_char.to_lowercase());

        // Peek at the next character to decide if an underscore is needed
        if let Some(&next_char) = chars.peek() {
            // Add an underscore if transitioning from a non-uppercase
            // character to an uppercase one.
            if next_char.is_uppercase() && !current_char.is_uppercase() {
                result.push('_');
            }
        }
    }

    result
}

/// Convert snake_case string to PascalCase
/// e.g., "database_driver_v1" -> "DatabaseDriverV1"
pub(super) fn snake_to_pascal_case(name: &str) -> String {
    name.split('_')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => {
                    first.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase()
                }
            }
        })
        .collect()
}

pub(super) fn run_protoc(context: &crate::GeneratorContext) -> Result<FileDescriptorSet, Whatever> {
    let input_file = &context.proto_file;
    let output_dir = tempfile::tempdir().whatever_context("Failed to create temp directory")?;
    let input_filename = input_file
        .file_name()
        .with_whatever_context(|| "Failed to get input file name")?
        .to_str()
        .with_whatever_context(|| "Failed to get input file name")?;
    let output_path = output_dir
        .path()
        .join(format!("{}.compiled", input_filename));
    let proto_dir = input_file
        .parent()
        .with_whatever_context(|| "Failed to get proto file parent directory")?;
    let output = std::process::Command::new(&context.protoc_path)
        .arg(format!("--proto_path={}", proto_dir.display()))
        .arg(input_file.to_str().unwrap())
        .arg("-o")
        .arg(output_path.clone())
        .output()
        .whatever_context("Failed to run protoc")?;

    if !output.status.success() {
        snafu::whatever!("protoc failed: {}", String::from_utf8_lossy(&output.stderr));
    }

    let proto_bytes =
        std::fs::read(&output_path).whatever_context("Failed to read protoc output")?;

    let descriptor_set = FileDescriptorSet::decode(&*proto_bytes)
        .whatever_context("Failed to parse FileDescriptorSet")?;
    validate_method_options(&descriptor_set)?;

    Ok(descriptor_set)
}

pub(super) fn collect_generated_files(
    dir: &Path,
    extension: &str,
) -> Result<GenerationResult, Whatever> {
    let mut result = GenerationResult::new();
    for entry in walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let path = entry.path();
        if path.is_file() && path.extension().is_some_and(|ext| ext == extension) {
            let content = std::fs::read_to_string(path).whatever_context("Failed to read file")?;
            let relative_path = path
                .strip_prefix(dir)
                .whatever_context("Failed to strip prefix")?;
            result.add_file(relative_path.to_path_buf(), GeneratedFile::new(content));
        }
    }
    Ok(result)
}

pub(super) fn has_limited_cancellation(method: &MethodDescriptorProto) -> bool {
    method
        .options
        .as_ref()
        .and_then(|o| o.limited_cancellation)
        .unwrap_or(false)
}

fn validate_method_options(descriptor_set: &FileDescriptorSet) -> Result<(), Whatever> {
    for file in &descriptor_set.file {
        for service in &file.service {
            for method in &service.method {
                let async_first = method
                    .options
                    .as_ref()
                    .and_then(|o| o.async_first)
                    .unwrap_or(false);
                if has_limited_cancellation(method) && !async_first {
                    snafu::whatever!(
                        "{}.{} is marked `limited_cancellation` but not `async_first`",
                        service.name.as_deref().unwrap_or_default(),
                        method.name.as_deref().unwrap_or_default()
                    );
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protobuf::{FileDescriptorProto, MethodOptions, ServiceDescriptorProto};

    fn descriptor_set(options: MethodOptions) -> FileDescriptorSet {
        FileDescriptorSet {
            file: vec![FileDescriptorProto {
                service: vec![ServiceDescriptorProto {
                    name: Some("DatabaseDriver".to_string()),
                    method: vec![MethodDescriptorProto {
                        name: Some("ArrowStreamGetNextBatch".to_string()),
                        options: Some(options),
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            }],
        }
    }

    #[test]
    fn limited_cancellation_without_async_first_is_rejected() {
        let error = validate_method_options(&descriptor_set(MethodOptions {
            limited_cancellation: Some(true),
            ..Default::default()
        }))
        .unwrap_err();

        assert_eq!(
            error.to_string(),
            "DatabaseDriver.ArrowStreamGetNextBatch is marked `limited_cancellation` but not `async_first`"
        );
    }

    #[test]
    fn limited_cancellation_on_an_async_first_rpc_is_accepted() {
        validate_method_options(&descriptor_set(MethodOptions {
            async_first: Some(true),
            limited_cancellation: Some(true),
            ..Default::default()
        }))
        .unwrap();
    }

    #[test]
    fn an_explicitly_unlimited_rpc_without_async_first_is_accepted() {
        validate_method_options(&descriptor_set(MethodOptions {
            limited_cancellation: Some(false),
            ..Default::default()
        }))
        .unwrap();
    }
}
