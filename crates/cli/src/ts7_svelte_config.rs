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

/// The configs of the projects whose tsconfigs are in `directories`,
/// in the same order. `explicit` is `--config` with the directory it
/// applies below. `None` when Node can't run the loader, so the caller
/// keeps its static reading.
pub(crate) fn load(
    directories: &[PathBuf],
    explicit: Option<(&Path, &Path)>,
) -> Option<Vec<ProjectConfig>> {
    let input = serde_json::json!({
        "directories": directories,
        "explicit": explicit.map(|(config, root)| serde_json::json!({
            "configPath": config,
            "rootDirectory": root,
        })),
    });
    let cwd = directories.first()?;
    let mut child = std::process::Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(format!(
            "{}{LOADER_TAIL}",
            svn_svelte_compiler::LOAD_CONFIG_JS
        ))
        .arg(input.to_string())
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    // Drain stdout on its own thread so a config that prints a lot can't
    // block on a full pipe while we wait.
    let mut pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut pipe, &mut text);
        text
    });
    // A config that never settles (a server started at import time)
    // must not hang the check.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let stdout = reader.join().ok()?;
    // A config may print too; the result is the line with the marker.
    let line = stdout
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix(RESULT_MARKER))?;
    let results: Vec<serde_json::Value> = serde_json::from_str(line).ok()?;
    if results.len() != directories.len() {
        return None;
    }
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

/// Starts the line with the loader's result.
const RESULT_MARKER: &str = "\u{1}svn-svelte-config:";

/// `@sveltejs/load-config` 0.2 (`loadConfig(dir, { traverse: false })`)
/// under the language server's `ConfigLoader.loadConfigForDirectory`,
/// for each directory of `input.directories`.
/// What follows the shared loader ([`svn_svelte_compiler::LOAD_CONFIG_JS`]).
const LOADER_TAIL: &str = r#"
function encode(value, depth) {
    if (value === undefined) return { $: 'undefined' };
    if (value === null || typeof value === 'boolean' || typeof value === 'string') return value;
    if (typeof value === 'number') return Number.isFinite(value) ? value : { $: 'unknown' };
    if (typeof value === 'function') return { $: 'function' };
    if (Array.isArray(value)) return { $: 'array' };
    if (typeof value === 'object' && depth < 8) {
        return { $: 'object', entries: Object.entries(value).map(([k, v]) => [k, encode(v, depth + 1)]) };
    }
    return { $: 'unknown' };
}

const results = [];
for (const directory of input.directories) {
    results.push(await loadConfigForDirectory(directory));
}
process.stdout.write('\n\u0001svn-svelte-config:' + JSON.stringify(results) + '\n', () => process.exit(0));
"#;
