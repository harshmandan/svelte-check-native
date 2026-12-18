//! The Svelte config of each TypeScript project in svelte-check's
//! TypeScript 7 mode, loaded by running it with Node as svelte-check
//! does (`@sveltejs/load-config` behind the language server's
//! `ConfigLoader.loadConfigForDirectory`).
//!
//! A project's config is the first `vite.config.*` with the Svelte
//! plugin, or `svelte.config.*`, inside or above its tsconfig's
//! directory (`--config` instead, for projects below the root
//! tsconfig). A config that fails to load gives each component of the
//! project one error, `Error in svelte.config.js` (or `vite.config`)
//! with Node's error, in place of the compiler's diagnostics.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::svelte_config::{self, ResolvedConfig};

/// One project's Svelte config.
#[derive(Debug, Clone)]
pub(crate) struct ProjectConfig {
    pub resolved: Arc<ResolvedConfig>,
    /// The message of the error each component gets when the config
    /// failed to load.
    pub load_error: Option<String>,
}

/// The configs of projects from what Node found for each one's
/// directory (see `style_preprocess`, which asks Node once for the
/// configs and the style preprocessing together), in the same order.
/// `None` when Node could not be asked for one of them, so the caller
/// keeps its static reading.
pub(crate) fn from_facts(
    facts: &[Option<svn_svelte_compiler::ConfigFacts>],
) -> Option<Vec<ProjectConfig>> {
    let results: Vec<serde_json::Value> = facts
        .iter()
        .map(|facts| {
            let facts = facts.as_ref()?;
            // No config to load: the fallback.
            Some(
                facts
                    .config
                    .clone()
                    .filter(|config| !config.is_null())
                    .unwrap_or_else(|| serde_json::json!({ "fallback": true })),
            )
        })
        .collect::<Option<_>>()?;
    // Projects with the same config file share it, as svelte-check
    // loads each config file once.
    let mut by_file: HashMap<PathBuf, ProjectConfig> = HashMap::new();
    Some(
        results
            .iter()
            .map(|result| {
                let file = result
                    .get("file")
                    .and_then(|f| f.as_str())
                    .map(PathBuf::from)
                    .filter(|_| result.get("fallback").is_none());
                match file {
                    Some(file) => by_file
                        .entry(file.clone())
                        .or_insert_with(|| project_config(&file, result))
                        .clone(),
                    None => ProjectConfig {
                        resolved: Arc::new(fallback()),
                        load_error: None,
                    },
                }
            })
            .collect(),
    )
}

/// What of a project's Svelte config the content mapper's code depends
/// on, as svelte-check's mapper reads it.
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct MapperOptions {
    /// `getAccessors`: `compilerOptions.accessors` when it is set, else
    /// `customElement`, whose components have accessors.
    pub accessors: bool,
    /// `customElement` as a function of the file name: the components
    /// it says yes for.
    #[serde(rename = "customElementFiles")]
    pub custom_element_files: Vec<PathBuf>,
    /// `compilerOptions.namespace` is `foreign`: attribute names keep
    /// their case.
    pub foreign: bool,
}

pub(crate) fn mapper_options(facts: &svn_svelte_compiler::ConfigFacts) -> MapperOptions {
    use svn_lint::OptionValue;
    let Some(config) = &facts.config else {
        return MapperOptions::default();
    };
    if config.get("error").is_some_and(|error| !error.is_null()) {
        return MapperOptions::default();
    }
    let options = config.get("options").map(option_value);
    let entries = match &options {
        Some(OptionValue::Object(entries)) => entries.as_slice(),
        _ => &[],
    };
    let entry = |key: &str| entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v);
    MapperOptions {
        accessors: match (entry("accessors"), entry("customElement")) {
            (Some(OptionValue::Bool(accessors)), _) => *accessors,
            (_, Some(OptionValue::Bool(custom_element))) => *custom_element,
            _ => false,
        },
        custom_element_files: facts.custom_element_files.clone(),
        foreign: matches!(entry("namespace"), Some(OptionValue::Str(namespace)) if namespace == "foreign"),
    }
}

/// What the loader printed for a project whose config is `file`.
fn project_config(file: &Path, result: &serde_json::Value) -> ProjectConfig {
    if let Some(error) = result.get("error").and_then(|e| e.as_str()) {
        let config_file = if result.get("source").and_then(|s| s.as_str()) == Some("vite") {
            "vite.config"
        } else {
            "svelte.config.js"
        };
        return ProjectConfig {
            resolved: Arc::new(fallback()),
            load_error: Some(format!("Error in {config_file}\n\n{error}")),
        };
    }
    ProjectConfig {
        resolved: Arc::new(loaded(file, result)),
        load_error: None,
    }
}

/// Without a config, TypeScript 7 mode's fallback preprocessing leaves
/// TypeScript to Svelte.
fn fallback() -> ResolvedConfig {
    ResolvedConfig::default()
}

/// A config that loaded: the compiler options and `preprocess` it
/// evaluated to, and from a static reading of the file what can't
/// leave Node (the `warningFilter` and what the preprocessor does).
fn loaded(file: &Path, result: &serde_json::Value) -> ResolvedConfig {
    let summary = if svelte_config::is_vite_config_file(file) {
        file.parent()
            .and_then(svelte_config::probe_dir_for_config)
            .map(|(_, summary)| summary)
            .unwrap_or_default()
    } else {
        svelte_config::analyse(file)
    };
    let preprocess = result.get("preprocess").and_then(|p| p.as_bool()) == Some(true);
    // A preprocessor is named in the file, but only one with a script
    // step can have transpiled the TypeScript.
    let script_step = result.get("scriptPreprocessor").and_then(|p| p.as_bool()) != Some(false);
    let options = result.get("options").map(option_value);
    let entries = match &options {
        Some(svn_lint::OptionValue::Object(entries)) => entries.as_slice(),
        _ => &[],
    };
    let entry = |key: &str| entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v);
    let runes = match entry("runes") {
        Some(svn_lint::OptionValue::Bool(b)) => Some(*b),
        _ => None,
    };
    let experimental_async = matches!(
        entry("experimental"),
        Some(svn_lint::OptionValue::Object(experimental))
            if experimental.iter().rev().find(|(k, _)| k == "async").map(|(_, v)| v)
                == Some(&svn_lint::OptionValue::Bool(true))
    );
    let check = svn_lint::check_compile_options(entries);
    ResolvedConfig {
        warning_filter_plan: summary.warning_filter_plan,
        runes,
        experimental_async,
        ts_scripts_transpiled: preprocess && script_step && summary.ts_scripts_transpiled,
        preprocess_configured: preprocess,
        compile_options: (!check.is_empty()).then(|| Arc::new(check)),
    }
}

/// A compile option the loader wrote: JSON for plain values, and
/// `{"$": kind}` for what JSON has no form for.
fn option_value(value: &serde_json::Value) -> svn_lint::OptionValue {
    use svn_lint::OptionValue;
    match value {
        serde_json::Value::Null => OptionValue::Null,
        serde_json::Value::Bool(b) => OptionValue::Bool(*b),
        serde_json::Value::Number(n) => n.as_f64().map_or(OptionValue::Unknown, OptionValue::Num),
        serde_json::Value::String(s) => OptionValue::Str(s.clone()),
        serde_json::Value::Array(_) => OptionValue::Unknown,
        serde_json::Value::Object(map) => match map.get("$").and_then(|k| k.as_str()) {
            Some("function") => OptionValue::Function,
            Some("undefined") => OptionValue::Undefined,
            Some("array") => OptionValue::Array,
            Some("object") => match map.get("entries").and_then(|e| e.as_array()) {
                Some(entries) => OptionValue::Object(
                    entries
                        .iter()
                        .filter_map(|pair| {
                            let key = pair.get(0)?.as_str()?.to_string();
                            Some((key, option_value(pair.get(1)?)))
                        })
                        .collect(),
                ),
                None => OptionValue::Unknown,
            },
            _ => OptionValue::Unknown,
        },
    }
}
