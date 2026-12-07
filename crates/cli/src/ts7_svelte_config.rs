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
        .arg(LOADER)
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
        ts_scripts_transpiled: preprocess && summary.ts_scripts_transpiled,
        preprocess_configured: preprocess,
        preprocess_module: None,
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
const LOADER: &str = r#"
const fs = await import('node:fs');
const path = await import('node:path');
const { pathToFileURL } = await import('node:url');
const { createRequire } = await import('node:module');

const input = JSON.parse(process.argv[1]);
const explicit = input.explicit;
const nodeRequire = createRequire(path.join(process.cwd(), 'svelte-config-loader.cjs'));
const dynamicImport = (url) => import(url);

const VITE_CONFIG_EXTENSIONS = ['js', 'mjs', 'ts', 'cjs', 'mts', 'cts'];
const SVELTE_CONFIG_EXTENSIONS =
    process.features && 'typescript' in process.features && process.features.typescript
        ? ['js', 'cjs', 'mjs', 'ts', 'mts']
        : ['js', 'cjs', 'mjs'];

const normalize = (p) => p.replace(/\\/g, '/');
function inExplicitScope(p) {
    if (!explicit) return false;
    const root = normalize(explicit.rootDirectory);
    const n = normalize(p);
    return n === root || n.startsWith(root + '/');
}
function findConfigInDirectory(dir, basename, extensions) {
    for (const extension of extensions) {
        const configPath = path.join(dir, `${basename}.${extension}`);
        if (fs.existsSync(configPath)) return configPath;
    }
}
const isViteConfigPath = (p) => /[/\\]vite\.config\.(js|mjs|ts|cjs|mts|cts)$/.test(p);
const isLoadedConfig = (r) => !!r && 'config' in r;

// @sveltejs/load-config
const lcCache = new Map();
function lcLoadConfig(dirOrFile) {
    const resolved = path.resolve(dirOrFile);
    const cached = lcCache.get(resolved);
    if (cached) return cached;
    const loading = isFile(resolved) ? loadConfigFromFile(resolved) : loadConfigFromDirectory(resolved);
    lcCache.set(resolved, loading);
    return loading;
}
function isFile(p) {
    try { return fs.statSync(p).isFile(); } catch { return false; }
}
async function loadConfigFromFile(configFilePath) {
    const root = path.dirname(configFilePath);
    if (/^svelte\.config\./.test(path.basename(configFilePath))) {
        return (await loadSvelteConfig(configFilePath)) ?? undefined;
    }
    const viteResult = await loadSvelteConfigFromVite(root, configFilePath);
    if (viteResult !== undefined) return viteResult;
    return loadSvelteConfig(configFilePath);
}
async function loadConfigFromDirectory(dir) {
    const viteConfigPath = findConfigInDirectory(dir, 'vite.config', VITE_CONFIG_EXTENSIONS);
    let viteError;
    if (viteConfigPath) {
        const result = await loadSvelteConfigFromVite(dir, viteConfigPath);
        if (isLoadedConfig(result)) return result;
        if (result?.error) viteError = result;
    }
    const svelteConfigPath = findConfigInDirectory(dir, 'svelte.config', SVELTE_CONFIG_EXTENSIONS);
    if (!svelteConfigPath) return viteError;
    return (await loadSvelteConfig(svelteConfigPath)) ?? viteError;
}
async function loadSvelteConfigFromVite(root, configFilePath) {
    const vite = await tryImportVite(root);
    if (!vite) return undefined;
    const cwd = process.cwd();
    let changeBack = () => {};
    try {
        process.chdir(root);
        changeBack = () => process.chdir(cwd);
    } catch {}
    try {
        const resolved = await vite.resolveConfig(
            { root, configFile: configFilePath, logLevel: 'error' },
            'build'
        );
        const kitOptions = resolved.plugins.find((p) => p.name === 'vite-plugin-sveltekit-setup')
            ?.api?.options;
        if (kitOptions) return { config: kitOptions, configFilePath, configSource: 'vite' };
        const options = resolved.plugins.find((p) => p.name === 'vite-plugin-svelte:config')?.api
            ?.options;
        if (options) return { config: options, configFilePath, configSource: 'vite' };
    } catch (error) {
        return { error, configFilePath, configSource: 'vite' };
    } finally {
        changeBack();
    }
}
async function loadSvelteConfig(configFilePath) {
    try {
        const config = (await dynamicImport(pathToFileURL(configFilePath).href))?.default;
        if (!config) {
            throw new Error(
                'Missing exports in the config. Make sure to include "export default config" or "module.exports = config"'
            );
        }
        return { config, configFilePath, configSource: 'svelte' };
    } catch (error) {
        return { error, configFilePath, configSource: 'svelte' };
    }
}
async function tryImportVite(fromPath) {
    for (const packageName of ['vite', 'vite-plus']) {
        const vite = await tryImportPackage(packageName, fromPath);
        if (vite) return vite;
    }
}
async function tryImportPackage(packageName, fromPath) {
    try {
        const importPath = getPackageImportPath(packageName, fromPath);
        if (importPath) return await dynamicImport(pathToFileURL(importPath).href);
    } catch {}
    try {
        const main = nodeRequire.resolve(packageName, { paths: [fromPath] });
        const prev = process.env.VITE_CJS_IGNORE_WARNING;
        process.env.VITE_CJS_IGNORE_WARNING = 'true';
        const result = await dynamicImport(pathToFileURL(main).href);
        process.env.VITE_CJS_IGNORE_WARNING = prev;
        return result;
    } catch {
        return undefined;
    }
}
function getPackageImportPath(packageName, fromPath) {
    const pkgPath = nodeRequire.resolve(`${packageName}/package.json`, { paths: [fromPath] });
    const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf8'));
    const entry = resolvePackageImportExport(pkg.exports?.['.']);
    if (entry) return path.join(path.dirname(pkgPath), entry);
    const fallback = pkg.module ?? pkg.main;
    return fallback ? path.join(path.dirname(pkgPath), fallback) : undefined;
}
function resolvePackageImportExport(entry) {
    if (typeof entry === 'string') return entry;
    if (!entry || typeof entry !== 'object') return undefined;
    if (typeof entry.import === 'string') return entry.import;
    if (entry.import && typeof entry.import === 'object' && typeof entry.import.default === 'string') {
        return entry.import.default;
    }
    if (typeof entry.default === 'string') return entry.default;
    return undefined;
}

// The language server's ConfigLoader
const configs = new Map();
function searchConfigPathUpwards(p) {
    if (inExplicitScope(p)) return explicit.configPath;
    let currentDir = p;
    let nextDir = path.dirname(p);
    while (currentDir !== nextDir) {
        const configPath =
            findConfigInDirectory(currentDir, 'vite.config', VITE_CONFIG_EXTENSIONS) ??
            findConfigInDirectory(currentDir, 'svelte.config', SVELTE_CONFIG_EXTENSIONS);
        if (configPath) return configPath;
        currentDir = nextDir;
        nextDir = path.dirname(currentDir);
    }
}
function loadAndCacheConfig(configPath, directory) {
    let loading = configs.get(configPath);
    if (!loading) {
        loading = loadConfig(configPath, directory);
        configs.set(configPath, loading);
    }
    return loading;
}
async function loadConfig(configPath, directory) {
    const configDirectory = path.dirname(configPath);
    const isExplicitConfig =
        !!explicit && configPath === explicit.configPath && inExplicitScope(directory);
    const result = await lcLoadConfig(isExplicitConfig ? configPath : configDirectory);
    if (result && 'config' in result) {
        const compilerOptions = result.config.compilerOptions;
        return {
            file: result.configFilePath,
            options: encode(compilerOptions === undefined ? {} : compilerOptions, 0),
            preprocess: !!result.config.preprocess
        };
    }
    const configSource = result?.configSource ?? (isViteConfigPath(configPath) ? 'vite' : 'svelte');
    const loadFailed = result?.error !== undefined;
    const error =
        result?.error ??
        new Error(
            configSource === 'vite'
                ? 'No Svelte configuration found in vite config. Is @sveltejs/vite-plugin-svelte configured?'
                : 'No Svelte configuration found'
        );
    if (!loadFailed && configSource === 'vite' && !isExplicitConfig) {
        const parentDirectory = path.dirname(configDirectory);
        const above = parentDirectory !== configDirectory && searchConfigPathUpwards(parentDirectory);
        if (above) return loadAndCacheConfig(above, directory);
        return { file: configPath, fallback: true };
    }
    return { file: result?.configFilePath ?? configPath, source: configSource, error: '' + error };
}
async function loadConfigForDirectory(directory) {
    const configPath = searchConfigPathUpwards(directory);
    if (!configPath) return { fallback: true };
    try {
        return await loadAndCacheConfig(configPath, directory);
    } catch (error) {
        return { file: configPath, error: '' + error };
    }
}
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
