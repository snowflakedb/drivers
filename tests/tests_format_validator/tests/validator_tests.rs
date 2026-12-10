use anyhow::Result;
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

use tests_format_validator::GherkinValidator;

#[test]
fn should_pass_validation_when_all_steps_are_implemented() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create a complete feature file
    workspace.create_feature_file(
        "auth",
        "login",
        TestImplementations::create_complete_login_feature(),
    )?;

    // Create matching Rust test
    workspace.create_rust_test(
        "auth",
        "login",
        TestImplementations::create_complete_rust_login_test(),
    )?;

    // Create matching Java test
    workspace.create_java_test(
        "auth",
        "Login",
        TestImplementations::create_complete_jdbc_login_test(),
    )?;

    // Create matching C++ test
    workspace.create_cpp_test(
        "auth",
        "login",
        TestImplementations::create_complete_odbc_login_test(),
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(
        result.feature_file.file_stem().unwrap().to_str().unwrap(),
        "login"
    );
    assert_eq!(result.validations.len(), 3); // Rust, Jdbc, and Odbc

    // Both languages should pass
    for validation in &result.validations {
        assert!(
            validation.test_file_found,
            "Language {:?} should find test file",
            validation.language
        );
        assert!(
            validation.missing_steps.is_empty(),
            "Language {:?} should have no missing steps, but missing: {:?}",
            validation.language,
            validation.missing_steps
        );
        assert_eq!(validation.implemented_steps.len(), 4);
    }

    Ok(())
}

#[test]
fn should_report_missing_files_when_no_test_files_exist() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create feature file but no corresponding test files
    workspace.create_feature_file(
        "auth",
        "missing_file",
        TestImplementations::create_missing_file_feature(),
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(
        result.feature_file.file_stem().unwrap().to_str().unwrap(),
        "missing_file"
    );
    assert_eq!(result.validations.len(), 2); // Rust and Jdbc

    // Both languages should report missing files
    for validation in &result.validations {
        assert!(
            !validation.test_file_found,
            "Language {:?} should report missing test file",
            validation.language
        );
        assert!(validation.test_file_path.is_none());
        assert_eq!(validation.missing_steps.len(), 0); // No individual steps when file doesn't exist
        assert!(!validation.warnings.is_empty());
        assert!(validation.warnings[0].contains("No test file found"));
    }

    Ok(())
}

#[test]
fn should_report_missing_functions_when_method_names_dont_match_scenarios() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create feature file
    workspace.create_feature_file(
        "query",
        "missing_function",
        TestImplementations::create_missing_function_feature(),
    )?;

    // Create Rust test file but without the expected function name
    workspace.create_rust_test(
        "query",
        "missing_function",
        TestImplementations::create_rust_test_with_wrong_function_name(),
    )?;

    // Create Java test file but without the expected function name
    workspace.create_java_test(
        "query",
        "MissingFunction",
        TestImplementations::create_jdbc_test_with_wrong_function_name(),
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(
        result.feature_file.file_stem().unwrap().to_str().unwrap(),
        "missing_function"
    );

    // Both languages should find test files but report missing test methods
    for validation in &result.validations {
        assert!(
            validation.test_file_found,
            "Language {:?} should find test file",
            validation.language
        );
        assert!(validation.test_file_path.is_some());

        // Should have warnings about missing test methods
        assert!(!validation.warnings.is_empty());
        assert!(validation
            .warnings
            .iter()
            .any(|w| w.contains("No test method found for scenario")));
    }

    Ok(())
}

#[test]
fn should_report_missing_steps_when_some_gherkin_comments_are_missing() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create feature file
    workspace.create_feature_file(
        "auth",
        "missing_step",
        TestImplementations::create_missing_step_feature(),
    )?;

    // Create Rust test with missing steps
    workspace.create_rust_test(
        "auth",
        "missing_step",
        TestImplementations::create_rust_test_with_missing_step(),
    )?;

    // Create Java test with missing steps
    workspace.create_java_test(
        "auth",
        "MissingStep",
        TestImplementations::create_jdbc_test_with_missing_step(),
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(
        result.feature_file.file_stem().unwrap().to_str().unwrap(),
        "missing_step"
    );

    // Both languages should find test files and methods but report missing steps
    for validation in &result.validations {
        assert!(
            validation.test_file_found,
            "Language {:?} should find test file",
            validation.language
        );
        assert!(validation.test_file_path.is_some());

        // Should have exactly one missing step
        assert_eq!(
            validation.missing_steps.len(),
            1,
            "Language {:?} should have exactly 1 missing step, but has: {:?}",
            validation.language,
            validation.missing_steps
        );
        assert!(validation.missing_steps[0].contains("And user session should be created"));

        // Should have implemented steps (the other 3)
        assert_eq!(validation.implemented_steps.len(), 3);

        // Should have method-specific missing steps info
        assert_eq!(validation.missing_steps_by_method.len(), 1);
        let method_validation = &validation.missing_steps_by_method[0];
        assert_eq!(method_validation.missing_steps.len(), 1);
        assert!(method_validation.missing_steps[0].contains("And user session should be created"));
    }

    Ok(())
}

#[test]
fn should_handle_mixed_complete_and_incomplete_scenarios() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create a feature with multiple scenarios - some complete, some incomplete
    workspace.create_feature_file(
        "query",
        "mixed",
        TestImplementations::create_mixed_scenarios_feature(),
    )?;

    // Create Rust test with one complete, one incomplete scenario
    workspace.create_rust_test(
        "query",
        "mixed",
        TestImplementations::create_rust_mixed_scenarios_test(),
    )?;

    // Create Java test with similar pattern
    workspace.create_java_test(
        "query",
        "Mixed",
        TestImplementations::create_jdbc_mixed_scenarios_test(),
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(
        result.feature_file.file_stem().unwrap().to_str().unwrap(),
        "mixed"
    );

    for validation in &result.validations {
        assert!(validation.test_file_found);

        // Should have one missing step (from incomplete scenario)
        assert_eq!(validation.missing_steps.len(), 1);
        assert!(validation.missing_steps[0].contains("And orders should be sorted by date"));

        // Should have implemented steps from both scenarios
        // The feature has: Given, When, Then (3 steps) repeated in both scenarios
        // Plus one unique "And orders should be sorted by date" step
        // Total unique steps: 4, with 3 implemented = 3 implemented steps
        assert_eq!(validation.implemented_steps.len(), 3);

        // Should have method-specific info for the incomplete scenario
        assert_eq!(validation.missing_steps_by_method.len(), 1);
        let method_validation = &validation.missing_steps_by_method[0];
        assert_eq!(method_validation.scenario_name, "Incomplete scenario");
        assert_eq!(method_validation.missing_steps.len(), 1);
    }

    Ok(())
}

#[test]
fn should_detect_orphaned_test_files_and_methods() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create a feature file
    workspace.create_feature_file(
        "auth",
        "login",
        TestImplementations::create_complete_login_feature(),
    )?;

    // Create matching test with extra orphaned method
    workspace.create_rust_test(
        "auth",
        "login",
        TestImplementations::create_rust_test_with_orphaned_method(),
    )?;

    // Create a test file that doesn't match any feature — should be ignored (no definition required)
    workspace.create_rust_test(
        "query",
        "orphaned_file",
        TestImplementations::create_orphaned_rust_test(),
    )?;

    let validator = workspace.get_validator()?;
    let orphan_results = validator.find_orphaned_tests()?;

    assert_eq!(orphan_results.len(), 1); // Only Rust has orphaned tests
    let rust_orphans = &orphan_results[0];
    assert_eq!(
        rust_orphans.language,
        tests_format_validator::Language::Rust
    );

    // Only the login file with an orphaned method is reported;
    // orphaned_file has no shared definition so it is silently skipped.
    assert_eq!(rust_orphans.orphaned_files.len(), 1);

    let file_with_orphaned_methods = &rust_orphans.orphaned_files[0];
    assert_eq!(
        file_with_orphaned_methods
            .file_path
            .file_stem()
            .and_then(|s| s.to_str()),
        Some("login")
    );
    assert_eq!(file_with_orphaned_methods.orphaned_methods.len(), 1);
    assert_eq!(
        file_with_orphaned_methods.orphaned_methods[0],
        "orphaned_test_method"
    );

    Ok(())
}

#[test]
fn should_handle_nested_blocks_correctly() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create a feature file
    workspace.create_feature_file(
        "query",
        "nested_blocks",
        TestImplementations::create_nested_blocks_feature(),
    )?;

    // Create Java test with nested blocks
    workspace.create_java_test(
        "query",
        "NestedBlocks",
        TestImplementations::create_java_test_with_nested_blocks(),
    )?;

    // Create Rust test with nested blocks
    workspace.create_rust_test(
        "query",
        "nested_blocks",
        TestImplementations::create_rust_test_with_nested_blocks(),
    )?;

    // Create C++ test with nested blocks
    workspace.create_cpp_test(
        "query",
        "nested_blocks",
        TestImplementations::create_cpp_test_with_nested_blocks(),
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(
        result.feature_file.file_stem().unwrap().to_str().unwrap(),
        "nested_blocks"
    );

    // All languages should correctly identify steps within nested blocks
    for validation in &result.validations {
        assert!(
            validation.test_file_found,
            "Language {:?} should find test file",
            validation.language
        );
        assert!(
            validation.missing_steps.is_empty(),
            "Language {:?} should have no missing steps, but missing: {:?}",
            validation.language,
            validation.missing_steps
        );
        assert_eq!(
            validation.implemented_steps.len(),
            4,
            "Language {:?} should find all 4 steps",
            validation.language
        );
    }

    Ok(())
}

#[test]
fn should_ignore_braces_in_strings() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create a feature file
    workspace.create_feature_file(
        "query",
        "string_braces",
        TestImplementations::create_string_braces_feature(),
    )?;

    // Create Java test with braces in strings
    workspace.create_java_test(
        "query",
        "StringBraces",
        TestImplementations::create_java_test_with_string_braces(),
    )?;

    // Create Rust test with braces in strings
    workspace.create_rust_test(
        "query",
        "string_braces",
        TestImplementations::create_rust_test_with_string_braces(),
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let result = &results[0];

    // All languages should correctly identify steps despite braces in strings
    for validation in &result.validations {
        assert!(
            validation.test_file_found,
            "Language {:?} should find test file",
            validation.language
        );
        assert!(
            validation.missing_steps.is_empty(),
            "Language {:?} should have no missing steps, but missing: {:?}",
            validation.language,
            validation.missing_steps
        );
        assert_eq!(
            validation.implemented_steps.len(),
            3,
            "Language {:?} should find all 3 steps",
            validation.language
        );
    }

    Ok(())
}

// ===== Scenario Outline / Scenario Template Tests =====

#[test]
fn should_parse_scenario_outline_and_ignore_examples_table() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create a feature file with Scenario Outline and Examples table
    workspace.create_feature_file(
        "auth",
        "outline_test",
        r#"@core @odbc
Feature: Scenario Outline Test

  @core_e2e @odbc_e2e
  Scenario Outline: should retry logout on retryable <error_type> for each <strategy_type>
    Given Snowflake client is logged in
    And Error strategy is set to <strategy_type>
    When Server returns <error_type> error
    Then Logout is retried according to strategy

    Examples:
      | error_type | strategy_type |
      | 503        | BestEffort    |
      | 503        | Strict        |
      | 429        | BestEffort    |
"#,
    )?;

    // Create matching Rust test
    workspace.create_rust_test(
        "auth",
        "outline_test",
        r#"
#[test]
fn should_retry_logout_on_retryable_error_type_for_each_strategy_type() {
    // Given Snowflake client is logged in
    let client = setup();

    // And Error strategy is set to <strategy_type>
    // When Server returns <error_type> error
    // Then Logout is retried according to strategy
    assert!(true);
}
"#,
    )?;

    // Create matching C++ test
    workspace.create_cpp_test(
        "auth",
        "outline_test",
        r#"
#include <catch2/catch.hpp>

TEST_CASE("should retry logout on retryable error_type for each strategy_type") {
    // Given Snowflake client is logged in
    auto client = setup();

    // And Error strategy is set to <strategy_type>
    // When Server returns <error_type> error
    // Then Logout is retried according to strategy
    REQUIRE(true);
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(
        result.feature_file.file_stem().unwrap().to_str().unwrap(),
        "outline_test"
    );

    // Should have validations for both Rust and ODBC
    assert_eq!(result.validations.len(), 2, "Should validate Rust and ODBC");

    for validation in &result.validations {
        assert!(
            validation.test_file_found,
            "Language {:?} should find test file",
            validation.language
        );
        assert!(
            validation.missing_steps.is_empty(),
            "Language {:?} should have no missing steps, but missing: {:?}",
            validation.language,
            validation.missing_steps
        );
        // Should find 4 steps: Given, And, When, Then
        assert_eq!(
            validation.implemented_steps.len(),
            4,
            "Language {:?} should find all 4 steps, found: {:?}",
            validation.language,
            validation.implemented_steps
        );
    }

    Ok(())
}

#[test]
fn should_parse_scenario_template_same_as_outline() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create a feature file with Scenario Template (synonym for Outline)
    workspace.create_feature_file(
        "auth",
        "template_test",
        r#"@core
Feature: Scenario Template Test

  @core_e2e
  Scenario Template: should handle multiple authentication methods
    Given I have <auth_method> credentials
    When I authenticate
    Then Authentication succeeds

    Examples:
      | auth_method |
      | password    |
      | key         |
"#,
    )?;

    workspace.create_rust_test(
        "auth",
        "template_test",
        r#"
#[test]
fn should_handle_multiple_authentication_methods() {
    // Given I have <auth_method> credentials
    let creds = setup();

    // When I authenticate
    let result = authenticate(&creds);

    // Then Authentication succeeds
    assert!(result.is_ok());
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let result = &results[0];

    // Should find the scenario from Scenario Template
    assert_eq!(result.validations.len(), 1);
    let validation = &result.validations[0];
    assert!(validation.test_file_found);
    assert!(
        validation.missing_steps.is_empty(),
        "Should have no missing steps, but missing: {:?}",
        validation.missing_steps
    );
    assert_eq!(validation.implemented_steps.len(), 3);

    Ok(())
}

#[test]
fn should_not_treat_examples_rows_as_steps() -> Result<()> {
    use tests_format_validator::Feature;

    let temp_dir = TempDir::new()?;
    let feature_path = temp_dir.path().join("outline.feature");
    fs::write(
        &feature_path,
        r#"@core
Feature: Examples Table Test

  @core_e2e
  Scenario Outline: should process <input> correctly
    Given I have <input>
    When I process it
    Then Result is <output>

    Examples:
      | input | output |
      | foo   | bar    |
      | baz   | qux    |

  Scenario: should also work normally
    Given Normal setup
    When Normal action
    Then Normal result
"#,
    )?;

    let feature = Feature::parse_from_file(&feature_path)?;

    // Should find 2 scenarios
    assert_eq!(feature.scenarios.len(), 2, "Should find both scenarios");

    // First scenario (Outline) should have 3 steps, NOT include Examples rows
    let outline = &feature.scenarios[0];
    assert_eq!(
        outline.name, "should process <input> correctly",
        "Should parse Scenario Outline name"
    );
    assert_eq!(
        outline.steps.len(),
        3,
        "Scenario Outline should have 3 steps (not Examples rows), got: {:?}",
        outline.steps.iter().map(|s| &s.text).collect::<Vec<_>>()
    );

    // Second scenario should also parse correctly
    let normal = &feature.scenarios[1];
    assert_eq!(normal.name, "should also work normally");
    assert_eq!(normal.steps.len(), 3);

    Ok(())
}

// ===== Breaking Change Detection Tests =====

#[test]
fn should_detect_simple_breaking_change_annotations_in_cpp() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create feature with Breaking Change annotation
    workspace.create_feature_file(
        "auth",
        "simple_breaking_change",
        TestImplementations::create_simple_breaking_change_feature(),
    )?;

    // Create C++ test with Breaking Change macros
    workspace.create_cpp_test(
        "auth",
        "simple_breaking_change",
        TestImplementations::create_cpp_test_with_simple_breaking_change(),
    )?;

    let validator = workspace.get_validator()?;

    let enhanced_results = validator.validate_all_with_breaking_changes()?;

    // Check Breaking Change report
    let breaking_changes_report = &enhanced_results.behavior_differences_report;

    assert!(
        !breaking_changes_report
            .behavior_difference_descriptions
            .is_empty(),
        "Should find Breaking Change descriptions"
    );
    assert!(
        !breaking_changes_report
            .behavior_differences_by_language
            .is_empty(),
        "Should find Breaking Changes by language"
    );

    // Check ODBC Breaking Changes
    let odbc_breaking_changes = breaking_changes_report
        .behavior_differences_by_language
        .get("odbc");
    assert!(
        odbc_breaking_changes.is_some(),
        "Should find ODBC Breaking Changes"
    );

    let odbc_breaking_changes = odbc_breaking_changes.unwrap();
    assert_eq!(
        odbc_breaking_changes.len(),
        1,
        "Should find exactly one Breaking Change"
    );

    let breaking_change = &odbc_breaking_changes[0];
    assert_eq!(
        breaking_change.behavior_difference_id, "BD#1",
        "Should find BD#1"
    );
    assert_eq!(
        breaking_change.implementations.len(),
        1,
        "Should find one implementation"
    );

    let impl_info = &breaking_change.implementations[0];
    assert_eq!(
        impl_info.test_method,
        "should authenticate using private key"
    );
    assert!(impl_info.test_file.contains("simple_breaking_change.cpp"));
    assert!(
        impl_info.test_line > 0,
        "Should have valid test line number"
    );

    // Should have both new and old behavior
    assert!(
        impl_info.new_behaviour_file.is_some(),
        "Should find new behavior"
    );
    assert!(
        impl_info.new_behaviour_line.is_some(),
        "Should find new behavior line"
    );
    assert!(
        impl_info.old_behaviour_file.is_some(),
        "Should find old behavior"
    );
    assert!(
        impl_info.old_behaviour_line.is_some(),
        "Should find old behavior line"
    );

    Ok(())
}

#[test]
fn should_detect_cross_file_breaking_change_in_helper_methods() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create feature with Breaking Change annotation
    workspace.create_feature_file(
        "auth",
        "cross_file_breaking_change",
        TestImplementations::create_cross_file_breaking_change_feature(),
    )?;

    // Create main C++ test that calls helper methods
    workspace.create_cpp_test(
        "auth",
        "cross_file_breaking_change",
        TestImplementations::create_cpp_test_with_cross_file_breaking_change(),
    )?;

    // Create common helper file with Breaking Change implementations
    workspace.create_cpp_common_file(
        "auth_helpers",
        TestImplementations::create_cpp_common_helper_with_breaking_change(),
    )?;

    let validator = workspace.get_validator()?;
    let enhanced_results = validator.validate_all_with_breaking_changes()?;

    // Check Breaking Change report
    let breaking_changes_report = &enhanced_results.behavior_differences_report;
    let odbc_breaking_changes = breaking_changes_report
        .behavior_differences_by_language
        .get("odbc");
    assert!(
        odbc_breaking_changes.is_some(),
        "Should find ODBC Breaking Changes"
    );

    let odbc_breaking_changes = odbc_breaking_changes.unwrap();
    assert_eq!(odbc_breaking_changes.len(), 2, "Should find BD#2 and BD#3");

    // Check that both Breaking Changes are found
    let breaking_change_ids: Vec<&str> = odbc_breaking_changes
        .iter()
        .map(|b| b.behavior_difference_id.as_str())
        .collect();
    assert!(breaking_change_ids.contains(&"BD#2"), "Should find BD#2");
    assert!(breaking_change_ids.contains(&"BD#3"), "Should find BD#3");

    // Check that implementations point to the helper file
    for breaking_change in odbc_breaking_changes {
        let impl_info = &breaking_change.implementations[0];
        assert_eq!(
            impl_info.test_method,
            "should authenticate using private key with helper"
        );
        assert!(impl_info
            .test_file
            .contains("cross_file_breaking_change.cpp"));

        // Breaking Change should be found in the helper file
        if let Some(new_file) = &impl_info.new_behaviour_file {
            assert!(
                new_file.contains("auth_helpers.cpp"),
                "New behavior should be in helper file"
            );
        }
        if let Some(old_file) = &impl_info.old_behaviour_file {
            assert!(
                old_file.contains("auth_helpers.cpp"),
                "Old behavior should be in helper file"
            );
        }
    }

    Ok(())
}

#[test]
fn should_detect_nested_helper_method_breaking_change() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create feature with Breaking Change annotation
    workspace.create_feature_file(
        "auth",
        "nested_breaking_change",
        TestImplementations::create_nested_breaking_change_feature(),
    )?;

    // Create C++ test with nested helper calls
    workspace.create_cpp_test(
        "auth",
        "nested_breaking_change",
        TestImplementations::create_cpp_test_with_nested_breaking_change(),
    )?;

    let validator = workspace.get_validator()?;
    let enhanced_results = validator.validate_all_with_breaking_changes()?;

    // Check Breaking Change report
    let breaking_changes_report = &enhanced_results.behavior_differences_report;
    let odbc_breaking_changes = breaking_changes_report
        .behavior_differences_by_language
        .get("odbc");
    assert!(
        odbc_breaking_changes.is_some(),
        "Should find ODBC Breaking Changes"
    );

    let odbc_breaking_changes = odbc_breaking_changes.unwrap();
    assert_eq!(odbc_breaking_changes.len(), 1, "Should find BD#4");

    let breaking_change = &odbc_breaking_changes[0];
    assert_eq!(breaking_change.behavior_difference_id, "BD#4");

    let impl_info = &breaking_change.implementations[0];
    assert_eq!(impl_info.test_method, "should handle nested authentication");

    // Should find the Breaking Change in the deeply nested helper method
    assert!(
        impl_info.new_behaviour_line.is_some(),
        "Should find Breaking Change in nested helper"
    );

    Ok(())
}

#[test]
fn should_only_find_breaking_changes_for_scenarios_with_breaking_change_annotation() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create feature with mixed scenarios - some with Breaking Change, some without
    workspace.create_feature_file(
        "auth",
        "mixed_breaking_change",
        TestImplementations::create_mixed_breaking_change_feature(),
    )?;

    // Create C++ test with Breaking Changes in both scenarios
    workspace.create_cpp_test(
        "auth",
        "mixed_breaking_change",
        TestImplementations::create_cpp_test_with_mixed_breaking_change(),
    )?;

    let validator = workspace.get_validator()?;
    let enhanced_results = validator.validate_all_with_breaking_changes()?;

    // Check Breaking Change report
    let breaking_changes_report = &enhanced_results.behavior_differences_report;
    let odbc_breaking_changes = breaking_changes_report
        .behavior_differences_by_language
        .get("odbc");
    assert!(
        odbc_breaking_changes.is_some(),
        "Should find ODBC Breaking Changes"
    );

    let odbc_breaking_changes = odbc_breaking_changes.unwrap();
    // Should now find Breaking Changes for both scenarios since both have @odbc annotation
    assert_eq!(
        odbc_breaking_changes.len(),
        2,
        "Should find BD#5 and BD#6 (both scenarios have @odbc)"
    );

    // Sort by Breaking Change ID to ensure consistent order
    let mut sorted_breaking_changes = odbc_breaking_changes.clone();
    sorted_breaking_changes.sort_by(|a, b| a.behavior_difference_id.cmp(&b.behavior_difference_id));

    assert_eq!(sorted_breaking_changes[0].behavior_difference_id, "BD#5");
    assert_eq!(
        sorted_breaking_changes[0].implementations[0].test_method,
        "should authenticate with breaking_change annotation"
    );

    assert_eq!(sorted_breaking_changes[1].behavior_difference_id, "BD#6");
    assert_eq!(
        sorted_breaking_changes[1].implementations[0].test_method,
        "should authenticate without breaking_change annotation"
    );

    Ok(())
}

#[test]
fn should_find_correct_line_numbers_for_breaking_change_locations() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create feature with Breaking Change annotation
    workspace.create_feature_file(
        "auth",
        "line_numbers",
        TestImplementations::create_line_numbers_breaking_change_feature(),
    )?;

    // Create C++ test with specific line arrangements
    workspace.create_cpp_test(
        "auth",
        "line_numbers",
        TestImplementations::create_cpp_test_with_specific_line_numbers(),
    )?;

    let validator = workspace.get_validator()?;
    let enhanced_results = validator.validate_all_with_breaking_changes()?;

    // Check Breaking Change report
    let breaking_changes_report = &enhanced_results.behavior_differences_report;
    let odbc_breaking_changes = breaking_changes_report
        .behavior_differences_by_language
        .get("odbc");
    assert!(
        odbc_breaking_changes.is_some(),
        "Should find ODBC Breaking Changes"
    );

    let odbc_breaking_changes = odbc_breaking_changes.unwrap();
    assert_eq!(odbc_breaking_changes.len(), 1, "Should find BD#7");

    let breaking_change = &odbc_breaking_changes[0];
    let impl_info = &breaking_change.implementations[0];

    // Check that line numbers are accurate
    assert_eq!(impl_info.test_line, 3, "Test should start at line 3"); // TEST_CASE line
    assert_eq!(
        impl_info.new_behaviour_line.unwrap(),
        7,
        "NEW_DRIVER_ONLY should be at line 7"
    );
    assert_eq!(
        impl_info.old_behaviour_line.unwrap(),
        12,
        "OLD_DRIVER_ONLY should be at line 12"
    );

    Ok(())
}

#[test]
fn should_handle_multiple_breaking_changes_in_single_test_method() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create feature with Breaking Change annotation
    workspace.create_feature_file(
        "auth",
        "multiple_breaking_changes",
        TestImplementations::create_multiple_breaking_changes_feature(),
    )?;

    // Create C++ test with multiple Breaking Change macros
    workspace.create_cpp_test(
        "auth",
        "multiple_breaking_changes",
        TestImplementations::create_cpp_test_with_multiple_breaking_changes(),
    )?;

    let validator = workspace.get_validator()?;
    let enhanced_results = validator.validate_all_with_breaking_changes()?;

    // Check Breaking Change report
    let breaking_changes_report = &enhanced_results.behavior_differences_report;
    let odbc_breaking_changes = breaking_changes_report
        .behavior_differences_by_language
        .get("odbc");
    assert!(
        odbc_breaking_changes.is_some(),
        "Should find ODBC Breaking Changes"
    );

    let odbc_breaking_changes = odbc_breaking_changes.unwrap();
    assert_eq!(
        odbc_breaking_changes.len(),
        3,
        "Should find BD#8, BD#9, and BD#10"
    );

    // All Breaking Changes should point to the same test method
    for breaking_change in odbc_breaking_changes {
        assert_eq!(
            breaking_change.implementations[0].test_method,
            "should handle multiple authentication methods"
        );
        assert!(
            breaking_change.implementations[0].test_line > 0,
            "Should have valid test line"
        );
    }

    // Check specific Breaking Change IDs
    let breaking_change_ids: Vec<&str> = odbc_breaking_changes
        .iter()
        .map(|b| b.behavior_difference_id.as_str())
        .collect();
    assert!(breaking_change_ids.contains(&"BD#8"), "Should find BD#8");
    assert!(breaking_change_ids.contains(&"BD#9"), "Should find BD#9");
    assert!(breaking_change_ids.contains(&"BD#10"), "Should find BD#10");

    Ok(())
}

// ===== Regression Tests for SKIP_OLD_DRIVER / SKIP_NEW_DRIVER =====

#[test]
fn should_detect_skip_old_driver_annotations_in_cpp() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_feature_file(
        "auth",
        "skip_annotations",
        TestImplementations::create_skip_annotation_feature(),
    )?;

    workspace.create_cpp_test(
        "auth",
        "skip_annotations",
        TestImplementations::create_cpp_test_with_skip_annotations(),
    )?;

    let validator = workspace.get_validator()?;
    let enhanced_results = validator.validate_all_with_breaking_changes()?;

    let report = &enhanced_results.behavior_differences_report;
    let odbc_bds = report
        .behavior_differences_by_language
        .get("odbc")
        .expect("Should find ODBC behavior differences");

    let bd_ids: Vec<&str> = odbc_bds
        .iter()
        .map(|b| b.behavior_difference_id.as_str())
        .collect();

    // Single-line SKIP_OLD_DRIVER
    assert!(
        bd_ids.contains(&"BD#11"),
        "Should detect single-line SKIP_OLD_DRIVER BD#11"
    );
    // Multi-line SKIP_OLD_DRIVER (BD# on next line)
    assert!(
        bd_ids.contains(&"BD#15"),
        "Should detect multi-line SKIP_OLD_DRIVER BD#15"
    );
    // SKIP_NEW_DRIVER
    assert!(
        bd_ids.contains(&"BD#20"),
        "Should detect SKIP_NEW_DRIVER BD#20"
    );

    // SKIP_OLD_DRIVER → new-driver behaviour points to method start, old side is "skipped"
    let bd11 = odbc_bds
        .iter()
        .find(|b| b.behavior_difference_id == "BD#11")
        .unwrap();
    let impl11 = &bd11.implementations[0];
    assert!(
        impl11.new_behaviour_file.is_some(),
        "SKIP_OLD_DRIVER should record new_behaviour_file"
    );
    assert!(
        impl11.new_behaviour_line.is_some(),
        "SKIP_OLD_DRIVER should record new_behaviour_line"
    );
    assert_eq!(
        impl11.new_behaviour_line.unwrap(),
        impl11.test_line,
        "SKIP_OLD_DRIVER new_behaviour_line should point to the test method start"
    );
    assert!(
        impl11.old_driver_skipped,
        "SKIP_OLD_DRIVER should set old_driver_skipped = true"
    );
    assert!(
        !impl11.new_driver_skipped,
        "SKIP_OLD_DRIVER should NOT set new_driver_skipped"
    );

    // SKIP_NEW_DRIVER → old-driver behaviour points to method start, new side is "skipped"
    let bd20 = odbc_bds
        .iter()
        .find(|b| b.behavior_difference_id == "BD#20")
        .unwrap();
    let impl20 = &bd20.implementations[0];
    assert!(
        impl20.old_behaviour_file.is_some(),
        "SKIP_NEW_DRIVER should record old_behaviour_file"
    );
    assert!(
        impl20.old_behaviour_line.is_some(),
        "SKIP_NEW_DRIVER should record old_behaviour_line"
    );
    assert_eq!(
        impl20.old_behaviour_line.unwrap(),
        impl20.test_line,
        "SKIP_NEW_DRIVER old_behaviour_line should point to the test method start"
    );
    assert!(
        impl20.new_driver_skipped,
        "SKIP_NEW_DRIVER should set new_driver_skipped = true"
    );
    assert!(
        !impl20.old_driver_skipped,
        "SKIP_NEW_DRIVER should NOT set old_driver_skipped"
    );

    // Multi-line SKIP_OLD_DRIVER should also point to method start
    let bd15 = odbc_bds
        .iter()
        .find(|b| b.behavior_difference_id == "BD#15")
        .unwrap();
    let impl15 = &bd15.implementations[0];
    assert_eq!(
        impl15.new_behaviour_line.unwrap(),
        impl15.test_line,
        "Multi-line SKIP_OLD_DRIVER should also point to test method start"
    );
    assert!(
        impl15.old_driver_skipped,
        "Multi-line SKIP_OLD_DRIVER should set old_driver_skipped"
    );

    Ok(())
}

// ===== Python skip_reference / skip_universal BD Tests =====

#[test]
fn should_detect_skip_reference_annotations_in_python() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_bd_yaml(
        "python",
        r#"behavior_differences:
  11:
    name: "Numeric conversion returns 22003 instead of SQL_SUCCESS"
  20:
    name: "Interval leading field precision enforcement"
"#,
    )?;

    workspace.create_feature_file(
        "auth",
        "skip_annotations_python",
        r#"@python
Feature: Python Skip Annotation Test

  @python_e2e
  Scenario: should handle numeric conversion correctly
    Given I have a numeric column
    When I fetch with small buffer
    Then correct error is returned

  @python_e2e
  Scenario: should handle interval precision
    Given I have a number column
    When I convert to interval type
    Then interval precision is enforced
"#,
    )?;

    workspace.create_python_test(
        "auth",
        "skip_annotations_python",
        r#"import pytest

@pytest.mark.skip_reference(reason="BD#11: Old driver returns SQL_SUCCESS instead of 22003")
def test_should_handle_numeric_conversion_correctly():
    # Given I have a numeric column
    stmt = setup_numeric_column()

    # When I fetch with small buffer
    ret = fetch_with_small_buffer(stmt)

    # Then correct error is returned
    assert ret == "22003"

@pytest.mark.skip_universal(reason="BD#20: New driver enforces interval leading precision")
def test_should_handle_interval_precision():
    # Given I have a number column
    stmt = setup_number_column()

    # When I convert to interval type
    ret = convert_to_interval(stmt, 999)

    # Then interval precision is enforced
    assert ret == "SQL_SUCCESS"
"#,
    )?;

    let validator = workspace.get_validator()?;
    let enhanced_results = validator.validate_all_with_breaking_changes()?;

    let report = &enhanced_results.behavior_differences_report;
    let python_bds = report
        .behavior_differences_by_language
        .get("python")
        .expect("Should find Python behavior differences");

    let bd_ids: Vec<&str> = python_bds
        .iter()
        .map(|b| b.behavior_difference_id.as_str())
        .collect();

    assert!(
        bd_ids.contains(&"BD#11"),
        "Should detect skip_reference BD#11, found: {:?}",
        bd_ids
    );
    assert!(
        bd_ids.contains(&"BD#20"),
        "Should detect skip_universal BD#20, found: {:?}",
        bd_ids
    );

    // skip_reference → old driver is skipped, new-driver behaviour points to method start
    let bd11 = python_bds
        .iter()
        .find(|b| b.behavior_difference_id == "BD#11")
        .unwrap();
    let impl11 = &bd11.implementations[0];
    assert!(
        impl11.new_behaviour_file.is_some(),
        "skip_reference should record new_behaviour_file"
    );
    assert!(
        impl11.old_driver_skipped,
        "skip_reference should set old_driver_skipped = true"
    );
    assert!(
        !impl11.new_driver_skipped,
        "skip_reference should NOT set new_driver_skipped"
    );

    // skip_universal → new driver is skipped, old-driver behaviour points to method start
    let bd20 = python_bds
        .iter()
        .find(|b| b.behavior_difference_id == "BD#20")
        .unwrap();
    let impl20 = &bd20.implementations[0];
    assert!(
        impl20.old_behaviour_file.is_some(),
        "skip_universal should record old_behaviour_file"
    );
    assert!(
        impl20.new_driver_skipped,
        "skip_universal should set new_driver_skipped = true"
    );
    assert!(
        !impl20.old_driver_skipped,
        "skip_universal should NOT set old_driver_skipped"
    );

    Ok(())
}

// ===== JDBC SKIP_OLD_DRIVER / SKIP_NEW_DRIVER BD Tests =====

#[test]
fn should_detect_skip_driver_annotations_in_jdbc() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_bd_yaml(
        "jdbc",
        r#"behavior_differences:
  11:
    name: "Numeric conversion returns 22003 instead of SQL_SUCCESS"
  20:
    name: "Interval leading field precision enforcement"
"#,
    )?;

    workspace.create_feature_file(
        "auth",
        "skip_annotations_jdbc",
        r#"@jdbc
Feature: JDBC Skip Annotation Test

  @jdbc_int
  Scenario: should handle numeric conversion correctly
    Given I have a numeric column
    When I fetch with small buffer
    Then correct error is returned

  @jdbc_int
  Scenario: should handle interval precision
    Given I have a number column
    When I convert to interval type
    Then interval precision is enforced
"#,
    )?;

    workspace.create_java_test(
        "auth",
        "SkipAnnotationsJdbc",
        r#"
import org.junit.jupiter.api.Test;
import static org.junit.jupiter.api.Assertions.*;

public class SkipAnnotationsJdbcTest {
    @Test
    public void shouldHandleNumericConversionCorrectly() throws Exception {
        // Given I have a numeric column
        Statement stmt = setupNumericColumn();

        // When I fetch with small buffer
        // SKIP_OLD_DRIVER("BD#11", "Old driver returns SQL_SUCCESS instead of 22003")
        ResultSet rs = fetchWithSmallBuffer(stmt);

        // Then correct error is returned
        assertEquals("22003", getErrorCode(rs));
    }

    @Test
    public void shouldHandleIntervalPrecision() throws Exception {
        // Given I have a number column
        Statement stmt = setupNumberColumn();

        // When I convert to interval type
        // SKIP_NEW_DRIVER("BD#20", "New driver enforces interval leading precision")
        ResultSet rs = convertToInterval(stmt, 999);

        // Then interval precision is enforced
        assertEquals("SQL_SUCCESS", getResult(rs));
    }
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let enhanced_results = validator.validate_all_with_breaking_changes()?;

    let report = &enhanced_results.behavior_differences_report;
    let jdbc_bds = report
        .behavior_differences_by_language
        .get("jdbc")
        .expect("Should find JDBC behavior differences");

    let bd_ids: Vec<&str> = jdbc_bds
        .iter()
        .map(|b| b.behavior_difference_id.as_str())
        .collect();

    assert!(
        bd_ids.contains(&"BD#11"),
        "Should detect SKIP_OLD_DRIVER BD#11, found: {:?}",
        bd_ids
    );
    assert!(
        bd_ids.contains(&"BD#20"),
        "Should detect SKIP_NEW_DRIVER BD#20, found: {:?}",
        bd_ids
    );

    // SKIP_OLD_DRIVER → old driver is skipped, new-driver behaviour points to method start
    let bd11 = jdbc_bds
        .iter()
        .find(|b| b.behavior_difference_id == "BD#11")
        .unwrap();
    let impl11 = &bd11.implementations[0];
    assert!(
        impl11.new_behaviour_file.is_some(),
        "SKIP_OLD_DRIVER should record new_behaviour_file"
    );
    assert_eq!(
        impl11.new_behaviour_line.unwrap(),
        impl11.test_line,
        "SKIP_OLD_DRIVER new_behaviour_line should point to method start"
    );
    assert!(
        impl11.old_driver_skipped,
        "SKIP_OLD_DRIVER should set old_driver_skipped = true"
    );
    assert!(
        !impl11.new_driver_skipped,
        "SKIP_OLD_DRIVER should NOT set new_driver_skipped"
    );

    // SKIP_NEW_DRIVER → new driver is skipped, old-driver behaviour points to method start
    let bd20 = jdbc_bds
        .iter()
        .find(|b| b.behavior_difference_id == "BD#20")
        .unwrap();
    let impl20 = &bd20.implementations[0];
    assert!(
        impl20.old_behaviour_file.is_some(),
        "SKIP_NEW_DRIVER should record old_behaviour_file"
    );
    assert_eq!(
        impl20.old_behaviour_line.unwrap(),
        impl20.test_line,
        "SKIP_NEW_DRIVER old_behaviour_line should point to method start"
    );
    assert!(
        impl20.new_driver_skipped,
        "SKIP_NEW_DRIVER should set new_driver_skipped = true"
    );
    assert!(
        !impl20.old_driver_skipped,
        "SKIP_NEW_DRIVER should NOT set old_driver_skipped"
    );

    Ok(())
}

// ===== .NET test project Tests =====

#[test]
fn should_find_dotnet_scenarios_split_across_e2e_and_wiremock_projects() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_feature_file(
        "auth",
        "split_auth",
        r#"@dotnet
Feature: Split auth

  @dotnet_e2e
  Scenario: should log in against a live account
    Given a live account
    When Trying to Connect
    Then Login is successful

  @dotnet_e2e
  Scenario: should fail when the mock rejects the login
    Given a mock that rejects the login
    When Trying to Connect
    Then There is error returned
"#,
    )?;

    workspace.create_dotnet_test(
        "Snowflake.Data.Tests.E2E",
        "SplitAuth",
        r#"
public class SplitAuthTest
{
    [SnowflakeFact]
    public void ShouldLogInAgainstALiveAccount()
    {
        // Given a live account
        var connection = Create();
        // When Trying to Connect
        connection.Open();
        // Then Login is successful
        Assert.True(connection.IsOpen());
    }
}
"#,
    )?;

    workspace.create_dotnet_test(
        "Snowflake.Data.Tests.Wiremock",
        "SplitAuth",
        r#"
public class SplitAuthTest
{
    [SnowflakeFact]
    public void ShouldFailWhenTheMockRejectsTheLogin()
    {
        // Given a mock that rejects the login
        var connection = CreateAgainstMock();
        // When Trying to Connect
        var exception = Assert.ThrowsAny<Exception>(connection.Open);
        // Then There is error returned
        Assert.NotNull(exception);
    }
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let validation = &results[0].validations[0];
    assert!(validation.test_file_found);
    assert!(
        validation.warnings.is_empty(),
        "Both scenarios should resolve, but got warnings: {:?}",
        validation.warnings
    );
    assert!(
        validation.missing_steps.is_empty(),
        "Should have no missing steps, but has: {:?}",
        validation.missing_steps
    );

    Ok(())
}

// ===== .NET BD marker Tests =====

#[test]
fn should_detect_skip_markers_in_dotnet_reference_overrides() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_bd_yaml("dotnet", "behavior_differences: {}\n")?;
    let area = workspace
        .workspace_root
        .join("dotnet/behavior_differences/connection");
    fs::create_dir_all(&area)?;
    fs::write(
        area.join("untrusted-root-rejected.yaml"),
        "name: \"Untrusted root certificate is rejected\"\ntype: change\nrationale: \"sf_core verifies the chain\"\n",
    )?;

    workspace.create_feature_file(
        "connection",
        "untrusted_root",
        r#"@dotnet
Feature: Untrusted root

  @dotnet_e2e
  Scenario: should reject an untrusted root certificate
    Given a server with a self-signed certificate
    When I connect
    Then the connection is rejected
"#,
    )?;

    workspace.create_dotnet_test(
        "Snowflake.Data.Tests.E2E",
        "UntrustedRoot",
        r#"
namespace Snowflake.Data.Tests.E2E;

public class UntrustedRootTest
{
    [SnowflakeFact]
    public async Task ShouldRejectAnUntrustedRootCertificateAsync()
    {
        Skip.OnOldDriver("BD#untrusted-root-rejected", "Old driver has no bypass for WireMock's CA");

        // Given a server with a self-signed certificate
        var server = StartServer();

        // When I connect
        var error = await ConnectAsync(server);

        // Then the connection is rejected
        Assert.NotNull(error);
    }
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let enhanced_results = validator.validate_all_with_breaking_changes()?;

    let report = &enhanced_results.behavior_differences_report;
    let dotnet_bds = report
        .behavior_differences_by_language
        .get("dotnet")
        .expect("Should find .NET behavior differences");

    let bd = dotnet_bds
        .iter()
        .find(|b| b.behavior_difference_id == "BD#untrusted-root-rejected")
        .expect("Should detect Skip.OnOldDriver BD");
    assert!(bd
        .description
        .contains("Untrusted root certificate is rejected"));
    assert_eq!(bd.implementations.len(), 1);
    let implementation = &bd.implementations[0];
    assert_eq!(
        implementation.test_file,
        "dotnet/tests/Snowflake.Data.Tests.E2E/UntrustedRootTest.cs"
    );
    assert_eq!(
        implementation.new_behaviour_line,
        Some(implementation.test_line)
    );
    assert!(implementation.old_driver_skipped);
    assert!(!implementation.new_driver_skipped);

    Ok(())
}

#[test]
fn should_detect_wrapped_and_only_markers_in_dotnet_and_ignore_commented_ones() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_bd_yaml(
        "dotnet",
        r#"behavior_differences:
  server-version-patch:
    name: "ServerVersion includes the patch digit"
  untrusted-root-rejected:
    name: "Untrusted root certificate is rejected"
  commented-out:
    name: "Only referenced from a comment"
"#,
    )?;

    workspace.create_feature_file(
        "connection",
        "server_version",
        r#"@dotnet
Feature: Server version

  @dotnet_e2e
  Scenario: should report the server version
    Given an open connection
    When I read the server version
    Then it matches the driver's format

  @dotnet_e2e
  Scenario: should reject an untrusted root certificate
    Given a server with a self-signed certificate
    When I connect
    Then the connection is rejected
"#,
    )?;

    workspace.create_dotnet_test(
        "Snowflake.Data.Tests.E2E",
        "ServerVersion",
        r#"
namespace Snowflake.Data.Tests.E2E;

public class ServerVersionTest
{
    [SnowflakeFact]
    public void ShouldReportTheServerVersion()
    {
        // Given an open connection
        var connection = OpenConnection();

        // When I read the server version
        var version = connection.ServerVersion;

        // Then it matches the driver's format
        // Skip.OnOldDriver("BD#commented-out", "disabled");
        if (BehaviorDifference.NewDriverOnly(
                "BD#server-version-patch"))
        {
            Assert.Equal("9.1.0", version);
        }
        if (BehaviorDifference.OldDriverOnly("BD#server-version-patch")) // BehaviorDifference.NewDriverOnly("BD#commented-out")
        {
            Assert.Equal("9.1", version);
        }
    }

    [SnowflakeFact]
    public async Task ShouldRejectAnUntrustedRootCertificateAsync()
    {
        Skip.OnNewDriver(
            "BD#untrusted-root-rejected",
            "Covered by the new-driver run");

        // Given a server with a self-signed certificate
        var server = StartServer();

        // When I connect
        var error = await ConnectAsync(server);

        // Then the connection is rejected
        Assert.NotNull(error);
    }
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let enhanced_results = validator.validate_all_with_breaking_changes()?;

    let report = &enhanced_results.behavior_differences_report;
    let dotnet_bds = report
        .behavior_differences_by_language
        .get("dotnet")
        .expect("Should find .NET behavior differences");

    let find_bd = |id: &str| dotnet_bds.iter().find(|b| b.behavior_difference_id == id);

    let version = find_bd("BD#server-version-patch").expect("Should detect Only markers");
    assert_eq!(version.implementations.len(), 1);
    let implementation = &version.implementations[0];
    assert_eq!(
        implementation.test_file,
        "dotnet/tests/Snowflake.Data.Tests.E2E/ServerVersionTest.cs"
    );
    assert_eq!(implementation.new_behaviour_line, Some(17));
    assert_eq!(implementation.old_behaviour_line, Some(22));
    assert!(!implementation.old_driver_skipped);
    assert!(!implementation.new_driver_skipped);

    let untrusted =
        find_bd("BD#untrusted-root-rejected").expect("Should detect wrapped Skip.OnNewDriver");
    assert_eq!(untrusted.implementations.len(), 1);
    let implementation = &untrusted.implementations[0];
    assert_eq!(
        implementation.test_file,
        "dotnet/tests/Snowflake.Data.Tests.E2E/ServerVersionTest.cs"
    );
    assert_eq!(
        implementation.old_behaviour_line,
        Some(implementation.test_line)
    );
    assert!(implementation.new_driver_skipped);
    assert!(!implementation.old_driver_skipped);

    assert!(
        find_bd("BD#commented-out").is_none_or(|bd| bd.implementations.is_empty()),
        "Commented-out markers must not be reported"
    );

    Ok(())
}

// ===== JDBC assumeTrue BD Tests =====

#[test]
fn should_detect_assume_true_annotations_in_jdbc() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_bd_yaml(
        "jdbc",
        r#"behavior_differences:
  15:
    name: "Float buffer truncation returns 01004 instead of SQL_ERROR"
"#,
    )?;

    workspace.create_feature_file(
        "auth",
        "assume_true_jdbc",
        r#"@jdbc
Feature: JDBC Assume True Test

  @jdbc_int
  Scenario: should skip old driver via assumption
    Given I have a float column
    When I fetch with small char buffer
    Then truncation warning is returned
"#,
    )?;

    workspace.create_java_test(
        "auth",
        "AssumeTrueJdbc",
        r#"
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.Assumptions;
import static org.junit.jupiter.api.Assertions.*;

public class AssumeTrueJdbcTest {
    @Test
    public void shouldSkipOldDriverViaAssumption() throws Exception {
        // Given I have a float column
        Statement stmt = setupFloatColumn();
        Assumptions.assumeTrue(isNewDriver(), "BD#15: Old driver returns SQL_ERROR");

        // When I fetch with small char buffer
        ResultSet rs = fetchFloatSmallBuffer(stmt);

        // Then truncation warning is returned
        assertEquals("01004", getSqlState(rs));
    }
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let enhanced_results = validator.validate_all_with_breaking_changes()?;

    let report = &enhanced_results.behavior_differences_report;
    let jdbc_bds = report
        .behavior_differences_by_language
        .get("jdbc")
        .expect("Should find JDBC behavior differences");

    let bd_ids: Vec<&str> = jdbc_bds
        .iter()
        .map(|b| b.behavior_difference_id.as_str())
        .collect();

    assert!(
        bd_ids.contains(&"BD#15"),
        "Should detect assumeTrue(isNewDriver()) BD#15, found: {:?}",
        bd_ids
    );

    let bd15 = jdbc_bds
        .iter()
        .find(|b| b.behavior_difference_id == "BD#15")
        .unwrap();
    let impl15 = &bd15.implementations[0];
    assert!(
        impl15.new_behaviour_file.is_some(),
        "assumeTrue(isNewDriver) should record new_behaviour_file"
    );
    assert!(
        impl15.old_driver_skipped,
        "assumeTrue(isNewDriver) should set old_driver_skipped = true"
    );

    Ok(())
}

// ===== Regression Tests for Feature Name Collision in BD Processing =====

/// Test that behaviour differences are found for a shared feature with BD annotations.
#[test]
fn should_find_behavior_differences_when_feature_names_collide() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // shared/auth/key_auth.feature — contains the scenario whose test has BD annotations
    workspace.create_feature_file_in_folder(
        "shared",
        "auth",
        "key_auth",
        r#"@core @odbc @python
Feature: Key Auth (shared)

  @core_int @odbc_int @python_int
  Scenario: should fail when no key provided
    Given Authentication is set to JWT
    When Trying to Connect with no key provided
    Then There is error returned
"#,
    )?;

    // C++ test matching the *shared* scenario, with BD annotation
    workspace.create_cpp_test(
        "auth",
        "key_auth",
        r#"#include <catch2/catch.hpp>

TEST_CASE("should fail when no key provided") {
    // Given Authentication is set to JWT
    auto conn = setup_jwt_connection();

    // When Trying to Connect with no key provided
    auto ret = connect(conn);

    // Then There is error returned
    OLD_DRIVER_ONLY("BD#1") {
        CHECK(get_error_code(conn) == 20032);
    }

    NEW_DRIVER_ONLY("BD#1") {
        CHECK(get_error_code(conn) == 0);
    }
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let enhanced_results = validator.validate_all_with_breaking_changes()?;
    let report = &enhanced_results.behavior_differences_report;

    let odbc_bds = report
        .behavior_differences_by_language
        .get("odbc")
        .expect("Should find ODBC behaviour differences from shared feature");

    let bd_ids: Vec<&str> = odbc_bds
        .iter()
        .map(|b| b.behavior_difference_id.as_str())
        .collect();

    assert!(
        bd_ids.contains(&"BD#1"),
        "BD#1 must be found from shared feature. Found: {:?}",
        bd_ids
    );

    Ok(())
}

// ===== Regression Tests for Path-Based Feature IDs =====

/// Test that features with the same name in different subfolders within shared/ are treated as separate.
#[test]
fn should_not_conflate_features_with_same_name_in_different_folders() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create shared/session/logout.feature - applies to Rust and ODBC
    workspace.create_feature_file_in_folder(
        "shared",
        "session",
        "logout",
        r#"@core @odbc
Feature: Shared Logout

  @core_e2e @odbc_e2e
  Scenario: User can logout from shared session
    Given I am logged in
    When I click logout
    Then I should be logged out
"#,
    )?;

    // Create shared/auth/logout.feature - Rust-only feature in a different subfolder
    workspace.create_feature_file_in_folder(
        "shared",
        "auth",
        "logout",
        r#"@core
Feature: Auth Logout

  @core_e2e
  Scenario: User can force logout all sessions
    Given I am logged in on multiple devices
    When I force logout all sessions
    Then all sessions should be terminated
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    // Should have 2 separate features, not conflated into one
    assert_eq!(results.len(), 2, "Should find 2 separate features");

    // Verify both features have distinct paths
    // Normalize path separators for cross-platform compatibility (Windows uses backslashes)
    let normalize_path = |p: &std::path::Path| p.to_string_lossy().replace('\\', "/");
    let feature_paths: Vec<_> = results
        .iter()
        .map(|r| normalize_path(&r.feature_file))
        .collect();

    assert!(
        feature_paths.iter().any(|p| p.contains("shared/session")),
        "Should find shared/session/logout.feature"
    );
    assert!(
        feature_paths.iter().any(|p| p.contains("shared/auth")),
        "Should find shared/auth/logout.feature"
    );

    // Verify the session feature requires BOTH Rust and ODBC
    let session_result = results
        .iter()
        .find(|r| normalize_path(&r.feature_file).contains("shared/session"))
        .expect("Should find session feature");
    let session_languages: Vec<_> = session_result
        .validations
        .iter()
        .map(|v| &v.language)
        .collect();
    assert!(
        session_languages.contains(&&tests_format_validator::Language::Rust),
        "Session feature should require Rust"
    );
    assert!(
        session_languages.contains(&&tests_format_validator::Language::Odbc),
        "Session feature should require ODBC"
    );

    // Verify the auth feature requires ONLY Rust (not ODBC)
    let auth_result = results
        .iter()
        .find(|r| normalize_path(&r.feature_file).contains("shared/auth"))
        .expect("Should find auth feature");
    let auth_languages: Vec<_> = auth_result
        .validations
        .iter()
        .map(|v| &v.language)
        .collect();
    assert!(
        auth_languages.contains(&&tests_format_validator::Language::Rust),
        "Auth feature should require Rust"
    );
    assert!(
        !auth_languages.contains(&&tests_format_validator::Language::Odbc),
        "Auth feature should NOT require ODBC"
    );

    Ok(())
}

/// Test that language-specific folders don't require tests when no scenarios have
/// implementation tags (e.g., @jdbc_e2e, @odbc_e2e).
/// This is a regression test for features that document planned behavior without implementations.
#[test]
fn should_not_require_tests_when_no_implementation_tags_exist() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create shared/session/logout.feature with NO implementation tags
    // A feature with no language tags and no scenario-level implementation tags means
    // "not yet attributed to any language" — no tests required.
    workspace.create_feature_file_in_folder(
        "shared",
        "session",
        "logout",
        r#"Feature: JDBC Logout (Planned)

  # This feature documents planned behavior - no implementation tags means no tests required
  Scenario: User can logout from JDBC connection
    Given I have an active JDBC connection
    When I close the connection
    Then the session should be terminated
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    // The feature should be found
    assert_eq!(results.len(), 1);

    // Since there are no implementation tags, no language validations should be generated
    let jdbc_validations: Vec<_> = results[0]
        .validations
        .iter()
        .filter(|v| v.language == tests_format_validator::Language::Jdbc)
        .collect();

    assert!(
        jdbc_validations.is_empty(),
        "Should not require JDBC tests when no implementation tags exist"
    );

    Ok(())
}

/// Test that features with implementation tags DO require test files
#[test]
fn should_require_tests_when_implementation_tags_exist() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create shared/session/logout.feature WITH implementation tag @jdbc_e2e
    workspace.create_feature_file_in_folder(
        "shared",
        "session",
        "logout",
        r#"@jdbc
Feature: JDBC Logout

  @jdbc_e2e
  Scenario: User can logout from JDBC connection
    Given I have an active JDBC connection
    When I close the connection
    Then the session should be terminated
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    // The feature should be found
    assert_eq!(results.len(), 1);

    // Since there IS a @jdbc_e2e tag, JDBC validation should be performed
    let jdbc_validations: Vec<_> = results[0]
        .validations
        .iter()
        .filter(|v| v.language == tests_format_validator::Language::Jdbc)
        .collect();

    assert_eq!(
        jdbc_validations.len(),
        1,
        "Should require JDBC validation when @jdbc_e2e tag exists"
    );

    // And since we didn't create a test file, it should report missing
    assert!(
        !jdbc_validations[0].test_file_found,
        "Should report test file not found"
    );

    Ok(())
}

// ===== Empty Steps Validation Tests =====

#[test]
fn should_report_empty_steps_in_rust_when_step_comment_has_no_code() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_feature_file(
        "auth",
        "empty_steps_rust",
        r#"@core
Feature: Empty Steps Rust Test

  @core_e2e
  Scenario: should detect empty steps in rust
    Given I have valid credentials
    When I attempt to login
    Then login should succeed
"#,
    )?;

    workspace.create_rust_test(
        "auth",
        "empty_steps_rust",
        r#"
#[test]
fn should_detect_empty_steps_in_rust() {
    // Given I have valid credentials
    let credentials = setup_valid_credentials();

    // When I attempt to login

    // Then login should succeed
    assert!(login_succeeded());
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let validation = &results[0].validations[0];
    assert!(validation.test_file_found);
    assert!(
        validation.missing_steps.is_empty(),
        "Should have no missing steps, but has: {:?}",
        validation.missing_steps
    );
    assert_eq!(
        validation.empty_steps.len(),
        1,
        "Should have exactly 1 empty step, but has: {:?}",
        validation.empty_steps
    );
    assert!(
        validation.empty_steps[0].contains("When"),
        "Empty step should be the 'When' step, got: {}",
        validation.empty_steps[0]
    );

    assert_eq!(validation.missing_steps_by_method.len(), 1);
    let method_validation = &validation.missing_steps_by_method[0];
    assert_eq!(method_validation.empty_steps.len(), 1);
    assert!(method_validation.empty_steps[0].contains("When"));

    Ok(())
}

#[test]
fn should_report_empty_steps_in_jdbc_when_step_comment_has_no_code() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_feature_file(
        "auth",
        "empty_steps_jdbc",
        r#"@jdbc
Feature: Empty Steps JDBC Test

  @jdbc_int
  Scenario: should detect empty steps in jdbc
    Given Snowflake client is logged in
    When Query is executed
    Then result should be correct
"#,
    )?;

    workspace.create_java_test(
        "auth",
        "EmptyStepsJdbc",
        r#"
import org.junit.Test;
import static org.junit.Assert.*;

public class EmptyStepsJdbcTest {
    @Test
    public void shouldDetectEmptyStepsInJdbc() throws Exception {
        // Given Snowflake client is logged in
        Connection connection = getDefaultConnection();

        // When Query is executed

        // Then result should be correct
        assertTrue(result.isSuccess());
    }
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let validation = &results[0].validations[0];
    assert!(validation.test_file_found);
    assert!(
        validation.missing_steps.is_empty(),
        "Should have no missing steps, but has: {:?}",
        validation.missing_steps
    );
    assert_eq!(
        validation.empty_steps.len(),
        1,
        "Should have exactly 1 empty step, but has: {:?}",
        validation.empty_steps
    );
    assert!(validation.empty_steps[0].contains("When"));

    Ok(())
}

#[test]
fn should_report_empty_steps_in_odbc_when_step_comment_has_no_code() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_feature_file(
        "auth",
        "empty_steps_odbc",
        r#"@odbc
Feature: Empty Steps ODBC Test

  @odbc_e2e
  Scenario: should detect empty steps in odbc
    Given I have valid credentials
    When I attempt to login
    Then login should succeed
"#,
    )?;

    workspace.create_cpp_test(
        "auth",
        "empty_steps_odbc",
        r#"
#include <catch2/catch.hpp>

TEST_CASE("should detect empty steps in odbc") {
    // Given I have valid credentials
    auto credentials = setup_valid_credentials();

    // When I attempt to login

    // Then login should succeed
    REQUIRE(login_succeeded());
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let validation = &results[0].validations[0];
    assert!(validation.test_file_found);
    assert!(
        validation.missing_steps.is_empty(),
        "Should have no missing steps, but has: {:?}",
        validation.missing_steps
    );
    assert_eq!(
        validation.empty_steps.len(),
        1,
        "Should have exactly 1 empty step, but has: {:?}",
        validation.empty_steps
    );
    assert!(validation.empty_steps[0].contains("When"));

    Ok(())
}

#[test]
fn should_report_empty_steps_in_python_when_step_comment_has_no_code() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_feature_file(
        "auth",
        "empty_steps_python",
        r#"@python
Feature: Empty Steps Python Test

  @python_e2e
  Scenario: should detect empty steps in python
    Given I have valid credentials
    When I attempt to login
    Then login should succeed
"#,
    )?;

    workspace.create_python_test(
        "auth",
        "empty_steps_python",
        r#"
def test_should_detect_empty_steps_in_python():
    # Given I have valid credentials
    credentials = setup_valid_credentials()

    # When I attempt to login

    # Then login should succeed
    assert login_succeeded()
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let validation = &results[0].validations[0];
    assert!(validation.test_file_found);
    assert!(
        validation.missing_steps.is_empty(),
        "Should have no missing steps, but has: {:?}",
        validation.missing_steps
    );
    assert_eq!(
        validation.empty_steps.len(),
        1,
        "Should have exactly 1 empty step, but has: {:?}",
        validation.empty_steps
    );
    assert!(validation.empty_steps[0].contains("When"));

    Ok(())
}

#[test]
fn should_not_report_empty_steps_when_all_steps_have_code() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_feature_file(
        "auth",
        "no_empty_steps",
        r#"@core @jdbc @odbc @python
Feature: No Empty Steps Test

  @core_e2e @jdbc_int @odbc_e2e @python_e2e
  Scenario: should have no empty steps
    Given I have valid credentials
    When I attempt to login
    Then login should succeed
    And I should have access
"#,
    )?;

    workspace.create_rust_test(
        "auth",
        "no_empty_steps",
        r#"
#[test]
fn should_have_no_empty_steps() {
    // Given I have valid credentials
    let credentials = setup_valid_credentials();

    // When I attempt to login
    let result = attempt_login(&credentials);

    // Then login should succeed
    assert!(result.is_ok());

    // And I should have access
    assert!(has_access(&result.unwrap()));
}
"#,
    )?;

    workspace.create_java_test(
        "auth",
        "NoEmptySteps",
        r#"
import org.junit.Test;
import static org.junit.Assert.*;

public class NoEmptyStepsTest {
    @Test
    public void shouldHaveNoEmptySteps() throws Exception {
        // Given I have valid credentials
        Credentials credentials = setupValidCredentials();

        // When I attempt to login
        LoginResult result = attemptLogin(credentials);

        // Then login should succeed
        assertTrue(result.isSuccess());

        // And I should have access
        assertTrue(result.hasAccess());
    }
}
"#,
    )?;

    workspace.create_cpp_test(
        "auth",
        "no_empty_steps",
        r#"
#include <catch2/catch.hpp>

TEST_CASE("should have no empty steps") {
    // Given I have valid credentials
    auto credentials = setup_valid_credentials();

    // When I attempt to login
    auto result = attempt_login(credentials);

    // Then login should succeed
    REQUIRE(result.is_success());

    // And I should have access
    REQUIRE(has_access(result));
}
"#,
    )?;

    workspace.create_python_test(
        "auth",
        "no_empty_steps",
        r#"
def test_should_have_no_empty_steps():
    # Given I have valid credentials
    credentials = setup_valid_credentials()

    # When I attempt to login
    result = attempt_login(credentials)

    # Then login should succeed
    assert result.is_success()

    # And I should have access
    assert result.has_access()
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    for validation in &results[0].validations {
        assert!(
            validation.test_file_found,
            "Language {:?} should find test file",
            validation.language
        );
        assert!(
            validation.missing_steps.is_empty(),
            "Language {:?} should have no missing steps, but has: {:?}",
            validation.language,
            validation.missing_steps
        );
        assert!(
            validation.empty_steps.is_empty(),
            "Language {:?} should have no empty steps, but has: {:?}",
            validation.language,
            validation.empty_steps
        );
    }

    Ok(())
}

#[test]
fn should_report_multiple_empty_steps_in_same_method() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_feature_file(
        "auth",
        "multi_empty",
        r#"@core
Feature: Multiple Empty Steps Test

  @core_e2e
  Scenario: should detect multiple empty steps
    Given I have valid credentials
    When I attempt to login
    Then login should succeed
    And I should have access
"#,
    )?;

    workspace.create_rust_test(
        "auth",
        "multi_empty",
        r#"
#[test]
fn should_detect_multiple_empty_steps() {
    // Given I have valid credentials

    // When I attempt to login

    // Then login should succeed
    assert!(login_succeeded());

    // And I should have access
    assert!(has_access());
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let validation = &results[0].validations[0];
    assert!(validation.test_file_found);
    assert_eq!(
        validation.empty_steps.len(),
        2,
        "Should have 2 empty steps (Given and When), but has: {:?}",
        validation.empty_steps
    );
    assert!(validation.empty_steps.iter().any(|s| s.contains("Given")));
    assert!(validation.empty_steps.iter().any(|s| s.contains("When")));

    Ok(())
}

#[test]
fn should_report_last_step_as_empty_when_no_code_follows() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_feature_file(
        "auth",
        "last_empty",
        r#"@core
Feature: Last Empty Step Test

  @core_e2e
  Scenario: should detect last empty step
    Given I have valid credentials
    When I attempt to login
    Then login should succeed
"#,
    )?;

    workspace.create_rust_test(
        "auth",
        "last_empty",
        r#"
#[test]
fn should_detect_last_empty_step() {
    // Given I have valid credentials
    let credentials = setup_valid_credentials();

    // When I attempt to login
    let result = attempt_login(&credentials);

    // Then login should succeed
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let validation = &results[0].validations[0];
    assert!(validation.test_file_found);
    assert_eq!(
        validation.empty_steps.len(),
        1,
        "Should have 1 empty step (Then), but has: {:?}",
        validation.empty_steps
    );
    assert!(validation.empty_steps[0].contains("Then"));

    Ok(())
}

#[test]
fn should_not_count_continuation_comments_as_code() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_feature_file(
        "auth",
        "continuation_empty",
        r#"@jdbc
Feature: Continuation Comment Test

  @jdbc_int
  Scenario: should not count continuations as code
    Given Snowflake client is logged in
    When Query "SELECT 'hello'::<type>, 'Hello World'::<type>, '日本語テスト'::<type>" is executed
    Then All values should be returned as appropriate type
"#,
    )?;

    workspace.create_java_test(
        "auth",
        "ContinuationEmpty",
        r#"
import org.junit.Test;
import static org.junit.Assert.*;

public class ContinuationEmptyTest {
    @Test
    public void shouldNotCountContinuationsAsCode() throws Exception {
        // Given Snowflake client is logged in
        Connection connection = getDefaultConnection();

        // When Query "SELECT 'hello'::<type>, 'Hello World'::<type>,
        // '日本語テスト'::<type>" is executed

        // Then All values should be returned as appropriate type
        assertSingleRow(resultSet, Arrays.asList("hello", "Hello World"));
    }
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    let validation = &results[0].validations[0];
    assert!(validation.test_file_found);
    assert_eq!(
        validation.empty_steps.len(),
        1,
        "Should have 1 empty step (When with continuation), but has: {:?}",
        validation.empty_steps
    );
    assert!(validation.empty_steps[0].contains("When"));

    Ok(())
}

#[test]
fn should_fail_when_scenario_missing_when_step() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_feature_file(
        "auth",
        "missing_when",
        r#"@core
Feature: Missing When Test

  @core_e2e
  Scenario: should fail without when
    Given Snowflake client is logged in
    Then Something should happen
"#,
    )?;

    workspace.create_rust_test(
        "auth",
        "missing_when",
        r#"
#[test]
fn should_fail_without_when() {
    // Given Snowflake client is logged in
    let client = connect();

    // Then Something should happen
    assert!(client.is_connected());
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].scenario_structure_errors.len(), 1);
    assert!(results[0].scenario_structure_errors[0].contains("When"));

    Ok(())
}

#[test]
fn should_fail_when_scenario_missing_then_step() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_feature_file(
        "auth",
        "missing_then",
        r#"@core
Feature: Missing Then Test

  @core_e2e
  Scenario: should fail without then
    Given Snowflake client is logged in
    When Something is executed
"#,
    )?;

    workspace.create_rust_test(
        "auth",
        "missing_then",
        r#"
#[test]
fn should_fail_without_then() {
    // Given Snowflake client is logged in
    let client = connect();

    // When Something is executed
    client.execute("SELECT 1");
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].scenario_structure_errors.len(), 1);
    assert!(results[0].scenario_structure_errors[0].contains("Then"));

    Ok(())
}

#[test]
fn should_fail_when_scenario_missing_both_when_and_then() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_feature_file(
        "auth",
        "missing_both",
        r#"@core
Feature: Missing Both Test

  @core_e2e
  Scenario: should fail without when and then
    Given Snowflake client is logged in
"#,
    )?;

    workspace.create_rust_test(
        "auth",
        "missing_both",
        r#"
#[test]
fn should_fail_without_when_and_then() {
    // Given Snowflake client is logged in
    let client = connect();
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].scenario_structure_errors.len(), 2);
    assert!(results[0]
        .scenario_structure_errors
        .iter()
        .any(|e| e.contains("When")));
    assert!(results[0]
        .scenario_structure_errors
        .iter()
        .any(|e| e.contains("Then")));

    Ok(())
}

#[test]
fn should_pass_when_scenario_has_when_and_then() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_feature_file(
        "auth",
        "complete_steps",
        r#"@core
Feature: Complete Steps Test

  @core_e2e
  Scenario: should pass with all steps
    Given Snowflake client is logged in
    When Something is executed
    Then Result should be correct
"#,
    )?;

    workspace.create_rust_test(
        "auth",
        "complete_steps",
        r#"
#[test]
fn should_pass_with_all_steps() {
    // Given Snowflake client is logged in
    let client = connect();

    // When Something is executed
    let result = client.execute("SELECT 1");

    // Then Result should be correct
    assert!(result.is_ok());
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let results = validator.validate_all_features()?;

    assert_eq!(results.len(), 1);
    assert!(results[0].scenario_structure_errors.is_empty());

    Ok(())
}

// ===== WHEN/THEN Step Comment Structure Validation Tests =====

#[test]
fn gherkin_structure_e2e_test_missing_when_is_flagged() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_rust_test(
        "auth",
        "login",
        r#"
#[tokio::test]
async fn should_login_successfully() {
    // Given a valid connection
    let client = connect().await;

    // Then the session is active
    assert!(client.is_connected());
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let violations = validator.validate_gherkin_step_structure()?;

    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].violations.len(), 1);
    assert_eq!(
        violations[0].violations[0].method_name,
        "should_login_successfully"
    );
    assert!(violations[0].violations[0]
        .missing_keywords
        .contains(&"When".to_string()));

    Ok(())
}

#[test]
fn gherkin_structure_e2e_test_missing_then_is_flagged() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_rust_test(
        "auth",
        "login",
        r#"
#[test]
fn should_return_token() {
    // Given a valid connection
    let client = connect();

    // When login is called
    client.login("user", "pass");
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let violations = validator.validate_gherkin_step_structure()?;

    assert_eq!(violations.len(), 1);
    assert_eq!(
        violations[0].violations[0].method_name,
        "should_return_token"
    );
    assert!(violations[0].violations[0]
        .missing_keywords
        .contains(&"Then".to_string()));

    Ok(())
}

#[test]
fn gherkin_structure_e2e_test_with_when_and_then_passes() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    workspace.create_rust_test(
        "auth",
        "login",
        r#"
#[tokio::test(flavor = "multi_thread")]
async fn should_login_and_return_session() {
    // Given a valid connection
    let client = connect().await;

    // When login is called
    let session = client.login("user", "pass").await;

    // Then the session token is returned
    assert!(session.token().is_some());
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let violations = validator.validate_gherkin_step_structure()?;

    assert!(
        violations.is_empty(),
        "Expected no violations, got: {:?}",
        violations
    );

    Ok(())
}

#[test]
fn gherkin_structure_integration_test_with_shared_feature_is_checked() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create a shared feature so the integration test file is eligible for checking
    workspace.create_feature_file(
        "auth",
        "login",
        r#"@core
Feature: Login

  @core_int
  Scenario: should login successfully
    Given A valid connection
    When Login is called
    Then Session is active
"#,
    )?;

    // Create an integration test file missing When
    let integ_path = workspace
        .workspace_root
        .join("sf_core/tests/integration/auth");
    fs::create_dir_all(&integ_path)?;
    fs::write(
        integ_path.join("login.rs"),
        r#"
#[test]
fn should_login_successfully() {
    // Given A valid connection
    let client = connect();

    // Then Session is active
    assert!(client.is_connected());
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let violations = validator.validate_gherkin_step_structure()?;

    assert_eq!(
        violations.len(),
        1,
        "Integration test matching shared feature should be checked"
    );
    assert!(violations[0].violations[0]
        .missing_keywords
        .contains(&"When".to_string()));

    Ok(())
}

#[test]
fn gherkin_structure_integration_test_without_shared_feature_is_skipped() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // No feature file — integration test has no shared definition
    let integ_path = workspace
        .workspace_root
        .join("sf_core/tests/integration/auth");
    fs::create_dir_all(&integ_path)?;
    fs::write(
        integ_path.join("private_key_auth.rs"),
        r#"
#[test]
fn should_auth_with_key() {
    // Given a private key
    let key = load_key();

    // Then authentication succeeds
    assert!(auth(key).is_ok());
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let violations = validator.validate_gherkin_step_structure()?;

    assert!(
        violations.is_empty(),
        "Integration test with no shared feature should not be checked"
    );

    Ok(())
}

#[test]
fn gherkin_structure_integration_test_with_e2e_only_feature_is_skipped() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Feature exists but only declares e2e, not integration — the integration file should be skipped
    workspace.create_feature_file(
        "session",
        "session_parameters",
        r#"@python
Feature: Session Parameters

  @python_e2e
  Scenario: Get parameter after alter session
    Given A valid connection
    When ALTER SESSION sets a parameter
    Then The parameter value is returned
"#,
    )?;

    let integ_path = workspace.workspace_root.join("python/tests/integ/session");
    fs::create_dir_all(&integ_path)?;
    fs::write(
        integ_path.join("test_session_parameters.py"),
        r#"
def test_get_parameter_after_alter_session(connection):
    cursor = connection.cursor()
    cursor.execute("ALTER SESSION SET QUERY_TAG = 'tag'")
    value = connection._get_session_parameter("QUERY_TAG")
    assert value == "tag"
"#,
    )?;

    let validator = workspace.get_validator()?;
    let violations = validator.validate_gherkin_step_structure()?;

    assert!(
        violations.is_empty(),
        "Integration test whose shared feature has only @python_e2e should not be checked: {:?}",
        violations
    );

    Ok(())
}

#[test]
fn orphan_integration_test_with_matching_shared_feature_is_reported() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // Create a shared feature that requires Rust core integration
    workspace.create_feature_file(
        "auth",
        "login",
        r#"@core
Feature: Login

  @core_int
  Scenario: Successful login with valid credentials
    Given I have valid credentials
    When I attempt to login
    Then login should succeed
"#,
    )?;

    // Put an integration test whose name matches the feature but has no scenario tag
    let integ_path = workspace
        .workspace_root
        .join("sf_core/tests/integration/auth");
    fs::create_dir_all(&integ_path)?;
    fs::write(
        integ_path.join("login.rs"),
        r#"
#[test]
fn untagged_orphan_method() {
    // Given I have valid credentials
    let c = setup();
    // When I attempt to login
    let r = login(&c);
    // Then login should succeed
    assert!(r.is_ok());
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let orphan_results = validator.find_orphaned_tests()?;

    // The integration test file matches a shared feature — it should be checked for orphans
    let rust_orphans = orphan_results
        .iter()
        .find(|o| o.language == tests_format_validator::Language::Rust);
    assert!(
        rust_orphans.is_some(),
        "Rust integration file matching a shared feature should be reported"
    );
    let rust_orphans = rust_orphans.unwrap();
    assert!(
        !rust_orphans.orphaned_files.is_empty(),
        "Integration test with method not matching any scenario tag should be reported"
    );

    Ok(())
}

#[test]
fn orphan_integration_test_without_matching_shared_feature_is_ignored() -> Result<()> {
    let workspace = TestWorkspace::new()?;

    // No feature file — this integration test is language-specific and needs no definition
    let integ_path = workspace
        .workspace_root
        .join("sf_core/tests/integration/auth");
    fs::create_dir_all(&integ_path)?;
    fs::write(
        integ_path.join("private_key_auth.rs"),
        r#"
#[test]
fn test_private_key_auth() {
    // When I use a private key
    let result = auth_with_key();
    // Then it succeeds
    assert!(result.is_ok());
}
"#,
    )?;

    let validator = workspace.get_validator()?;
    let orphan_results = validator.find_orphaned_tests()?;

    // No shared feature for this file — should be completely ignored
    let has_rust_orphans = orphan_results.iter().any(|o| {
        o.language == tests_format_validator::Language::Rust && !o.orphaned_files.is_empty()
    });
    assert!(
        !has_rust_orphans,
        "Integration test with no matching shared feature should not be reported as orphaned"
    );

    Ok(())
}

#[test]
fn gherkin_structure_nodejs_test_missing_then_is_flagged() -> Result<()> {
    let workspace = TestWorkspace::new()?;
    workspace.create_feature_file(
        "authentication",
        "external_browser",
        r#"@nodejs
Feature: External Browser

  @nodejs_e2e
  Scenario: should authenticate with external browser
    Given External browser authentication is configured
    When Trying to Connect
    Then Login is successful
"#,
    )?;
    let test_dir = workspace
        .workspace_root
        .join("nodejs/tests/e2e/authentication");
    fs::create_dir_all(&test_dir)?;
    fs::write(
        test_dir.join("external-browser.test.ts"),
        r#"
it('should authenticate with external browser', async () => {
  // Given External browser authentication is configured
  const connection = createConnection();
  // When Trying to Connect
  await connection.connectAsync();
});
"#,
    )?;

    let violations = workspace
        .get_validator()?
        .validate_gherkin_step_structure()?;

    assert_eq!(violations.len(), 1);
    assert_eq!(
        violations[0].violations[0].method_name,
        "should authenticate with external browser"
    );
    assert_eq!(violations[0].violations[0].missing_keywords, vec!["Then"]);
    Ok(())
}

#[test]
fn gherkin_structure_nodejs_unmapped_methods_in_mapped_file_are_skipped() -> Result<()> {
    let workspace = TestWorkspace::new()?;
    workspace.create_feature_file(
        "types",
        "boolean",
        r#"@nodejs
Feature: BOOLEAN type support

  @nodejs_e2e
  Scenario: should select boolean literals
    Given Snowflake client is logged in
    When Query "SELECT TRUE::BOOLEAN" is executed
    Then Result should contain TRUE
"#,
    )?;
    let test_dir = workspace
        .workspace_root
        .join("nodejs/tests/e2e/query/data-types");
    fs::create_dir_all(&test_dir)?;
    fs::write(
        test_dir.join("boolean.test.ts"),
        r#"
it('should select boolean literals', async () => {
  // Given Snowflake client is logged in
  // When Query "SELECT TRUE::BOOLEAN" is executed
  await executeAsync(connection, 'SELECT TRUE::BOOLEAN');
  // Then Result should contain TRUE
  expect(true).toBe(true);
});

it('should render booleans as upper-case strings', async () => {
  expect(true).toBe(true);
});
"#,
    )?;

    let violations = workspace
        .get_validator()?
        .validate_gherkin_step_structure()?;
    assert!(
        violations.is_empty(),
        "Driver-specific methods colocated with Gherkin coverage should not be When/Then-checked: {:?}",
        violations
    );

    let orphan_results = workspace.get_validator()?.find_orphaned_tests()?;
    let has_javascript_orphans = orphan_results.iter().any(|result| {
        result.language == tests_format_validator::Language::JavaScript
            && !result.orphaned_files.is_empty()
    });
    assert!(
        !has_javascript_orphans,
        "Driver-specific methods colocated with Gherkin coverage should not be reported as orphans"
    );
    Ok(())
}

#[test]
fn orphan_nodejs_unmapped_method_is_not_reported() -> Result<()> {
    let workspace = TestWorkspace::new()?;
    workspace.create_feature_file(
        "authentication",
        "external_browser",
        r#"@nodejs
Feature: External Browser

  @nodejs_e2e
  Scenario: should authenticate with external browser
    Given External browser authentication is configured
    When Trying to Connect
    Then Login is successful
"#,
    )?;
    let test_dir = workspace
        .workspace_root
        .join("nodejs/tests/e2e/authentication");
    fs::create_dir_all(&test_dir)?;
    fs::write(
        test_dir.join("external-browser.test.ts"),
        "it('unmapped browser test', () => {});\n",
    )?;

    let orphan_results = workspace.get_validator()?.find_orphaned_tests()?;
    let has_javascript_orphans = orphan_results.iter().any(|result| {
        result.language == tests_format_validator::Language::JavaScript
            && !result.orphaned_files.is_empty()
    });
    assert!(
        !has_javascript_orphans,
        "Unmapped Node methods in a Gherkin-mapped file should not be reported as orphans"
    );
    Ok(())
}

#[test]
fn gherkin_structure_nodejs_e2e_without_nodejs_tags_is_skipped() -> Result<()> {
    let workspace = TestWorkspace::new()?;
    workspace.create_feature_file(
        "pooling",
        "connection_pool",
        r#"@jdbc
Feature: Connection pooling

  @jdbc_e2e
  Scenario: should borrow logical connection
    Given Snowflake connection pool data source is configured
    When A logical connection is borrowed and closed
    Then A new logical connection can run queries
"#,
    )?;
    let test_dir = workspace.workspace_root.join("nodejs/tests/e2e");
    fs::create_dir_all(&test_dir)?;
    fs::write(
        test_dir.join("connection-pool.test.ts"),
        "it('creates a pool', () => {});\n",
    )?;

    let violations = workspace
        .get_validator()?
        .validate_gherkin_step_structure()?;
    assert!(
        violations.is_empty(),
        "Node e2e files that only share a stem with a non-Node feature should not be When/Then-checked: {:?}",
        violations
    );

    let orphan_results = workspace.get_validator()?.find_orphaned_tests()?;
    let has_javascript_orphans = orphan_results.iter().any(|result| {
        result.language == tests_format_validator::Language::JavaScript
            && !result.orphaned_files.is_empty()
    });
    assert!(
        !has_javascript_orphans,
        "Node e2e files that only share a stem with a non-Node feature should not be orphan-checked"
    );
    Ok(())
}

#[test]
fn gherkin_structure_nodejs_int_todo_in_e2e_dir_is_skipped() -> Result<()> {
    let workspace = TestWorkspace::new()?;
    workspace.create_feature_file(
        "authentication",
        "external_browser",
        r#"@nodejs
Feature: External Browser

  @nodejs_int
  Scenario: should fail with timeout when no browser callback arrives
    Given Wiremock returns a response
    When Trying to Connect
    Then Connection fails
"#,
    )?;
    let test_dir = workspace
        .workspace_root
        .join("nodejs/tests/e2e/authentication");
    fs::create_dir_all(&test_dir)?;
    fs::write(
        test_dir.join("external-browser.test.ts"),
        "it.todo('should fail with timeout when no browser callback arrives');\n",
    )?;

    let violations = workspace
        .get_validator()?
        .validate_gherkin_step_structure()?;
    assert!(
        violations.is_empty(),
        "Pending Node methods colocated in e2e for @nodejs_int scenarios should not be When/Then-checked: {:?}",
        violations
    );
    Ok(())
}

// ===== Helper Structs and Test Data =====

/// Helper to create a temporary workspace with features and test files
struct TestWorkspace {
    _temp_dir: TempDir,
    workspace_root: PathBuf,
    features_dir: PathBuf,
}

impl TestWorkspace {
    fn new() -> Result<Self> {
        let temp_dir = TempDir::new()?;
        let workspace_root = temp_dir.path().to_path_buf();
        let features_dir = workspace_root.join("tests/definitions");

        // Create directory structure
        fs::create_dir_all(&features_dir)?;
        fs::create_dir_all(workspace_root.join("sf_core/tests/e2e/auth"))?;
        fs::create_dir_all(workspace_root.join("sf_core/tests/e2e/query"))?;
        fs::create_dir_all(workspace_root.join("jdbc/src/test/java/e2e/auth"))?;
        fs::create_dir_all(workspace_root.join("jdbc/src/test/java/e2e/query"))?;
        fs::create_dir_all(workspace_root.join("odbc_tests/tests/e2e/auth"))?;
        fs::create_dir_all(workspace_root.join("odbc_tests/tests/e2e/query"))?;
        fs::create_dir_all(workspace_root.join("python/tests/e2e/auth"))?;
        fs::create_dir_all(workspace_root.join("python/tests/e2e/query"))?;

        // Create BehaviorDifferences.yaml file for tests
        let breaking_change_file = workspace_root.join("odbc_tests/BehaviorDifferences.yaml");
        fs::write(
            breaking_change_file,
            Self::create_test_breaking_change_descriptions(),
        )?;

        Ok(Self {
            _temp_dir: temp_dir,
            workspace_root,
            features_dir,
        })
    }

    fn create_feature_file(&self, subdir: &str, name: &str, content: &str) -> Result<()> {
        // Features must be under a valid prefix (shared/, core/, python/, etc.)
        // Use "shared/" for cross-language test features
        self.create_feature_file_in_folder("shared", subdir, name, content)
    }

    /// Create a feature file in a specific top-level folder (shared/, core/, python/, etc.)
    fn create_feature_file_in_folder(
        &self,
        folder: &str,
        subdir: &str,
        name: &str,
        content: &str,
    ) -> Result<()> {
        let feature_dir = self.features_dir.join(folder).join(subdir);
        fs::create_dir_all(&feature_dir)?;
        let feature_path = feature_dir.join(format!("{}.feature", name));
        fs::write(feature_path, content)?;
        Ok(())
    }

    fn create_rust_test(&self, subdir: &str, name: &str, content: &str) -> Result<()> {
        let test_path = self
            .workspace_root
            .join("sf_core/tests/e2e")
            .join(subdir)
            .join(format!("{}.rs", name));
        fs::write(test_path, content)?;
        Ok(())
    }

    fn create_java_test(&self, subdir: &str, name: &str, content: &str) -> Result<()> {
        let test_path = self
            .workspace_root
            .join("jdbc/src/test/java/net/snowflake/jdbc/integration")
            .join(subdir)
            .join(format!("{}Test.java", name));
        fs::create_dir_all(test_path.parent().unwrap())?;
        fs::write(test_path, content)?;
        Ok(())
    }

    fn create_cpp_test(&self, subdir: &str, name: &str, content: &str) -> Result<()> {
        let test_path = self
            .workspace_root
            .join("odbc_tests/tests/e2e")
            .join(subdir)
            .join(format!("{}.cpp", name));
        fs::write(test_path, content)?;
        Ok(())
    }

    fn create_python_test(&self, subdir: &str, name: &str, content: &str) -> Result<()> {
        let test_path = self
            .workspace_root
            .join("python/tests/e2e")
            .join(subdir)
            .join(format!("test_{name}.py"));
        fs::create_dir_all(test_path.parent().unwrap())?;
        fs::write(test_path, content)?;
        Ok(())
    }

    fn create_dotnet_test(&self, project: &str, name: &str, content: &str) -> Result<()> {
        let test_path = self
            .workspace_root
            .join("dotnet/tests")
            .join(project)
            .join(format!("{name}Test.cs"));
        fs::create_dir_all(test_path.parent().unwrap())?;
        fs::write(test_path, content)?;
        Ok(())
    }

    fn create_bd_yaml(&self, lang_dir: &str, content: &str) -> Result<()> {
        let bd_path = self
            .workspace_root
            .join(lang_dir)
            .join("BehaviorDifferences.yaml");
        fs::create_dir_all(bd_path.parent().unwrap())?;
        fs::write(bd_path, content)?;
        Ok(())
    }

    fn create_cpp_common_file(&self, name: &str, content: &str) -> Result<()> {
        let common_dir = self.workspace_root.join("odbc_tests/common/src");
        fs::create_dir_all(&common_dir)?;
        let file_path = common_dir.join(format!("{}.cpp", name));
        fs::write(file_path, content)?;

        // Also create the header file
        let header_dir = self.workspace_root.join("odbc_tests/common/include");
        fs::create_dir_all(&header_dir)?;
        let header_path = header_dir.join(format!("{}.hpp", name));
        let header_content = format!(
            "#pragma once\n\nvoid validate_breaking_change_successful_authentication();\nvoid validate_nested_authentication();\n"
        );
        fs::write(header_path, header_content)?;
        Ok(())
    }

    fn get_validator(&self) -> Result<GherkinValidator> {
        GherkinValidator::new(self.workspace_root.clone(), self.features_dir.clone())
    }

    fn create_test_breaking_change_descriptions() -> &'static str {
        r#"behavior_differences:
  1:
    name: "Simple authentication Breaking Change for testing basic Breaking Change detection"
  
  2:
    name: "Cross-file Breaking Change for testing helper method detection"
  
  3:
    name: "Additional cross-file Breaking Change for comprehensive testing"
  
  4:
    name: "Nested helper method Breaking Change for testing deep call chains"
  
  5:
    name: "Mixed scenario Breaking Change for testing annotation filtering"
  
  6:
    name: "Non-Breaking Change scenario test (should not be found)"
  
  7:
    name: "Line number accuracy Breaking Change for testing precise location tracking"
  
  8:
    name: "First multiple Breaking Change for testing multiple Breaking Changes in single method"
  
  9:
    name: "Second multiple Breaking Change for testing multiple Breaking Changes in single method"
  
  10:
    name: "Third multiple Breaking Change for testing multiple Breaking Changes in single method"
  
  11:
    name: "Numeric conversion returns 22003 instead of SQL_SUCCESS"
  
  15:
    name: "Float buffer truncation returns 01004 instead of SQL_ERROR"
  
  20:
    name: "Interval leading field precision enforcement"
"#
    }
}

/// Test implementations for different scenarios
struct TestImplementations;

impl TestImplementations {
    fn create_complete_login_feature() -> &'static str {
        r#"@core @jdbc @odbc
Feature: User Login

  @core_e2e @jdbc_int @odbc_e2e
  Scenario: Successful login with valid credentials
    Given I have valid credentials
    When I attempt to login
    Then login should succeed
    And I should have access to the system
"#
    }

    fn create_complete_rust_login_test() -> &'static str {
        r#"
#[test]
fn successful_login_with_valid_credentials() {
    // Given I have valid credentials
    let credentials = setup_valid_credentials();

    // When I attempt to login
    let result = attempt_login(&credentials);

    // Then login should succeed
    assert!(result.is_ok());

    // And I should have access to the system
    assert!(has_system_access(&result.unwrap()));
}
"#
    }

    fn create_complete_jdbc_login_test() -> &'static str {
        r#"
import org.junit.Test;
import static org.junit.Assert.*;

public class LoginTest {
    @Test
    public void successfulLoginWithValidCredentials() throws Exception {
        // Given I have valid credentials
        Credentials credentials = setupValidCredentials();

        // When I attempt to login
        LoginResult result = attemptLogin(credentials);

        // Then login should succeed
        assertTrue("Login should succeed", result.isSuccess());

        // And I should have access to the system
        assertTrue("Should have system access", result.hasSystemAccess());
    }
}
"#
    }

    fn create_complete_odbc_login_test() -> &'static str {
        r#"
#include <catch2/catch.hpp>

TEST_CASE("Successful login with valid credentials") {
    // Given I have valid credentials
    auto credentials = setup_valid_credentials();

    // When I attempt to login
    auto result = attempt_login(credentials);

    // Then login should succeed
    REQUIRE(result.is_success());

    // And I should have access to the system
    REQUIRE(has_system_access(result));
}
"#
    }

    fn create_missing_file_feature() -> &'static str {
        r#"@core @jdbc
Feature: Missing File Test

  @core_e2e @jdbc_int
  Scenario: Test missing file scenario
    Given I have test data
    When I perform an action
    Then I should get expected result
"#
    }

    fn create_missing_function_feature() -> &'static str {
        r#"@core @jdbc
Feature: Missing Function Test

  @core_e2e @jdbc_int  
  Scenario: Test missing function scenario
    Given I have test setup
    When I execute the function
    Then I should see the result
"#
    }

    fn create_rust_test_with_wrong_function_name() -> &'static str {
        r#"
#[test]
fn wrong_function_name() {
    // Given I have test setup
    let setup = create_test_setup();

    // When I execute the function
    let result = execute_function(&setup);

    // Then I should see the result
    assert!(result.is_ok());
}
"#
    }

    fn create_jdbc_test_with_wrong_function_name() -> &'static str {
        r#"
import org.junit.Test;
import static org.junit.Assert.*;

public class MissingFunctionTest {
    @Test
    public void wrongFunctionName() throws Exception {
        // Given I have test setup
        TestSetup setup = createTestSetup();

        // When I execute the function
        Result result = executeFunction(setup);

        // Then I should see the result
        assertTrue("Should see result", result.isSuccess());
    }
}
"#
    }

    fn create_missing_step_feature() -> &'static str {
        r#"@core @jdbc
Feature: Missing Step Test

  @core_e2e @jdbc_int
  Scenario: Test missing step scenario
    Given I have valid credentials
    When I attempt to login
    Then login should succeed
    And user session should be created
"#
    }

    fn create_rust_test_with_missing_step() -> &'static str {
        r#"
#[test]
fn test_missing_step_scenario() {
    // Given I have valid credentials
    let credentials = setup_valid_credentials();

    // When I attempt to login
    let result = attempt_login(&credentials);

    // Then login should succeed
    assert!(result.is_ok());
    
    // Missing: And user session should be created
}
"#
    }

    fn create_jdbc_test_with_missing_step() -> &'static str {
        r#"
import org.junit.Test;
import static org.junit.Assert.*;

public class MissingStepTest {
    @Test
    public void testMissingStepScenario() throws Exception {
        // Given I have valid credentials
        Credentials credentials = setupValidCredentials();

        // When I attempt to login
        LoginResult result = attemptLogin(credentials);

        // Then login should succeed
        assertTrue("Login should succeed", result.isSuccess());
        
        // Missing: And user session should be created
    }
}
"#
    }

    fn create_mixed_scenarios_feature() -> &'static str {
        r#"@core @jdbc
Feature: Mixed Scenarios Test

  @core_e2e @jdbc_int
  Scenario: Complete scenario
    Given I have order data
    When I fetch orders
    Then I should get order list

  @core_e2e @jdbc_int
  Scenario: Incomplete scenario
    Given I have order data
    When I fetch orders
    Then I should get order list
    And orders should be sorted by date
"#
    }

    fn create_rust_mixed_scenarios_test() -> &'static str {
        r#"
#[test]
fn complete_scenario() {
    // Given I have order data
    let order_data = setup_order_data();

    // When I fetch orders
    let orders = fetch_orders(&order_data);

    // Then I should get order list
    assert!(!orders.is_empty());
}

#[test]
fn incomplete_scenario() {
    // Given I have order data
    let order_data = setup_order_data();

    // When I fetch orders
    let orders = fetch_orders(&order_data);

    // Then I should get order list
    assert!(!orders.is_empty());
    
    // Missing: And orders should be sorted by date
}
"#
    }

    fn create_jdbc_mixed_scenarios_test() -> &'static str {
        r#"
import org.junit.Test;
import static org.junit.Assert.*;

public class MixedTest {
    @Test
    public void completeScenario() throws Exception {
        // Given I have order data
        OrderData orderData = setupOrderData();

        // When I fetch orders
        List<Order> orders = fetchOrders(orderData);

        // Then I should get order list
        assertFalse("Should get order list", orders.isEmpty());
    }

    @Test
    public void incompleteScenario() throws Exception {
        // Given I have order data
        OrderData orderData = setupOrderData();

        // When I fetch orders
        List<Order> orders = fetchOrders(orderData);

        // Then I should get order list
        assertFalse("Should get order list", orders.isEmpty());
        
        // Missing: And orders should be sorted by date
    }
}
"#
    }

    fn create_rust_test_with_orphaned_method() -> &'static str {
        r#"
#[test]
fn successful_login_with_valid_credentials() {
    // Given I have valid credentials
    let credentials = setup_valid_credentials();

    // When I attempt to login
    let result = attempt_login(&credentials);

    // Then login should succeed
    assert!(result.is_ok());

    // And I should have access to the system
    assert!(has_system_access(&result.unwrap()));
}

#[test]
fn orphaned_test_method() {
    // This method doesn't correspond to any scenario
    let data = setup_test_data();
    assert!(data.is_valid());
}
"#
    }

    fn create_orphaned_rust_test() -> &'static str {
        r#"
#[test]
fn orphaned_test_function() {
    // This entire file doesn't match any feature
    let result = perform_orphaned_test();
    assert!(result.is_ok());
}
"#
    }

    fn create_nested_blocks_feature() -> &'static str {
        r#"@core @jdbc
Feature: Nested Blocks Test

  @core_e2e @jdbc_int @odbc_e2e
  Scenario: Test with nested control structures
    Given I have test data
    When I process data with nested logic
    Then results should be correct
    And cleanup should be completed
"#
    }

    fn create_java_test_with_nested_blocks() -> &'static str {
        r#"
import org.junit.Test;
import static org.junit.Assert.*;

public class NestedBlocksTest {
    @Test
    public void testWithNestedControlStructures() throws Exception {
        // Given I have test data
        TestData data = setupTestData();

        // When I process data with nested logic
        if (data.isValid()) {
            for (int i = 0; i < data.getCount(); i++) {
                if (data.getItem(i) != null) {
                    processItem(data.getItem(i));
                }
            }
        }
        Result result = getProcessingResult();

        // Then results should be correct
        assertTrue("Results should be correct", result.isSuccess());

        // And cleanup should be completed
        try {
            cleanup();
        } finally {
            verifyCleanup();
        }
    }
}
"#
    }

    fn create_rust_test_with_nested_blocks() -> &'static str {
        r#"
#[test]
fn test_with_nested_control_structures() {
    // Given I have test data
    let data = setup_test_data();

    // When I process data with nested logic
    let result = if data.is_valid() {
        let mut processed = Vec::new();
        for item in data.items() {
            if let Some(valid_item) = item.validate() {
                processed.push(process_item(valid_item));
            }
        }
        ProcessingResult::new(processed)
    } else {
        ProcessingResult::empty()
    };

    // Then results should be correct
    assert!(result.is_success());

    // And cleanup should be completed
    match cleanup() {
        Ok(_) => verify_cleanup(),
        Err(e) => panic!("Cleanup failed: {e}"),
    }
}
"#
    }

    fn create_cpp_test_with_nested_blocks() -> &'static str {
        r#"
#include <catch2/catch.hpp>

TEST_CASE("Test with nested control structures") {
    // Given I have test data
    auto data = setup_test_data();

    // When I process data with nested logic
    if (data.is_valid()) {
        for (int i = 0; i < data.get_count(); i++) {
            if (data.get_item(i) != nullptr) {
                process_item(data.get_item(i));
            }
        }
    }
    auto result = get_processing_result();

    // Then results should be correct
    REQUIRE(result.is_success());

    // And cleanup should be completed
    try {
        cleanup();
    } catch (...) {
        FAIL("Cleanup should not throw");
    }
    verify_cleanup();
}
"#
    }

    fn create_string_braces_feature() -> &'static str {
        r#"@core @jdbc
Feature: String Braces Test

  @core_e2e @jdbc_int
  Scenario: Test with braces in strings
    Given I have JSON data with braces
    When I process strings containing braces
    Then parsing should ignore string braces
"#
    }

    fn create_java_test_with_string_braces() -> &'static str {
        r#"
import org.junit.Test;
import static org.junit.Assert.*;

public class StringBracesTest {
    @Test
    public void testWithBracesInStrings() throws Exception {
        // Given I have JSON data with braces
        String json = "{\"key\": \"value\", \"nested\": {\"inner\": \"data\"}}";
        String template = "Expected format: { data: [...] }";
        
        // When I process strings containing braces
        String query = "SELECT * FROM table WHERE json_data = '" + json + "'";
        String message = "Failed to process: { error: 'invalid format' }";
        Result result = processStrings(json, template, query, message);

        // Then parsing should ignore string braces
        assertTrue("Should parse correctly", result.isSuccess());
    }
}
"#
    }

    fn create_rust_test_with_string_braces() -> &'static str {
        r##"
#[test]
fn test_with_braces_in_strings() {
    // Given I have JSON data with braces
    let json = r#"{"key": "value", "nested": {"inner": "data"}}"#;
    let template = "Expected format: { data: [...] }";
    
    // When I process strings containing braces
    let query = format!("SELECT * FROM table WHERE json_data = '{}'", json);
    let message = "Failed to process: { error: 'invalid format' }";
    let result = process_strings(&json, &template, &query, &message);

    // Then parsing should ignore string braces
    assert!(result.is_success());
}
"##
    }

    // ===== Breaking Change Test Data =====

    fn create_simple_breaking_change_feature() -> &'static str {
        r#"@core @jdbc
Feature: Simple Breaking Change Test

  @odbc
  Scenario: should authenticate using private key
    Given I have a private key file
    When I attempt to authenticate
    Then authentication should succeed
"#
    }

    fn create_cpp_test_with_simple_breaking_change() -> &'static str {
        r#"#include <catch2/catch.hpp>

TEST_CASE("should authenticate using private key") {
    // Given I have a private key file
    auto private_key = setup_private_key();

    // When I attempt to authenticate
    NEW_DRIVER_ONLY("BD#1") {
        auto result = authenticate_with_new_method(private_key);
        REQUIRE(result.is_success());
    }

    OLD_DRIVER_ONLY("BD#1") {
        auto result = authenticate_with_old_method(private_key);
        REQUIRE(result.is_success());
    }

    // Then authentication should succeed
    REQUIRE(authentication_successful());
}
"#
    }

    fn create_cross_file_breaking_change_feature() -> &'static str {
        r#"@core @jdbc
Feature: Cross File Breaking Change Test

  @odbc
  Scenario: should authenticate using private key with helper
    Given I have authentication setup
    When I call helper methods
    Then authentication should be validated
"#
    }

    fn create_cpp_test_with_cross_file_breaking_change() -> &'static str {
        r#"#include <catch2/catch.hpp>
#include "../../../common/include/auth_helpers.hpp"

TEST_CASE("should authenticate using private key with helper") {
    // Given I have authentication setup
    auto auth_setup = create_auth_setup();

    // When I call helper methods
    validate_breaking_change_successful_authentication();

    // Then authentication should be validated
    REQUIRE(auth_setup.is_validated());
}
"#
    }

    fn create_cpp_common_helper_with_breaking_change() -> &'static str {
        r#"#include "auth_helpers.hpp"

void validate_breaking_change_successful_authentication() {
    // BD#2: Successful authentication validation
    OLD_DRIVER_ONLY("BD#2") {
        INFO("Successfully authenticated with private key - old driver behavior");
        // Add any old driver specific validations here
    }

    NEW_DRIVER_ONLY("BD#2") {
        INFO("Successfully authenticated with private key - new driver behavior");
        // Add any new driver specific validations here
    }

    // BD#3: Additional successful authentication validation
    NEW_DRIVER_ONLY("BD#3") {
        INFO("Additional validation for successful authentication");
        // Add any additional validations here
    }
}

void validate_nested_authentication() {
    deep_nested_auth_helper();
}

void deep_nested_auth_helper() {
    NEW_DRIVER_ONLY("BD#4") {
        INFO("Deep nested authentication check");
    }
}
"#
    }

    fn create_nested_breaking_change_feature() -> &'static str {
        r#"@core @jdbc
Feature: Nested Breaking Change Test

  @odbc
  Scenario: should handle nested authentication
    Given I have nested authentication setup
    When I call nested helper methods
    Then deep authentication should work
"#
    }

    fn create_cpp_test_with_nested_breaking_change() -> &'static str {
        r#"#include <catch2/catch.hpp>

TEST_CASE("should handle nested authentication") {
    // Given I have nested authentication setup
    auto setup = create_nested_setup();

    // When I call nested helper methods
    first_level_helper();

    // Then deep authentication should work
    REQUIRE(setup.is_deeply_authenticated());
}

void first_level_helper() {
    second_level_helper();
}

void second_level_helper() {
    third_level_helper();
}

void third_level_helper() {
    NEW_DRIVER_ONLY("BD#4") {
        INFO("Nested Breaking Change validation in third level");
    }
}
"#
    }

    fn create_mixed_breaking_change_feature() -> &'static str {
        r#"@core @jdbc
Feature: Mixed Breaking Change Test

  @odbc
  Scenario: should authenticate with breaking_change annotation
    Given I have authentication data
    When I authenticate
    Then it should succeed with Breaking Change

  @odbc
  Scenario: should authenticate without breaking_change annotation
    Given I have authentication data
    When I authenticate
    Then it should succeed normally
"#
    }

    fn create_cpp_test_with_mixed_breaking_change() -> &'static str {
        r#"#include <catch2/catch.hpp>

TEST_CASE("should authenticate with breaking_change annotation") {
    // Given I have authentication data
    auto auth_data = setup_auth_data();

    // When I authenticate
    NEW_DRIVER_ONLY("BD#5") {
        auto result = authenticate_new_way(auth_data);
        REQUIRE(result.is_success());
    }

    // Then it should succeed with Breaking Change
    REQUIRE(authentication_with_breaking_change_succeeded());
}

TEST_CASE("should authenticate without breaking_change annotation") {
    // Given I have authentication data
    auto auth_data = setup_auth_data();

    // When I authenticate
    NEW_DRIVER_ONLY("BD#6") {
        // This Breaking Change should now be found since scenario has @odbc
        auto result = authenticate_normally(auth_data);
        REQUIRE(result.is_success());
    }

    // Then it should succeed normally
    REQUIRE(normal_authentication_succeeded());
}
"#
    }

    fn create_line_numbers_breaking_change_feature() -> &'static str {
        r#"@core @jdbc
Feature: Line Numbers Breaking Change Test

  @odbc
  Scenario: should test specific line numbers
    Given I have line number test setup
    When I check specific lines
    Then line numbers should be accurate
"#
    }

    fn create_cpp_test_with_specific_line_numbers() -> &'static str {
        r#"#include <catch2/catch.hpp>

TEST_CASE("should test specific line numbers") {
    // Given I have line number test setup
    auto setup = create_line_test_setup();
    
    NEW_DRIVER_ONLY("BD#7") {
        INFO("This NEW_DRIVER_ONLY should be at line 8");
        REQUIRE(setup.is_valid());
    }
    
    OLD_DRIVER_ONLY("BD#7") {
        INFO("This OLD_DRIVER_ONLY should be at line 13");
        REQUIRE(setup.is_valid_old_way());
    }
    
    // Then line numbers should be accurate
    REQUIRE(line_numbers_are_correct());
}
"#
    }

    fn create_skip_annotation_feature() -> &'static str {
        r#"@core @jdbc
Feature: Skip Annotation Test

  @odbc
  Scenario: should handle numeric conversion correctly
    Given I have a numeric column
    When I fetch with small buffer
    Then correct error is returned

  @odbc
  Scenario: should handle float buffer truncation
    Given I have a float column
    When I fetch with small char buffer
    Then truncation warning is returned

  @odbc
  Scenario: should handle interval precision
    Given I have a number column
    When I convert to interval type
    Then interval precision is enforced
"#
    }

    fn create_cpp_test_with_skip_annotations() -> &'static str {
        r#"#include <catch2/catch.hpp>

TEST_CASE("should handle numeric conversion correctly") {
    // Given I have a numeric column
    auto stmt = setup_numeric_column();

    // When I fetch with small buffer
    SKIP_OLD_DRIVER("BD#11", "Old driver returns SQL_SUCCESS instead of 22003");
    auto ret = fetch_with_small_buffer(stmt);

    // Then correct error is returned
    CHECK(ret == SQL_ERROR);
}

TEST_CASE("should handle float buffer truncation") {
    // Given I have a float column
    auto stmt = setup_float_column();

    // When I fetch with small char buffer
    SKIP_OLD_DRIVER(
        "BD#15",
        "Old driver returns SQL_ERROR instead of SQL_SUCCESS_WITH_INFO");
    auto ret = fetch_float_small_buffer(stmt);

    // Then truncation warning is returned
    CHECK(ret == SQL_SUCCESS_WITH_INFO);
}

TEST_CASE("should handle interval precision") {
    // Given I have a number column
    auto stmt = setup_number_column();

    // When I convert to interval type
    SKIP_NEW_DRIVER("BD#20", "New driver enforces interval leading precision");
    auto ret = convert_to_interval(stmt, 999);

    // Then interval precision is enforced
    CHECK(ret == SQL_SUCCESS);
}
"#
    }

    fn create_multiple_breaking_changes_feature() -> &'static str {
        r#"@core @jdbc
Feature: Multiple Breaking Changes Test

  @odbc
  Scenario: should handle multiple authentication methods
    Given I have multiple authentication options
    When I test each method
    Then all methods should work with their respective Breaking Changes
"#
    }

    fn create_cpp_test_with_multiple_breaking_changes() -> &'static str {
        r#"#include <catch2/catch.hpp>

TEST_CASE("should handle multiple authentication methods") {
    // Given I have multiple authentication options
    auto auth_options = setup_multiple_auth_options();

    // When I test each method
    NEW_DRIVER_ONLY("BD#8") {
        auto result1 = test_first_method(auth_options);
        REQUIRE(result1.is_success());
    }

    NEW_DRIVER_ONLY("BD#9") {
        auto result2 = test_second_method(auth_options);
        REQUIRE(result2.is_success());
    }

    OLD_DRIVER_ONLY("BD#10") {
        auto result3 = test_third_method_old_way(auth_options);
        REQUIRE(result3.is_success());
    }

    // Then all methods should work with their respective Breaking Changes
    REQUIRE(all_authentication_methods_work());
}
"#
    }
}
