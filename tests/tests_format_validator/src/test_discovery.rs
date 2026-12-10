use crate::utils::{to_pascal_case, to_snake_case};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Language {
    Rust,
    Odbc,
    Jdbc,
    Python,
    Dotnet,
    JavaScript,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TestLevel {
    E2E,
    Integration,
}

impl std::fmt::Display for Language {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Language::Rust => write!(f, "Rust"),
            Language::Odbc => write!(f, "Odbc"),
            Language::Jdbc => write!(f, "Jdbc"),
            Language::Python => write!(f, "Python"),
            Language::Dotnet => write!(f, "Dotnet"),
            Language::JavaScript => write!(f, "JavaScript"),
        }
    }
}

impl std::fmt::Display for TestLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TestLevel::E2E => write!(f, "e2e"),
            TestLevel::Integration => write!(f, "integration"),
        }
    }
}

pub struct TestDiscovery {
    workspace_root: PathBuf,
}

impl TestDiscovery {
    pub fn new(workspace_root: PathBuf) -> Self {
        Self { workspace_root }
    }

    /// Map scenario tags to target languages
    /// Only processes scenario-level tags, ignoring *_not_needed tags
    pub fn get_target_languages(tags: &[String]) -> Vec<Language> {
        let mut languages = Vec::new();

        for tag in tags {
            match tag.as_str() {
                "core" | "core_e2e" | "core_int" => languages.push(Language::Rust),
                "odbc" | "odbc_e2e" | "odbc_int" => languages.push(Language::Odbc),
                "jdbc" | "jdbc_e2e" | "jdbc_int" => languages.push(Language::Jdbc),
                "python" | "python_e2e" | "python_int" | "pep249" => {
                    languages.push(Language::Python)
                }
                "dotnet" | "dotnet_e2e" | "dotnet_int" => languages.push(Language::Dotnet),
                "nodejs" | "nodejs_e2e" | "nodejs_int" => languages.push(Language::JavaScript),
                // Note: _not_needed tags are NOT included here - they explicitly exclude tests
                _ => {} // Unknown tag, ignore
            }
        }

        // Remove duplicates
        languages.sort_by_key(|l| format!("{:?}", l));
        languages.dedup();

        languages
    }

    /// Get generic (non-level-specific) language tags from a list of tags
    /// Only matches generic tags like @core, @python, NOT @core_e2e or @python_int
    pub fn get_generic_languages(tags: &[String]) -> Vec<Language> {
        let mut languages = Vec::new();

        for tag in tags {
            match tag.as_str() {
                "core" => languages.push(Language::Rust),
                "odbc" => languages.push(Language::Odbc),
                "jdbc" => languages.push(Language::Jdbc),
                "python" | "pep249" => languages.push(Language::Python),
                "dotnet" => languages.push(Language::Dotnet),
                "nodejs" => languages.push(Language::JavaScript),
                _ => {} // Ignore level-specific tags and unknown tags
            }
        }

        // Remove duplicates
        languages.sort_by_key(|l| format!("{:?}", l));
        languages.dedup();

        languages
    }

    pub fn get_excluded_languages(tags: &[String]) -> Vec<Language> {
        let mut excluded = Vec::new();

        for tag in tags {
            match tag.as_str() {
                "core_not_needed" => excluded.push(Language::Rust),
                "odbc_not_needed" => excluded.push(Language::Odbc),
                "jdbc_not_needed" => excluded.push(Language::Jdbc),
                "python_not_needed" => excluded.push(Language::Python),
                "dotnet_not_needed" => excluded.push(Language::Dotnet),
                "nodejs_not_needed" => excluded.push(Language::JavaScript),
                _ => {}
            }
        }

        excluded.sort_by_key(|l| format!("{:?}", l));
        excluded.dedup();

        excluded
    }

    /// Determine test level (e2e or integration) based on tags
    pub fn get_test_level(tags: &[String]) -> TestLevel {
        for tag in tags {
            if tag.ends_with("_e2e")
                || tag == "core_e2e"
                || tag == "odbc_e2e"
                || tag == "jdbc_e2e"
                || tag == "python_e2e"
                || tag == "dotnet_e2e"
                || tag == "javascript_e2e"
            {
                return TestLevel::E2E;
            }
            if tag.ends_with("_int")
                || tag == "core_int"
                || tag == "odbc_int"
                || tag == "jdbc_int"
                || tag == "python_int"
                || tag == "dotnet_int"
                || tag == "javascript_int"
            {
                return TestLevel::Integration;
            }
        }
        // Default to e2e if no specific level tag found
        TestLevel::E2E
    }

    /// Determine test level for a specific language based on tags
    /// This is language-aware, so it only considers tags for the given language
    pub fn get_test_level_for_language(tags: &[String], language: &Language) -> TestLevel {
        let language_prefix = match language {
            Language::Rust => "core",
            Language::Odbc => "odbc",
            Language::Jdbc => "jdbc",
            Language::Python => "python",
            Language::Dotnet => "dotnet",
            Language::JavaScript => "nodejs",
        };

        // First, check for language-specific level tags
        for tag in tags {
            if tag == &format!("{}_e2e", language_prefix) {
                return TestLevel::E2E;
            }
            if tag == &format!("{}_int", language_prefix) {
                return TestLevel::Integration;
            }
        }

        // If no language-specific tag found, fall back to generic check
        Self::get_test_level(tags)
    }

    /// Find test file for a given feature path and language (includes subdirectory structure)
    pub fn find_test_file_with_path(
        &self,
        feature_path: &Path,
        language: &Language,
    ) -> Option<PathBuf> {
        let feature_name = feature_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown");

        // Extract subdirectory from feature path (e.g., "auth", "query")
        let subdir = self.extract_feature_subdir(feature_path);

        let candidates =
            self.generate_test_file_candidates(feature_name, subdir.as_deref(), language);

        candidates.into_iter().find(|candidate| candidate.exists())
    }

    /// Find test file for a given feature path, language, and test level
    pub fn find_test_file_with_path_and_level(
        &self,
        feature_path: &Path,
        language: &Language,
        test_level: TestLevel,
    ) -> Option<PathBuf> {
        self.test_file_candidates_with_path_and_level(feature_path, language, test_level)
            .into_iter()
            .find(|candidate| candidate.exists())
    }

    /// Every existing test file for a feature, language, and test level, in candidate order.
    /// A language with several test projects (.NET E2E and Wiremock) can split one feature's
    /// scenarios across them.
    pub fn find_all_test_files_with_path_and_level(
        &self,
        feature_path: &Path,
        language: &Language,
        test_level: TestLevel,
    ) -> Vec<PathBuf> {
        self.test_file_candidates_with_path_and_level(feature_path, language, test_level)
            .into_iter()
            .filter(|candidate| candidate.exists())
            .collect()
    }

    fn test_file_candidates_with_path_and_level(
        &self,
        feature_path: &Path,
        language: &Language,
        test_level: TestLevel,
    ) -> Vec<PathBuf> {
        let feature_name = feature_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown");

        // Extract subdirectory from feature path (e.g., "auth", "query")
        let subdir = self.extract_feature_subdir(feature_path);

        self.generate_test_file_candidates_with_level(
            feature_name,
            subdir.as_deref(),
            language,
            test_level,
        )
    }

    /// Extract subdirectory from feature path relative to definitions root
    fn extract_feature_subdir(&self, feature_path: &Path) -> Option<String> {
        // Try to find the definitions directory in the path and extract the subdirectory
        let path_components: Vec<&str> = feature_path
            .components()
            .filter_map(|c| c.as_os_str().to_str())
            .collect();

        // Look for "definitions" in the path and get the next component
        // Skip the organizational directory (shared/) and get the actual test subdirectory
        // (authentication, http, put_get, query, tls, etc.)
        for (i, component) in path_components.iter().enumerate() {
            if *component == "definitions" && i + 1 < path_components.len() {
                let mut idx = i + 1;
                let subdir = path_components[idx];

                // Skip the shared/ organizational directory
                if subdir == "shared" {
                    // If there's another level after the organizational directory, use that
                    if i + 2 < path_components.len() {
                        idx = i + 2;
                    }
                }

                let result_subdir = path_components[idx];
                if result_subdir
                    != feature_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                {
                    return Some(result_subdir.to_string());
                }
            }
        }
        None
    }

    fn generate_test_file_candidates(
        &self,
        feature_name: &str,
        subdir: Option<&str>,
        language: &Language,
    ) -> Vec<PathBuf> {
        let mut candidates = Vec::new();

        // Try both e2e and integration directories
        candidates.extend(self.generate_test_file_candidates_with_level(
            feature_name,
            subdir,
            language,
            TestLevel::E2E,
        ));
        candidates.extend(self.generate_test_file_candidates_with_level(
            feature_name,
            subdir,
            language,
            TestLevel::Integration,
        ));

        candidates
    }

    fn generate_test_file_candidates_with_level(
        &self,
        feature_name: &str,
        subdir: Option<&str>,
        language: &Language,
        test_level: TestLevel,
    ) -> Vec<PathBuf> {
        let snake_name = to_snake_case(feature_name);
        let pascal_name = to_pascal_case(feature_name);

        match language {
            Language::Rust => {
                let test_dir = match test_level {
                    TestLevel::E2E => "e2e",
                    TestLevel::Integration => "integration",
                };

                let base_path = if let Some(subdir) = subdir {
                    self.workspace_root
                        .join(format!("sf_core/tests/{}", test_dir))
                        .join(subdir)
                } else {
                    self.workspace_root
                        .join(format!("sf_core/tests/{}", test_dir))
                };

                vec![
                    // sf_core/tests/[e2e|integration]/[subdir/]feature_name.rs
                    base_path.join(format!("{}.rs", snake_name)),
                    // sf_core/tests/[e2e|integration]/[subdir/]feature_name_tests.rs
                    base_path.join(format!("{}_tests.rs", snake_name)),
                    // sf_core/tests/[e2e|integration]/[subdir/]feature_name_test.rs
                    base_path.join(format!("{}_test.rs", snake_name)),
                ]
            }
            Language::Odbc => {
                let test_dir = match test_level {
                    TestLevel::E2E => "e2e",
                    TestLevel::Integration => "integration",
                };

                let base_path = if let Some(subdir) = subdir {
                    self.workspace_root
                        .join(format!("odbc_tests/tests/{}", test_dir))
                        .join(subdir)
                } else {
                    self.workspace_root
                        .join(format!("odbc_tests/tests/{}", test_dir))
                };

                vec![
                    // odbc_tests/tests/[e2e|integration]/[subdir/]feature_name.cpp
                    base_path.join(format!("{}.cpp", snake_name)),
                    // odbc_tests/tests/[e2e|integration]/[subdir/]feature_name_tests.cpp
                    base_path.join(format!("{}_tests.cpp", snake_name)),
                ]
            }
            Language::Jdbc => {
                let test_dir = match test_level {
                    TestLevel::E2E => "e2e",
                    TestLevel::Integration => "integration",
                };

                let base_path = if let Some(subdir) = subdir {
                    self.workspace_root
                        .join(format!(
                            "jdbc/src/test/java/net/snowflake/jdbc/{}",
                            test_dir
                        ))
                        .join(subdir)
                } else {
                    self.workspace_root.join(format!(
                        "jdbc/src/test/java/net/snowflake/jdbc/{}",
                        test_dir
                    ))
                };

                let simple_base_path = if let Some(subdir) = subdir {
                    self.workspace_root
                        .join(format!("jdbc/src/test/java/{}", test_dir))
                        .join(subdir)
                } else {
                    self.workspace_root
                        .join(format!("jdbc/src/test/java/{}", test_dir))
                };

                vec![
                    // Test workspace paths (for unit tests)
                    simple_base_path.join(format!("{}Test.java", pascal_name)),
                    simple_base_path.join(format!("{}Tests.java", pascal_name)),
                    // jdbc/src/test/java/net/snowflake/jdbc/[e2e|integration]/[subdir/]FeatureNameTest.java
                    base_path.join(format!("{}Test.java", pascal_name)),
                    // jdbc/src/test/java/net/snowflake/jdbc/[e2e|integration]/[subdir/]FeatureNameTests.java
                    base_path.join(format!("{}Tests.java", pascal_name)),
                ]
            }
            Language::Python => {
                let test_dir = match test_level {
                    TestLevel::E2E => "e2e",
                    TestLevel::Integration => "integ", // Python uses "integ" not "integration"
                };

                let base_path = if let Some(subdir) = subdir {
                    self.workspace_root
                        .join(format!("python/tests/{}", test_dir))
                        .join(subdir)
                } else {
                    self.workspace_root
                        .join(format!("python/tests/{}", test_dir))
                };

                vec![
                    // python/tests/[e2e|integ]/[subdir/]test_feature_name.py (pytest convention)
                    base_path.join(format!("test_{}.py", snake_name)),
                    // python/tests/[e2e|integ]/[subdir/]feature_name.py (legacy)
                    base_path.join(format!("{}.py", snake_name)),
                ]
            }
            Language::Dotnet => vec![
                self.workspace_root
                    .join("dotnet/tests/Snowflake.Data.Tests.E2E")
                    .join(format!("{}Test.cs", pascal_name)),
                self.workspace_root
                    .join("dotnet/tests/Snowflake.Data.Tests.Wiremock")
                    .join(format!("{}Test.cs", pascal_name)),
            ],
            Language::JavaScript => {
                // The special cases below share a test file rather than owning one; each mapping
                // was verified scenario-by-scenario, since an unchecked entry reports false
                // coverage. The default derives per-type and flat candidates from the name.
                let e2e_dir = self.workspace_root.join("nodejs/tests/e2e");
                let kebab_name = snake_name.replace('_', "-");
                match snake_name.as_str() {
                    "binary_to_string" => {
                        vec![e2e_dir.join("query/data-types/binary.test.ts")]
                    }
                    _ => {
                        let target = format!("{kebab_name}.test.ts");
                        let mut matches: Vec<PathBuf> = WalkDir::new(&e2e_dir)
                            .into_iter()
                            .filter_map(|entry| entry.ok())
                            .map(|entry| entry.into_path())
                            .filter(|path| {
                                path.file_name().and_then(|name| name.to_str())
                                    == Some(target.as_str())
                            })
                            .collect();
                        matches.sort();
                        matches
                    }
                }
            }
        }
    }
}
