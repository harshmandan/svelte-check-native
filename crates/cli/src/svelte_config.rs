//! Static analysis of the user's `svelte.config.js` `warningFilter`
//! callback.
//!
//! Upstream ships `warningFilter` as an arbitrary JS function in the
//! compiler options:
//!
//! ```js
//! export default {
//!   compilerOptions: {
//!     warningFilter: (w) => !w.code.startsWith('a11y_') && w.code !== 'css_unused_selector'
//!   }
//! }
//! ```
//!
//! We don't invoke the JS compiler (we parse + lint natively in
//! Rust), so there's no runtime to call this callback. Instead, we
//! parse the config file with `oxc`, extract the `warningFilter`
//! arrow, and pattern-match the body for a handful of known shapes.
//! When the body matches, we translate it into a structured
//! `WarningFilterPlan` that the CLI applies alongside the user's
//! `--compiler-warnings` flag.
//!
//! Supported patterns cover ~97% of real-world usage observed on
//! GitHub (a survey of 100 public svelte.config files):
//!   - `w.code === 'x'` / `w.code !== 'x'`
//!   - `w.code.startsWith('x')` (or `.includes` / `.endsWith`)
//!   - `w.filename.includes('x')` / `w.filename?.includes('x')`
//!   - `['a','b','c'].includes(w.code)`
//!   - `const ignore = [...]; return !ignore.includes(w.code);`
//!   - Negation (`!`), conjunction (`&&`), disjunction (`||`)
//!   - Block bodies with `if (COND) return false|true; return BOOL;`
//!
//! Anything we don't recognise → emit a stderr note and fall back to
//! no filter. Users always have `--compiler-warnings code:ignore` as
//! a code-based escape hatch.

use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    ArrayExpression, ArrayExpressionElement, ArrowFunctionBody, ArrowFunctionExpression,
    BinaryOperator, CallExpression, ChainElement, ExportDefaultDeclarationKind, Expression,
    FormalParameter, FunctionBody, IfStatement, LogicalOperator, ObjectExpression,
    ObjectPropertyKind, PropertyKey, Statement, UnaryOperator, VariableDeclaration,
};
use oxc_parser::Parser;
use oxc_span::SourceType;
use svn_core::sveltekit::KitFilesSettings;

/// Recognised filter operations. Each entry is a "drop this warning
/// if" predicate; the CLI ORs them together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropRule {
    /// Drop if `warning.code == s`.
    CodeEquals(String),
    /// Drop if `warning.code.starts_with(s)`.
    CodePrefix(String),
    /// Drop if `warning.code.contains(s)` (rare).
    CodeSubstring(String),
    /// Drop if `warning.code.ends_with(s)` (rare).
    CodeSuffix(String),
    /// Drop if `warning.filename.contains(s)` (most common: "node_modules").
    FilenameContains(String),
}

/// Outcome of analysing a `svelte.config.js`.
#[derive(Debug, Default, Clone)]
pub struct WarningFilterPlan {
    /// Drop rules to apply. Empty vec = no filtering.
    pub rules: Vec<DropRule>,
    /// `true` when a `warningFilter` was found but we couldn't parse
    /// some part of it. Caller warns the user that the filter was
    /// skipped so they know they need `--compiler-warnings`.
    pub partial: bool,
    /// `true` when the filter returns a constant (e.g. `() => false`
    /// drops everything, `() => true` keeps everything). No partial
    /// fallback — the constant IS the filter.
    pub constant: Option<bool>,
    /// For user-facing messages — the subset of the callback body we
    /// couldn't translate. `None` when the whole body parsed.
    pub unrecognised_excerpt: Option<String>,
}

impl WarningFilterPlan {
    /// Decide whether a given (code, path) pair should be dropped.
    pub fn should_drop(&self, code: &str, path: Option<&Path>) -> bool {
        if let Some(constant) = self.constant {
            return !constant;
        }
        for rule in &self.rules {
            match rule {
                DropRule::CodeEquals(s) => {
                    if code == s {
                        return true;
                    }
                }
                DropRule::CodePrefix(s) => {
                    if code.starts_with(s.as_str()) {
                        return true;
                    }
                }
                DropRule::CodeSubstring(s) => {
                    if code.contains(s.as_str()) {
                        return true;
                    }
                }
                DropRule::CodeSuffix(s) => {
                    if code.ends_with(s.as_str()) {
                        return true;
                    }
                }
                DropRule::FilenameContains(s) => {
                    if let Some(p) = path
                        && let Some(str_path) = p.to_str()
                        && str_path.contains(s.as_str())
                    {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// Locate the user's svelte config in the `workspace` directory only.
/// Recognises every extension upstream svelte-check accepts: `.js`,
/// `.cjs`, `.mjs`, `.ts`, `.mts`. Returns the first match in the order
/// listed.
///
/// Probes only the given directory — it does NOT ascend to parent
/// directories. For the workspace-root `kit.files` resolution that
/// mirrors upstream svelte-check, which loads the config with
/// `loadConfig(workspacePath, { traverse: false })` (incremental.ts) —
/// the `traverse: false` flag stops the loader at the workspace dir.
/// Ascending would, in a monorepo whose sub-app has no local
/// `svelte.config` but an ancestor does, apply that ancestor's
/// `kit.files` where upstream applies defaults — shifting Kit-file
/// classification off parity. Per-file `warningFilter` / `runes`
/// resolution (which upstream DOES search per document) layers on top
/// via [`ConfigResolver`], calling this per directory.
pub fn find_svelte_config(workspace: &Path) -> Option<PathBuf> {
    for candidate in [
        "svelte.config.js",
        "svelte.config.cjs",
        "svelte.config.mjs",
        "svelte.config.ts",
        "svelte.config.mts",
    ] {
        let p = workspace.join(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Probe the workspace dir for a `vite.config.*`. Same
/// workspace-dir-only discipline as [`find_svelte_config`] (no ancestor
/// traversal) — upstream loads config with `traverse: false`.
///
/// Since SvelteKit 2.62 (svelte/kit#15944) Svelte/Kit settings can be
/// passed inline to the `sveltekit()` / `svelte()` Vite plugin instead
/// of `svelte.config.js`, and upstream svelte-check reads them from
/// there via `@sveltejs/load-config` (which runs Vite's `resolveConfig`
/// and reads `plugin.api.options`). We can't run Vite, so we statically
/// read the plugin's inline object literal — see [`analyse_vite_config`].
pub fn find_vite_config(workspace: &Path) -> Option<PathBuf> {
    for candidate in [
        "vite.config.js",
        "vite.config.ts",
        "vite.config.mjs",
        "vite.config.mts",
        "vite.config.cjs",
        "vite.config.cts",
    ] {
        let p = workspace.join(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Bundle of every static-analysis result we extract from a
/// `svelte.config.{js,mjs,cjs,ts}`. Single parse → one AST → both
/// the warning-filter plan and the kit.files overrides run against
/// the same parsed program, sharing the bumpalo allocator and the
/// SourceType detection.
#[derive(Debug, Default, Clone)]
pub struct SvelteConfigSummary {
    pub warning_filter_plan: WarningFilterPlan,
    pub kit_files_settings: KitFilesSettings,
    /// `kit_files_settings` could not be read statically (a computed
    /// path, a `files` object imported from another module, …). Upstream
    /// executes the config, so the caller should do the same through
    /// [`execute_kit_files`] before trusting the defaults left here.
    pub kit_files_unresolved: bool,
    /// `compilerOptions.runes` boolean literal. Upstream compiles every
    /// component with the config's compilerOptions, so a config-level
    /// `runes: true` / `runes: false` FORCES the mode; `None` keeps the
    /// per-file auto-detection.
    pub runes: Option<bool>,
    /// `compilerOptions.experimental.async === true` — lets `await`
    /// suspend in template expressions, `$derived` and at the top
    /// level of a component.
    pub experimental_async: bool,
    /// The config's `preprocess` turns `<script lang="ts">` bodies into
    /// JavaScript before the compiler sees them (see
    /// [`preprocess_transpiles_ts`]). Without any config the language
    /// server's fallback preprocessor does the same, so callers set this
    /// for the no-config case themselves.
    pub ts_scripts_transpiled: bool,
    /// The config sets a `preprocess` of its own. Without one, the
    /// language server compiles with its fallback preprocessor and
    /// svelte-check drops parse errors it blames on missing
    /// preprocessing (see `svn_lint::LintOptions::preprocess_configured`).
    pub preprocess_configured: bool,
    /// What the compiler's validation of `compilerOptions` reports, when
    /// the options can be read statically and it reports anything.
    pub compile_options: Option<std::sync::Arc<svn_lint::CompileOptionsCheck>>,
    /// Where `--svelte-warnings bridge` gets this config's
    /// `compilerOptions`: a `svelte.config.*` it can import, and the
    /// statically readable options it deep-merges on top (inline
    /// `vite.config.*` plugin options, or a config it cannot import).
    /// The default leaves the bridge to look for a config itself.
    pub bridge: svn_svelte_compiler::BridgeConfig,
}

/// The per-file subset of a config — the settings upstream applies PER
/// DOCUMENT (each document compiles with its own resolved config's
/// `compilerOptions`).
#[derive(Debug, Default, Clone)]
pub struct ResolvedConfig {
    pub warning_filter_plan: WarningFilterPlan,
    /// `compilerOptions.runes` — see [`SvelteConfigSummary::runes`].
    pub runes: Option<bool>,
    /// See [`SvelteConfigSummary::experimental_async`].
    pub experimental_async: bool,
    /// See [`SvelteConfigSummary::ts_scripts_transpiled`].
    pub ts_scripts_transpiled: bool,
    /// See [`SvelteConfigSummary::preprocess_configured`].
    pub preprocess_configured: bool,
    /// See [`SvelteConfigSummary::compile_options`].
    pub compile_options: Option<std::sync::Arc<svn_lint::CompileOptionsCheck>>,
}

impl ResolvedConfig {
    /// A file with no Svelte config above it: the language server
    /// compiles it with its fallback preprocessor, which transpiles
    /// `<script lang="ts">` bodies.
    pub fn without_config() -> Self {
        Self {
            ts_scripts_transpiled: true,
            ..Self::default()
        }
    }
}

/// Per-file nearest-config resolution for `warningFilter` / `runes`.
///
/// Upstream's language server resolves each document's Svelte config by
/// searching UPWARD from the file's own directory (`Document.ts` →
/// `configLoader.awaitConfig` → `searchConfigPathUpwards`) all the way
/// to the filesystem root: the nearest config wins outright — no
/// merging between configs. A file whose search reaches the workspace
/// root takes the workspace-root resolution the CLI already performed
/// (which covers the `--config` override and the vite-plugin-options
/// fallback) when the workspace has a config of its own; otherwise the
/// search carries on through the workspace's ancestors.
///
/// An explicit `--config` pins that one config for every file —
/// upstream documents that nested configs below it are ignored.
///
/// NOT resolved per-file on purpose: `kit.files` (upstream svelte-check
/// loads it with `loadConfig(workspace, { traverse: false })`, so
/// root-only IS parity).
///
/// Resolution is memoized per DIRECTORY — O(dirs), not O(files ×
/// depth). [`ConfigResolver::prime`] walks each file's ancestor chain
/// once (filesystem probes + config analysis happen here, on one
/// thread); [`ConfigResolver::for_path`] is a read-only lookup that the
/// parallel lint pass can call concurrently.
#[derive(Clone)]
pub struct ConfigResolver {
    workspace: PathBuf,
    root: std::sync::Arc<ResolvedConfig>,
    /// `--config` was given — every file resolves to `root`.
    explicit: bool,
    /// `root` came from a config file in (or named for) the workspace,
    /// so the upward search ends there.
    root_has_config: bool,
    by_dir: std::collections::HashMap<PathBuf, std::sync::Arc<ResolvedConfig>>,
    /// Below-root configs discovered during `prime`, keyed by config
    /// path (a config shared by several directories is analysed once).
    nested: Vec<(PathBuf, std::sync::Arc<ResolvedConfig>)>,
    /// Files whose config is already known, ahead of any search: the
    /// config of the TypeScript project a file belongs to, in
    /// TypeScript 7 mode.
    by_file: std::collections::HashMap<PathBuf, std::sync::Arc<ResolvedConfig>>,
}

impl ConfigResolver {
    pub fn new(
        workspace: PathBuf,
        root: ResolvedConfig,
        explicit_config: bool,
        root_has_config: bool,
    ) -> Self {
        Self {
            workspace,
            root: std::sync::Arc::new(root),
            explicit: explicit_config,
            root_has_config,
            by_dir: std::collections::HashMap::new(),
            nested: Vec::new(),
            by_file: std::collections::HashMap::new(),
        }
    }

    /// This resolver, with the config of each of `files` fixed.
    pub fn with_file_configs(
        &self,
        files: std::collections::HashMap<PathBuf, std::sync::Arc<ResolvedConfig>>,
    ) -> Self {
        Self {
            by_file: files,
            ..self.clone()
        }
    }

    /// Resolve (and memoize) the nearest config for every file's
    /// directory chain. Call once, before any [`Self::for_path`] use.
    pub fn prime<'a>(&mut self, files: impl IntoIterator<Item = &'a PathBuf>) {
        if self.explicit {
            // Everything resolves to the pinned config — skip the walk.
            return;
        }
        for file in files {
            if let Some(dir) = file.parent() {
                self.resolve_dir(dir);
            }
        }
    }

    fn resolve_dir(&mut self, dir: &Path) -> std::sync::Arc<ResolvedConfig> {
        if let Some(hit) = self.by_dir.get(dir) {
            return hit.clone();
        }
        let resolved = if dir == self.workspace.as_path() && self.root_has_config {
            // The workspace root's own config was already resolved by
            // the CLI (with --config / vite fallback) — reuse it rather
            // than re-probing the root dir.
            self.root.clone()
        } else if let Some((cfg_path, summary)) = probe_dir_for_config(dir) {
            if let Some((_, existing)) = self.nested.iter().find(|(p, _)| *p == cfg_path) {
                existing.clone()
            } else {
                let rc = std::sync::Arc::new(ResolvedConfig {
                    warning_filter_plan: summary.warning_filter_plan,
                    runes: summary.runes,
                    experimental_async: summary.experimental_async,
                    ts_scripts_transpiled: summary.ts_scripts_transpiled,
                    preprocess_configured: summary.preprocess_configured,
                    compile_options: summary.compile_options,
                });
                self.nested.push((cfg_path, rc.clone()));
                rc
            }
        } else {
            match dir.parent() {
                Some(parent) => self.resolve_dir(parent),
                None => self.root.clone(),
            }
        };
        self.by_dir.insert(dir.to_path_buf(), resolved.clone());
        resolved
    }

    /// The nearest config for `path` — memo lookup with root fallback.
    /// Read-only; safe from parallel workers after [`Self::prime`].
    pub fn for_path(&self, path: &Path) -> &ResolvedConfig {
        if let Some(fixed) = self.by_file.get(path) {
            return fixed;
        }
        if self.explicit {
            return &self.root;
        }
        let mut dir = path.parent();
        while let Some(d) = dir {
            if let Some(hit) = self.by_dir.get(d) {
                return hit;
            }
            if d == self.workspace.as_path() {
                break;
            }
            dir = d.parent();
        }
        &self.root
    }

    /// Below-root configs discovered during [`Self::prime`] whose
    /// `warningFilter` only partially translated — the caller surfaces
    /// the same stderr notice the root config gets.
    pub fn nested_partial_configs(&self) -> impl Iterator<Item = (&Path, &WarningFilterPlan)> {
        self.nested
            .iter()
            .filter(|(_, c)| c.warning_filter_plan.partial)
            .map(|(p, c)| (p.as_path(), &c.warning_filter_plan))
    }
}

/// Probe ONE directory for a Svelte/Vite config, mirroring the CLI's
/// workspace-root precedence: an analysable `vite.config.*` (inline
/// plugin options) wins, else a `svelte.config.*`, else a vite config
/// that registers the Svelte plugin with no readable options still ENDS
/// the upward search, contributing defaults. A vite config without the
/// Svelte plugin is no Svelte config: the search carries on above it,
/// as upstream's config loader does (a monorepo package's own
/// `vite.config.ts` below a root `svelte.config.js`).
pub(crate) fn probe_dir_for_config(dir: &Path) -> Option<(PathBuf, SvelteConfigSummary)> {
    let vite = find_vite_config(dir);
    if let Some(p) = &vite
        && let Some(s) = analyse_vite_config(p)
    {
        return Some((p.clone(), s));
    }
    if let Some(p) = find_svelte_config(dir) {
        let s = analyse(&p);
        return Some((p, s));
    }
    vite.filter(|p| vite_config_may_register_svelte_plugin(p))
        .map(|p| (p, SvelteConfigSummary::default()))
}

/// Whether a `vite.config.*` may register vite-plugin-svelte, read from
/// its imports: an ES module config that imports nothing with `svelte`
/// in its specifier has no Svelte plugin. Anything this cannot rule out
/// statically — a CommonJS config, a dynamic `import()`, a config that
/// does not parse or read — counts as having one.
fn vite_config_may_register_svelte_plugin(config_path: &Path) -> bool {
    let Ok(source) = std::fs::read_to_string(config_path) else {
        return true;
    };
    let source_type = SourceType::from_path(config_path).unwrap_or_default();
    let alloc = Allocator::default();
    let parsed = Parser::new(&alloc, &source, source_type).parse();
    let record = &parsed.module_record;
    parsed.fatal_error
        || !parsed.diagnostics.is_empty()
        || !record.has_module_syntax
        || !record.dynamic_imports.is_empty()
        || record
            .requested_modules
            .keys()
            .any(|specifier| specifier.contains("svelte"))
}

/// Read `svelte.config.js`, parse once, and return every recognised
/// extraction (warning filter + kit.files) as a single
/// [`SvelteConfigSummary`].
///
/// Returns defaults when the config is absent, unreadable, or
/// unparseable. Each extractor runs independently against the same
/// parsed program; one extractor failing doesn't affect the other.
pub fn analyse(config_path: &Path) -> SvelteConfigSummary {
    let mut summary = SvelteConfigSummary::default();
    let Ok(source) = std::fs::read_to_string(config_path) else {
        return summary;
    };
    let source_type = SourceType::from_path(config_path).unwrap_or_default();
    let alloc = Allocator::default();
    let parser = Parser::new(&alloc, &source, source_type);
    let parsed = parser.parse();

    // Warning-filter extraction.
    if let Some(filter_expr) = extract_warning_filter(&parsed.program) {
        if let Some(param) = filter_param_name(&filter_expr).map(str::to_string) {
            summary.warning_filter_plan = analyse_filter_body(&filter_expr, &param, &source);
        } else {
            summary.warning_filter_plan =
                WarningFilterPlan::partial("could not determine filter parameter name");
        }
    }

    // Kit-files extraction.
    match default_export_config_object(&parsed.program) {
        Some(root) => match read_kit_files(root) {
            Some(settings) => summary.kit_files_settings = settings,
            None => summary.kit_files_unresolved = true,
        },
        None => summary.kit_files_unresolved = true,
    }

    // compilerOptions.runes — config-forced runes mode.
    summary.runes =
        default_export_config_object(&parsed.program).and_then(|obj| runes_in_object(obj));
    summary.experimental_async = default_export_config_object(&parsed.program)
        .is_some_and(|obj| experimental_async_in_object(obj));
    summary.ts_scripts_transpiled = default_export_config_object(&parsed.program)
        .is_some_and(|obj| preprocess_transpiles_ts(obj, &parsed.program));
    summary.preprocess_configured =
        default_export_config_object(&parsed.program).is_some_and(sets_preprocess);
    summary.compile_options =
        default_export_config_object(&parsed.program).and_then(compile_options_check);
    summary.bridge = bridge_for_svelte_config(
        config_path,
        default_export_config_object(&parsed.program).and_then(static_compiler_options),
    );

    summary
}

/// A `vite.config.*` file, which `--config` can name in place of a
/// `svelte.config.*`.
pub fn is_vite_config_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("vite.config."))
}

/// The bridge's view of a `svelte.config.*`: imported when the JS
/// runtime can load it as is, otherwise its statically readable
/// `compilerOptions`.
fn bridge_for_svelte_config(
    config_path: &Path,
    static_options: Option<serde_json::Value>,
) -> svn_svelte_compiler::BridgeConfig {
    let importable = config_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext, "js" | "mjs" | "cjs"));
    svn_svelte_compiler::BridgeConfig {
        svelte_config: importable.then(|| config_path.to_path_buf()),
        compiler_options: if importable { None } else { static_options },
        disable_config_discovery: true,
    }
}

/// [`analyse`], plus the kit file settings of a config that can only be
/// read by running it (see [`execute_kit_files`]). For the config whose
/// `kit.files` drives kit-file discovery and injection; per-directory
/// lookups that only need compiler options use [`analyse`].
pub fn analyse_with_kit_files(config_path: &Path) -> SvelteConfigSummary {
    let mut summary = analyse(config_path);
    if summary.kit_files_unresolved
        && let Some(settings) = execute_kit_files(config_path)
    {
        summary.kit_files_settings = settings;
        summary.kit_files_unresolved = false;
    }
    summary
}

/// Static analysis of a `vite.config.*` — extract the Svelte/Kit
/// settings passed inline to the `sveltekit()` / `svelte()` Vite plugin
/// (SvelteKit 2.62+, svelte/kit#15944).
///
/// Returns `None` when the file is absent/unreadable/unparseable, or
/// when no statically-resolvable plugin options object literal is
/// present. That lets the caller fall back to `svelte.config.js`,
/// mirroring upstream (`@sveltejs/load-config`), which uses the Vite
/// plugin's `api.options` only when the plugin exposes them and
/// otherwise loads `svelte.config.js`.
///
/// The extraction mirrors [`analyse`] but for the one structural
/// difference documented in svelte/kit#15944: in the inline plugin form
/// the `kit` fields spread to the TOP LEVEL of the options object, so
/// `kit.files` in `svelte.config.js` becomes a top-level `files` here —
/// matching upstream's `const { preprocess, compilerOptions, extensions,
/// vitePlugin, ...kit } = pluginOptions` rest-destructure.
/// `compilerOptions` keeps the same relative position, so warningFilter
/// and namespace extraction are shared with the `svelte.config.js` path.
///
/// The two plugins treat a `svelte.config.*` beside the inline options
/// differently, and upstream sees each plugin's final options:
/// - `sveltekit({ ... })` ignores `svelte.config.*` entirely
///   (svelte/kit#15944: "it's either-or, not a merge");
/// - `svelte({ ... })` loads `svelte.config.{js,ts,mjs,mts}` from the
///   Vite root (or its `configFile` option, or none for
///   `configFile: false`) and deep-merges the inline options over it,
///   arrays replaced (vite-plugin-svelte `preResolveOptions` /
///   `mergeConfigs`). See [`merge_svelte_config_under_plugin`].
pub fn analyse_vite_config(config_path: &Path) -> Option<SvelteConfigSummary> {
    let source = std::fs::read_to_string(config_path).ok()?;
    let source_type = SourceType::from_path(config_path).unwrap_or_default();
    let alloc = Allocator::default();
    let parser = Parser::new(&alloc, &source, source_type);
    let parsed = parser.parse();

    let (plugin_obj, is_kit) = find_vite_svelte_plugin_options(&parsed.program)?;

    let mut summary = SvelteConfigSummary::default();

    // warningFilter — `compilerOptions.warningFilter`, identical path.
    if let Some(filter_expr) = warning_filter_in_object(plugin_obj) {
        if let Some(param) = filter_param_name(&filter_expr).map(str::to_string) {
            summary.warning_filter_plan = analyse_filter_body(&filter_expr, &param, &source);
        } else {
            summary.warning_filter_plan =
                WarningFilterPlan::partial("could not determine filter parameter name");
        }
    }

    // kit.files — only the SvelteKit plugin carries `files`, spread at
    // the top level of the options object (not under a `kit` key).
    if is_kit {
        match read_files_settings(lookup_object_property(plugin_obj, "files")) {
            Some(settings) => summary.kit_files_settings = settings,
            None => summary.kit_files_unresolved = true,
        }
    }

    // compilerOptions.runes — same relative position as in
    // `svelte.config.js`.
    summary.runes = runes_in_object(plugin_obj);
    summary.experimental_async = experimental_async_in_object(plugin_obj);
    summary.ts_scripts_transpiled = preprocess_transpiles_ts(plugin_obj, &parsed.program);
    summary.preprocess_configured = sets_preprocess(plugin_obj);
    summary.compile_options = compile_options_check(plugin_obj);
    summary.bridge = svn_svelte_compiler::BridgeConfig {
        svelte_config: None,
        compiler_options: static_compiler_options(plugin_obj),
        disable_config_discovery: true,
    };

    if !is_kit && let Some(base) = svelte_plugin_base_config(config_path, plugin_obj) {
        merge_svelte_config_under_plugin(&mut summary, &base, plugin_obj);
    }

    Some(summary)
}

/// The `svelte.config.*` the `svelte()` Vite plugin loads under its
/// inline options: none for `configFile: false`, the named file for a
/// string `configFile` (resolved against the Vite root), otherwise the
/// first of `svelte.config.{js,ts,mjs,mts}` in the Vite root. The Vite
/// root is the config file's directory — upstream resolves the config
/// with `root` set to it. A `configFile` we can't read statically
/// loads nothing here rather than a guessed file.
fn svelte_plugin_base_config(
    vite_config: &Path,
    plugin_obj: &ObjectExpression<'_>,
) -> Option<PathBuf> {
    let root = vite_config.parent()?;
    match lookup_object_property(plugin_obj, "configFile").map(Expression::without_parentheses) {
        None => ["js", "ts", "mjs", "mts"]
            .iter()
            .map(|ext| root.join(format!("svelte.config.{ext}")))
            .find(|p| p.is_file()),
        Some(Expression::StringLiteral(s)) => {
            let named = root.join(s.value.as_str()?);
            named.is_file().then_some(named)
        }
        Some(_) => None,
    }
}

/// Fold the `svelte.config.*` at `base` under the inline `svelte()`
/// plugin options already in `summary`, as vite-plugin-svelte's deep
/// merge does: a setting the inline object spells out wins, anything it
/// leaves out comes from `base`, and objects merge key by key. A
/// setting the inline object only reaches through a non-literal value
/// can't be read, so `base` keeps it.
fn merge_svelte_config_under_plugin(
    summary: &mut SvelteConfigSummary,
    base: &Path,
    plugin_obj: &ObjectExpression<'_>,
) {
    let under = analyse(base);
    let inline_compiler = compiler_options_in_object(plugin_obj);

    if warning_filter_in_object(plugin_obj).is_none() {
        summary.warning_filter_plan = under.warning_filter_plan;
    }
    if inline_compiler
        .and_then(|co| lookup_object_property(co, "runes"))
        .is_none()
    {
        summary.runes = under.runes;
    }
    let sets_async = inline_compiler
        .and_then(|co| lookup_object_property(co, "experimental"))
        .and_then(|e| match e.without_parentheses() {
            Expression::ObjectExpression(exp) => lookup_object_property(exp, "async"),
            _ => None,
        })
        .is_some();
    if !sets_async {
        summary.experimental_async = under.experimental_async;
    }
    if lookup_object_entry(plugin_obj, "preprocess").is_none() {
        summary.ts_scripts_transpiled = under.ts_scripts_transpiled;
        summary.preprocess_configured = under.preprocess_configured;
    }

    let under_options = compile_option_value_of_file(base);
    summary.compile_options = match (under_options, inline_compiler) {
        (None, _) => summary.compile_options.take(),
        (Some(_), None) => under.compile_options,
        (Some(under_value), Some(inline)) => {
            match merge_option_values(under_value, option_value_of_object(inline)) {
                svn_lint::OptionValue::Object(entries) => {
                    let check = svn_lint::check_compile_options(&entries);
                    (!check.is_empty()).then(|| std::sync::Arc::new(check))
                }
                _ => None,
            }
        }
    };

    let inline_static = summary.bridge.compiler_options.take();
    summary.bridge = match under.bridge.svelte_config {
        Some(import) => svn_svelte_compiler::BridgeConfig {
            svelte_config: Some(import),
            compiler_options: inline_static,
            disable_config_discovery: true,
        },
        None => svn_svelte_compiler::BridgeConfig {
            svelte_config: None,
            compiler_options: match (under.bridge.compiler_options, inline_static) {
                (Some(mut under_json), Some(inline_json)) => {
                    merge_json(&mut under_json, inline_json);
                    Some(under_json)
                }
                (under_json, inline_json) => inline_json.or(under_json),
            },
            disable_config_discovery: true,
        },
    };
}

/// The `compilerOptions` of the config file at `path` as a compile-option
/// value, when the file exports a config object with a literal
/// `compilerOptions`.
fn compile_option_value_of_file(path: &Path) -> Option<svn_lint::OptionValue> {
    let source = std::fs::read_to_string(path).ok()?;
    let source_type = SourceType::from_path(path).unwrap_or_default();
    let alloc = Allocator::default();
    let parsed = Parser::new(&alloc, &source, source_type).parse();
    let options = compiler_options_in_object(default_export_config_object(&parsed.program)?)?;
    Some(option_value_of_object(options))
}

/// `over` deep-merged onto `under` the way the `deepmerge` package does
/// it for vite-plugin-svelte: objects merge key by key, anything else in
/// `over` replaces what `under` had. An object whose keys a static read
/// can't list stays unknown.
fn merge_option_values(
    under: svn_lint::OptionValue,
    over: svn_lint::OptionValue,
) -> svn_lint::OptionValue {
    use svn_lint::OptionValue;
    match (under, over) {
        (OptionValue::Object(mut entries), OptionValue::Object(over_entries)) => {
            for (key, value) in over_entries {
                match entries.iter().rposition(|(k, _)| *k == key) {
                    Some(at) => {
                        let previous = std::mem::replace(&mut entries[at].1, OptionValue::Unknown);
                        entries[at].1 = merge_option_values(previous, value);
                    }
                    None => entries.push((key, value)),
                }
            }
            OptionValue::Object(entries)
        }
        (OptionValue::Unknown, OptionValue::Object(_)) => OptionValue::Unknown,
        (_, over) => over,
    }
}

/// [`merge_option_values`] for the bridge's JSON options.
fn merge_json(under: &mut serde_json::Value, over: serde_json::Value) {
    match (under, over) {
        (serde_json::Value::Object(under_map), serde_json::Value::Object(over_map)) => {
            for (key, value) in over_map {
                match under_map.get_mut(&key) {
                    Some(existing) => merge_json(existing, value),
                    None => {
                        under_map.insert(key, value);
                    }
                }
            }
        }
        (under, over) => *under = over,
    }
}

/// Locate the inline options object passed to the `sveltekit(...)` /
/// `svelte(...)` Vite plugin inside a `vite.config.*` program, and
/// whether it is the SvelteKit plugin.
///
/// Prefers `sveltekit()` over `svelte()` (upstream reads the
/// `vite-plugin-sveltekit-setup` plugin first, then falls back to the
/// bare `vite-plugin-svelte` plugin). Returns `None` unless a plugin
/// call has a statically-resolvable object-literal first argument — a
/// bare `sveltekit()` (no args), an aliased import, or a computed
/// argument yields `None`, so we never guess: the caller falls back to
/// `svelte.config.js` exactly as upstream does when the plugin exposes
/// no inline options.
/// SvelteKit's Vite plugin in a `vite.config.*`.
pub struct SveltekitPlugin {
    /// What the plugin resolves the kit file paths against, and hands
    /// them on resolved: the Vite root, the config's directory.
    pub root: PathBuf,
    /// `sveltekit(...)` is given options (`sveltekit()` takes the
    /// defaults).
    pub has_options: bool,
}

/// SvelteKit's plugin, when `config_path` is a `vite.config.*` whose
/// plugins (an array literal, or a top-level variable holding one) call
/// `sveltekit(...)`: svelte-check then reads the kit file settings from
/// that plugin.
pub fn sveltekit_plugin(config_path: &Path) -> Option<SveltekitPlugin> {
    if !is_vite_config_file(config_path) {
        return None;
    }
    let source = std::fs::read_to_string(config_path).ok()?;
    let source_type = SourceType::from_path(config_path).unwrap_or_default();
    let alloc = Allocator::default();
    let parsed = Parser::new(&alloc, &source, source_type).parse();
    let root = default_export_config_object(&parsed.program)?;
    let plugins = match lookup_object_property(root, "plugins")? {
        Expression::Identifier(id) => top_level_const_init(&parsed.program, &id.name)?,
        other => other,
    };
    let Expression::ArrayExpression(plugins) = plugins else {
        return None;
    };
    let call = plugins.elements.iter().find_map(|element| {
        match element.as_expression().map(|e| e.get_inner_expression()) {
            Some(Expression::CallExpression(call))
                if matches!(&call.callee, Expression::Identifier(id) if id.name == "sveltekit") =>
            {
                Some(call)
            }
            _ => None,
        }
    })?;
    Some(SveltekitPlugin {
        root: config_path.parent()?.to_path_buf(),
        has_options: !call.arguments.is_empty(),
    })
}

fn find_vite_svelte_plugin_options<'a>(
    program: &'a oxc_ast::ast::Program<'a>,
) -> Option<(&'a ObjectExpression<'a>, bool)> {
    let root = default_export_config_object(program)?;
    let Expression::ArrayExpression(plugins) = lookup_object_property(root, "plugins")? else {
        return None;
    };
    let mut svelte_fallback: Option<&ObjectExpression<'_>> = None;
    for element in &plugins.elements {
        let Some(expr) = element.as_expression() else {
            continue;
        };
        let Expression::CallExpression(call) = expr else {
            continue;
        };
        let Expression::Identifier(callee) = &call.callee else {
            continue;
        };
        let is_kit = match callee.name.as_str() {
            "sveltekit" => true,
            "svelte" => false,
            _ => continue,
        };
        let Some(arg) = call.arguments.first().and_then(|a| a.as_expression()) else {
            continue;
        };
        let Expression::ObjectExpression(obj) = unwrap_config_wrapper(arg) else {
            continue;
        };
        if is_kit {
            return Some((obj, true));
        }
        if svelte_fallback.is_none() {
            svelte_fallback = Some(obj);
        }
    }
    svelte_fallback.map(|obj| (obj, false))
}

/// RHS of a top-level `module.exports = …;` assignment — the CommonJS
/// equivalent of `export default` for `.cjs` (and CJS-mode `.js`)
/// configs. Upstream's loadConfig executes the config module and Node's
/// `import()` maps `module.exports` to the default export, so both
/// forms must resolve to the same config object.
fn module_exports_value<'a>(stmt: &'a Statement<'a>) -> Option<&'a Expression<'a>> {
    let Statement::ExpressionStatement(es) = stmt else {
        return None;
    };
    let Expression::AssignmentExpression(assign) = &es.expression else {
        return None;
    };
    if assign.operator != oxc_ast::ast::AssignmentOperator::Assign {
        return None;
    }
    let oxc_ast::ast::AssignmentTarget::StaticMemberExpression(target) = &assign.left else {
        return None;
    };
    let Expression::Identifier(obj) = &target.object else {
        return None;
    };
    if obj.name != "module" || target.property.name != "exports" {
        return None;
    }
    Some(&assign.right)
}

/// Find the top-level config `ObjectExpression` the file exports,
/// handling `export default {…}`, the CommonJS `module.exports = {…}`,
/// `const c = {…}; export default c` (or `module.exports = c`), and
/// `defineConfig({…})` / `satisfies` wrappers. Shared by every
/// extractor (warningFilter, kit.files, namespace, vite plugin options)
/// so all of them accept the same export shapes.
fn default_export_config_object<'a>(
    program: &'a oxc_ast::ast::Program<'a>,
) -> Option<&'a ObjectExpression<'a>> {
    let mut named: std::collections::HashMap<String, &Expression<'_>> =
        std::collections::HashMap::new();
    for stmt in &program.body {
        if let Statement::VariableDeclaration(vd) = stmt {
            for d in &vd.declarations {
                if let oxc_ast::ast::BindingPattern::BindingIdentifier(id) = &d.id
                    && let Some(init) = &d.init
                {
                    named.insert(id.name.to_string(), init);
                }
            }
        }
    }
    for stmt in &program.body {
        let expr = match stmt {
            Statement::ExportDefaultDeclaration(decl) => match &decl.declaration {
                ExportDefaultDeclarationKind::Identifier(id) => {
                    match named.get(id.name.as_str()).copied() {
                        Some(e) => e,
                        None => continue,
                    }
                }
                ExportDefaultDeclarationKind::ObjectExpression(obj) => return Some(obj),
                other => match other.as_expression() {
                    Some(e) => e,
                    None => continue,
                },
            },
            other => match module_exports_value(other) {
                Some(e) => e,
                None => continue,
            },
        };
        let unwrapped = unwrap_config_wrapper(expr);
        if let Expression::ObjectExpression(obj) = unwrapped {
            return Some(obj);
        }
        if let Expression::Identifier(id) = unwrapped
            && let Some(target) = named.get(id.name.as_str()).copied()
            && let Expression::ObjectExpression(obj) = unwrap_config_wrapper(target)
        {
            return Some(obj);
        }
    }
    None
}

/// The `compilerOptions` object inside a config-root object, unwrapping
/// `/** @type {...} */ ({...})` style parenthesised casts. The
/// `compilerOptions` key sits at the same relative position in a
/// `svelte.config.js` default export and in a `sveltekit(...)` /
/// `svelte(...)` Vite-plugin options object, so every compiler-option
/// extractor shares this helper.
fn compiler_options_in_object<'a>(
    obj: &'a ObjectExpression<'a>,
) -> Option<&'a ObjectExpression<'a>> {
    let value = lookup_object_property(obj, "compilerOptions")?.without_parentheses();
    match value {
        Expression::ObjectExpression(inner) => Some(inner),
        _ => None,
    }
}

/// The compiler's validation of the config-root object's
/// `compilerOptions`, when the object literal can be read statically
/// (no spread or computed keys) and the validation reports anything.
fn compile_options_check(
    obj: &ObjectExpression<'_>,
) -> Option<std::sync::Arc<svn_lint::CompileOptionsCheck>> {
    let options = compiler_options_in_object(obj)?;
    let svn_lint::OptionValue::Object(entries) = option_value_of_object(options) else {
        return None;
    };
    let check = svn_lint::check_compile_options(&entries);
    (!check.is_empty()).then(|| std::sync::Arc::new(check))
}

/// An object literal as a compile-option value: its entries in source
/// order, or unknown when a spread or computed key hides them.
fn option_value_of_object(obj: &ObjectExpression<'_>) -> svn_lint::OptionValue {
    use svn_lint::OptionValue;
    let mut entries = Vec::new();
    for prop in &obj.properties {
        let (key, value) = match prop {
            ObjectPropertyKind::ObjectProperty(p) => (&p.key, option_value_of(&p.value)),
            ObjectPropertyKind::MethodProperty(m) => (
                &m.key,
                match m.kind {
                    oxc_ast::ast::ObjectMethodKind::Method => OptionValue::Function,
                    _ => OptionValue::Unknown,
                },
            ),
            ObjectPropertyKind::SpreadProperty(_) => return OptionValue::Unknown,
        };
        let key = match key {
            PropertyKey::StaticIdentifier(id) => id.name.to_string(),
            PropertyKey::StaticStringLiteral(s) => match s.value.as_str() {
                Some(key) => key.to_string(),
                None => return OptionValue::Unknown,
            },
            _ => return OptionValue::Unknown,
        };
        entries.push((key, value));
    }
    OptionValue::Object(entries)
}

/// A compile-option value, as far as a static read can tell.
fn option_value_of(expr: &Expression<'_>) -> svn_lint::OptionValue {
    use svn_lint::OptionValue;
    match expr {
        Expression::ParenthesizedExpression(p) => option_value_of(&p.expression),
        Expression::TSAsExpression(t) => option_value_of(&t.expression),
        Expression::TSSatisfiesExpression(t) => option_value_of(&t.expression),
        Expression::BooleanLiteral(b) => OptionValue::Bool(b.value),
        Expression::StringLiteral(s) => s
            .value
            .as_str()
            .map_or(OptionValue::Unknown, |v| OptionValue::Str(v.to_string())),
        Expression::NumericLiteral(n) => OptionValue::Num(n.value),
        Expression::NullLiteral(_) => OptionValue::Null,
        Expression::Identifier(id) if id.name == "undefined" => OptionValue::Undefined,
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => t
            .quasis
            .first()
            .and_then(|q| q.value.cooked.and_then(|c| c.as_str()))
            .map_or(OptionValue::Unknown, |c| OptionValue::Str(c.to_string())),
        Expression::ArrayExpression(_) => OptionValue::Array,
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
            OptionValue::Function
        }
        Expression::ObjectExpression(o) => option_value_of_object(o),
        _ => OptionValue::Unknown,
    }
}

/// `compilerOptions.runes` boolean literal inside a config-root object.
/// Non-literal values (env-dependent expressions, identifiers) yield
/// `None` — auto-detection stays in charge rather than guessing.
fn runes_in_object(obj: &ObjectExpression<'_>) -> Option<bool> {
    match lookup_object_property(compiler_options_in_object(obj)?, "runes")? {
        Expression::BooleanLiteral(b) => Some(b.value),
        _ => None,
    }
}

/// `compilerOptions.experimental.async` is the literal `true` inside a
/// config-root object.
fn experimental_async_in_object(obj: &ObjectExpression<'_>) -> bool {
    let Some(Expression::ObjectExpression(experimental)) =
        compiler_options_in_object(obj).and_then(|co| lookup_object_property(co, "experimental"))
    else {
        return false;
    };
    matches!(
        lookup_object_property(experimental, "async"),
        Some(Expression::BooleanLiteral(b)) if b.value
    )
}

/// Statically serialisable subset of `compilerOptions` for the bridge
/// subprocess (which cannot execute `vite.config.*` plugins directly).
/// Non-serialisable entries such as `warningFilter` callbacks are skipped
/// without dropping sibling options like `experimental.async`.
fn static_compiler_options(obj: &ObjectExpression<'_>) -> Option<serde_json::Value> {
    let options = compiler_options_in_object(obj)?;
    let map = json_map_of_object(options);
    (!map.is_empty()).then_some(serde_json::Value::Object(map))
}

fn json_map_of_object(obj: &ObjectExpression<'_>) -> serde_json::Map<String, serde_json::Value> {
    let mut map = serde_json::Map::new();
    for prop in &obj.properties {
        let ObjectPropertyKind::ObjectProperty(p) = prop else {
            continue;
        };
        let key = match &p.key {
            PropertyKey::StaticIdentifier(id) => id.name.to_string(),
            PropertyKey::StaticStringLiteral(s) => match s.value.as_str() {
                Some(k) => k.to_string(),
                None => continue,
            },
            _ => continue,
        };
        if let Some(val) = json_value_of(&p.value) {
            map.insert(key, val);
        }
    }
    map
}

fn json_value_of(expr: &Expression<'_>) -> Option<serde_json::Value> {
    match expr {
        Expression::ParenthesizedExpression(p) => json_value_of(&p.expression),
        Expression::TSAsExpression(t) => json_value_of(&t.expression),
        Expression::TSSatisfiesExpression(t) => json_value_of(&t.expression),
        Expression::TSTypeAssertion(t) => json_value_of(&t.expression),
        Expression::BooleanLiteral(b) => Some(serde_json::Value::Bool(b.value)),
        Expression::StringLiteral(s) => s
            .value
            .as_str()
            .map(|v| serde_json::Value::String(v.to_string())),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => t
            .quasis
            .first()
            .and_then(|q| q.value.cooked.and_then(|c| c.as_str()))
            .map(|v| serde_json::Value::String(v.to_string())),
        Expression::NumericLiteral(n) => {
            serde_json::Number::from_f64(n.value).map(serde_json::Value::Number)
        }
        Expression::UnaryExpression(u) if u.operator == UnaryOperator::UnaryNegation => {
            let Expression::NumericLiteral(n) = &u.argument else {
                return None;
            };
            serde_json::Number::from_f64(-n.value).map(serde_json::Value::Number)
        }
        Expression::NullLiteral(_) => Some(serde_json::Value::Null),
        Expression::ArrayExpression(arr) => {
            let mut items = Vec::with_capacity(arr.elements.len());
            for el in &arr.elements {
                let expr = el.as_expression()?;
                items.push(json_value_of(expr)?);
            }
            Some(serde_json::Value::Array(items))
        }
        Expression::ObjectExpression(o) => {
            let had_props = !o.properties.is_empty();
            let map = json_map_of_object(o);
            if had_props && map.is_empty() {
                None
            } else {
                Some(serde_json::Value::Object(map))
            }
        }
        _ => None,
    }
}

/// Whether the config-root object's `preprocess` transpiles
/// `<script lang="ts">` bodies to JavaScript before the compiler runs:
///
/// - `vitePreprocess()` only does so with `{ script: true }`;
/// - `sveltePreprocess(...)` does unless given `typescript: false`;
/// - a hand-written preprocessor object does when it has a `script`
///   hook;
/// - an array does when any of its preprocessors does.
///
/// Anything else (no `preprocess`, an unrecognised call) is taken to
/// leave scripts alone.
/// Whether the config object's `preprocess` is set to anything but a
/// falsy literal.
fn sets_preprocess(obj: &ObjectExpression<'_>) -> bool {
    match lookup_object_entry(obj, "preprocess") {
        None => false,
        Some(ConfigEntry::Method(_)) => true,
        Some(ConfigEntry::Value(value)) => match value {
            Expression::NullLiteral(_) => false,
            Expression::BooleanLiteral(b) => b.value,
            Expression::Identifier(id) => id.name != "undefined",
            _ => true,
        },
    }
}

fn preprocess_transpiles_ts(
    obj: &ObjectExpression<'_>,
    program: &oxc_ast::ast::Program<'_>,
) -> bool {
    lookup_object_property(obj, "preprocess")
        .is_some_and(|value| preprocessor_transpiles_ts(value, program, 0))
}

fn preprocessor_transpiles_ts(
    expr: &Expression<'_>,
    program: &oxc_ast::ast::Program<'_>,
    depth: u8,
) -> bool {
    if depth > 8 {
        return false;
    }
    match expr {
        Expression::ParenthesizedExpression(p) => {
            preprocessor_transpiles_ts(&p.expression, program, depth + 1)
        }
        Expression::TSAsExpression(e) => {
            preprocessor_transpiles_ts(&e.expression, program, depth + 1)
        }
        Expression::TSSatisfiesExpression(e) => {
            preprocessor_transpiles_ts(&e.expression, program, depth + 1)
        }
        Expression::ArrayExpression(arr) => arr.elements.iter().any(|el| {
            el.as_expression()
                .is_some_and(|e| preprocessor_transpiles_ts(e, program, depth + 1))
        }),
        // `{ script: … }` or `{ script({ content }) { … } }`.
        Expression::ObjectExpression(o) => o.properties.iter().any(|p| {
            let key = match p {
                ObjectPropertyKind::ObjectProperty(p) => &p.key,
                ObjectPropertyKind::MethodProperty(m) => &m.key,
                ObjectPropertyKind::SpreadProperty(_) => return false,
            };
            matches!(key, PropertyKey::StaticIdentifier(id) if id.name == "script")
        }),
        Expression::Identifier(id) => top_level_const_init(program, id.name.as_str())
            .is_some_and(|init| preprocessor_transpiles_ts(init, program, depth + 1)),
        Expression::CallExpression(call) => {
            let Expression::Identifier(callee) = &call.callee else {
                return false;
            };
            let options = call
                .arguments
                .first()
                .and_then(|a| a.as_expression())
                .and_then(|e| match e {
                    Expression::ObjectExpression(o) => Some(&**o),
                    _ => None,
                });
            let flag = |key: &str| match options.and_then(|o| lookup_object_property(o, key)) {
                Some(Expression::BooleanLiteral(b)) => Some(b.value),
                _ => None,
            };
            match import_source(program, callee.name.as_str()) {
                Some(("@sveltejs/vite-plugin-svelte" | "@sveltejs/kit/vite", "vitePreprocess")) => {
                    flag("script") == Some(true)
                }
                Some(("svelte-preprocess", _)) => flag("typescript") != Some(false),
                _ => false,
            }
        }
        _ => false,
    }
}

/// The module and imported name a top-level import binds to `local`
/// (`"default"` for a default import).
fn import_source<'a>(
    program: &'a oxc_ast::ast::Program<'a>,
    local: &str,
) -> Option<(&'a str, &'a str)> {
    use oxc_ast::ast::ImportDeclarationSpecifier as S;
    program.body.iter().find_map(|stmt| {
        let Statement::ImportDeclaration(decl) = stmt else {
            return None;
        };
        let source = decl.source.value.as_str()?;
        decl.specifiers
            .iter()
            .flatten()
            .find_map(|spec| match spec {
                S::ImportSpecifier(s) if s.local.name == local => {
                    Some((source, s.imported.name().as_str()))
                }
                S::ImportDefaultSpecifier(s) if s.local.name == local => Some((source, "default")),
                _ => None,
            })
    })
}

/// The initializer of a top-level `const`/`let`/`var` named `name`.
fn top_level_const_init<'a>(
    program: &'a oxc_ast::ast::Program<'a>,
    name: &str,
) -> Option<&'a Expression<'a>> {
    program.body.iter().find_map(|stmt| {
        let Statement::VariableDeclaration(vd) = stmt else {
            return None;
        };
        vd.declarations.iter().find_map(|d| match &d.id {
            oxc_ast::ast::BindingPattern::BindingIdentifier(id) if id.name == name => {
                d.init.as_ref()
            }
            _ => None,
        })
    })
}

/// Strip common one-level wrappers that don't change the underlying
/// config object: `defineConfig(X)` → `X`; `X satisfies T` → `X`;
/// `(X as T)` / `<T>X` → `X`; and a function `defineConfig` is given
/// (Vite calls it for the config) → the object it returns, when
/// [`returned_config`] can read it.
fn unwrap_config_wrapper<'a>(expr: &'a Expression<'a>) -> &'a Expression<'a> {
    match expr {
        Expression::CallExpression(call) => {
            // Only unwrap recognised helpers — a generic call we
            // can't statically resolve stays opaque.
            let is_define_config = match &call.callee {
                Expression::Identifier(id) => id.name.as_str() == "defineConfig",
                _ => false,
            };
            if is_define_config && call.arguments.len() == 1 {
                if let Some(arg) = call.arguments[0].as_expression() {
                    let config = match arg.without_parentheses() {
                        Expression::ArrowFunctionExpression(af) => match &af.body {
                            ArrowFunctionBody::FunctionBody(block) => returned_config(block),
                            concise => concise.as_expression(),
                        },
                        Expression::FunctionExpression(fe) => {
                            fe.body.as_deref().and_then(returned_config)
                        }
                        _ => Some(arg),
                    };
                    return config.map_or(expr, unwrap_config_wrapper);
                }
            }
            expr
        }
        Expression::TSSatisfiesExpression(s) => unwrap_config_wrapper(&s.expression),
        Expression::TSAsExpression(a) => unwrap_config_wrapper(&a.expression),
        Expression::TSTypeAssertion(t) => unwrap_config_wrapper(&t.expression),
        Expression::ParenthesizedExpression(p) => unwrap_config_wrapper(&p.expression),
        _ => expr,
    }
}

/// What a config function's body returns, when that can be read
/// without running it: declarations, then one `return` as the last
/// statement. A returned name declared in the body is followed to its
/// value. Any other statement (a branch, a call that might change the
/// object) leaves it unread, so the caller falls back rather than guess.
fn returned_config<'a>(body: &'a FunctionBody<'a>) -> Option<&'a Expression<'a>> {
    let (last, declarations) = body.statements.split_last()?;
    let Statement::ReturnStatement(ret) = last else {
        return None;
    };
    let returned = ret.argument.as_ref()?;
    let mut named: std::collections::HashMap<&str, &Expression<'_>> =
        std::collections::HashMap::new();
    for stmt in declarations {
        let Statement::VariableDeclaration(vd) = stmt else {
            return None;
        };
        for d in &vd.declarations {
            if let oxc_ast::ast::BindingPattern::BindingIdentifier(id) = &d.id
                && let Some(init) = &d.init
            {
                named.insert(id.name.as_str(), init);
            }
        }
    }
    match returned.without_parentheses() {
        Expression::Identifier(id) => named.get(id.name.as_str()).copied(),
        _ => Some(returned),
    }
}

/// The kit file settings a config-root object yields, or `None` when
/// they depend on something only running the config can tell.
///
/// Mirrors how upstream svelte-check reads the executed config: the
/// kit options are the root itself when it has a `files` key (the
/// SvelteKit 3 shape) and its `kit` object otherwise, and each path is
/// `files.params ?? default` / `files.hooks?.server ?? default` —
/// taken verbatim, with no normalisation.
fn read_kit_files(root: &ObjectExpression<'_>) -> Option<KitFilesSettings> {
    if has_unknown_keys(root) {
        return None;
    }
    if let Some(files) = lookup_object_property(root, "files") {
        return read_files_settings(Some(files));
    }
    match lookup_object_property(root, "kit").map(Expression::without_parentheses) {
        None => Some(KitFilesSettings::default()),
        Some(kit) if is_nullish(kit) => Some(KitFilesSettings::default()),
        Some(Expression::ObjectExpression(kit)) if !has_unknown_keys(kit) => {
            read_files_settings(lookup_object_property(kit, "files"))
        }
        Some(_) => None,
    }
}

/// Settings from a `files` value (absent when `None`); `None` when the
/// value can't be read statically.
fn read_files_settings(files: Option<&Expression<'_>>) -> Option<KitFilesSettings> {
    let mut settings = KitFilesSettings::default();
    let Some(files) = files.map(Expression::without_parentheses) else {
        return Some(settings);
    };
    if is_nullish(files) {
        return Some(settings);
    }
    let Expression::ObjectExpression(files) = files else {
        return None;
    };
    if has_unknown_keys(files) {
        return None;
    }
    if let Some(p) = read_path_value(lookup_object_property(files, "params"))? {
        settings.params_path = p;
    }
    let hooks = lookup_object_property(files, "hooks").map(Expression::without_parentheses);
    match hooks {
        None => {}
        Some(h) if is_nullish(h) => {}
        // `hooks?.server` on a string (or any other primitive) is
        // `undefined`, so every hooks path keeps its default.
        Some(
            Expression::StringLiteral(_)
            | Expression::TemplateLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_),
        ) => {}
        Some(Expression::ObjectExpression(h)) if !has_unknown_keys(h) => {
            if let Some(p) = read_path_value(lookup_object_property(h, "server"))? {
                settings.server_hooks_path = p;
            }
            if let Some(p) = read_path_value(lookup_object_property(h, "client"))? {
                settings.client_hooks_path = p;
            }
            if let Some(p) = read_path_value(lookup_object_property(h, "universal"))? {
                settings.universal_hooks_path = p;
            }
        }
        Some(_) => return None,
    }
    Some(settings)
}

/// A path value: `Some(None)` when absent or nullish (the default
/// applies), `Some(Some(path))` for a string, `None` when unknown.
fn read_path_value(value: Option<&Expression<'_>>) -> Option<Option<String>> {
    let Some(value) = value.map(Expression::without_parentheses) else {
        return Some(None);
    };
    if is_nullish(value) {
        return Some(None);
    }
    match value {
        Expression::StringLiteral(s) => s.value.as_str().map(|v| Some(v.to_string())),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => t.quasis.first().map(|q| {
            let cooked = q.value.cooked.and_then(|c| c.as_str());
            Some(cooked.unwrap_or(q.value.raw.as_str()).to_string())
        }),
        _ => None,
    }
}

/// An object whose keys can't all be read statically — a spread or a
/// computed key could supply any property.
fn has_unknown_keys(obj: &ObjectExpression<'_>) -> bool {
    obj.properties.iter().any(|prop| match prop {
        ObjectPropertyKind::SpreadProperty(_) => true,
        ObjectPropertyKind::ObjectProperty(p) => p.key.is_computed(),
        ObjectPropertyKind::MethodProperty(m) => m.key.is_computed(),
    })
}

fn is_nullish(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::NullLiteral(_) => true,
        Expression::Identifier(id) => id.name == "undefined",
        _ => false,
    }
}

/// Read a `svelte.config.{js,cjs,mjs}`'s kit file settings by running
/// it, as upstream svelte-check does: the config module is imported
/// with Node and its default export read exactly like
/// [`read_kit_files`] reads the literal.
///
/// `None` when Node can't be started, so the caller keeps its static
/// best effort. A config that fails to load (or exports nothing)
/// yields the defaults, which is what upstream falls back to.
pub fn execute_kit_files(config_path: &Path) -> Option<KitFilesSettings> {
    const SCRIPT: &str = r#"
const { pathToFileURL } = await import('node:url');
let out = null;
try {
    const config = (await import(pathToFileURL(process.argv[1]).href))?.default;
    const kit = config && ('files' in config ? config : config.kit);
    const files = kit?.files;
    const str = (v) => (v === undefined || v === null ? null : String(v));
    out = files
        ? {
              params: str(files.params),
              server: str(files.hooks?.server),
              client: str(files.hooks?.client),
              universal: str(files.hooks?.universal)
          }
        : {};
} catch {
    out = {};
}
process.stdout.write('\n' + JSON.stringify(out) + '\n');
process.exit(0);
"#;
    let ext = config_path.extension().and_then(|e| e.to_str())?;
    if !matches!(ext, "js" | "cjs" | "mjs") {
        return None;
    }
    run_kit_files_script(SCRIPT, &[config_path.as_os_str()], config_path)
}

/// The kit file settings of a `vite.config.*` whose `sveltekit(...)`
/// options can't be read statically, by loading it as svelte-check
/// does (`@sveltejs/load-config`: Vite resolves the config and the
/// plugin hands on its options, every path resolved against the Vite
/// root). `None` when Node can't be started; the defaults when the
/// config fails to load, as svelte-check falls back to them.
///
/// A loaded config's answer is stored in `stored` and read from there
/// while the files it came from are unchanged, so that only the first
/// run after a change pays for Node and Vite.
pub fn execute_vite_kit_files(
    config_path: &Path,
    stored: Option<&Path>,
) -> Option<KitFilesSettings> {
    const READ: &str = r#"
let out = {};
try {
    const result = await loadConfigFromFile(process.argv[2]);
    const config = result && 'config' in result ? result.config : null;
    const kit = config && ('files' in config ? config : config.kit);
    const files = kit?.files;
    const str = (v) => (v === undefined || v === null ? null : String(v));
    if (config) {
        out.loaded = true;
        out.dependencies = (result.configFileDependencies ?? []).map(String);
    }
    if (files) {
        out.params = str(files.params);
        out.server = str(files.hooks?.server);
        out.client = str(files.hooks?.client);
        out.universal = str(files.hooks?.universal);
    }
} catch {}
process.stdout.write('\n' + JSON.stringify(out) + '\n');
process.exit(0);
"#;
    if let Some(settings) = stored.and_then(|file| stored_kit_files(file, config_path)) {
        return Some(settings);
    }
    // Statted before the load, so a file changed while it runs is seen
    // as changed by the next run.
    let root = config_path.parent()?;
    let mut sources: Vec<(PathBuf, Option<FileStamp>)> = std::iter::once(config_path.to_path_buf())
        .chain(
            ["js", "mjs", "cjs", "ts", "mts"]
                .iter()
                .map(|ext| root.join(format!("svelte.config.{ext}"))),
        )
        .map(|path| {
            let stamp = file_stamp(&path);
            (path, stamp)
        })
        .collect();
    let script = format!("{}{READ}", svn_svelte_compiler::LOAD_CONFIG_JS);
    let Some(value) = run_config_script(
        &script,
        &[
            std::ffi::OsStr::new(r#"{"explicit":null}"#),
            config_path.as_os_str(),
        ],
        config_path,
    )?
    else {
        return Some(KitFilesSettings::default());
    };
    let settings = kit_files_from(&value);
    // Only an answer the config gave is kept: one that failed to load
    // may load next time for a reason no file here shows.
    if let Some(file) = stored
        && value.get("loaded").and_then(|v| v.as_bool()) == Some(true)
    {
        let dependencies = value.get("dependencies").and_then(|v| v.as_array());
        for dependency in dependencies.into_iter().flatten() {
            let Some(dependency) = dependency.as_str() else {
                continue;
            };
            let path = root.join(dependency);
            if sources.iter().all(|(known, _)| *known != path) {
                let stamp = file_stamp(&path);
                sources.push((path, stamp));
            }
        }
        store_kit_files(file, &sources, &settings);
    }
    Some(settings)
}

/// A file's modification time (nanoseconds since the epoch) and size.
type FileStamp = (String, u64);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?;
    Some((modified.as_nanos().to_string(), meta.len()))
}

fn store_kit_files(
    file: &Path,
    sources: &[(PathBuf, Option<FileStamp>)],
    settings: &KitFilesSettings,
) {
    let stored = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "sources": sources,
        "settings": [
            settings.params_path,
            settings.server_hooks_path,
            settings.client_hooks_path,
            settings.universal_hooks_path,
        ],
    });
    // Best effort: a failed write only costs the next run the load.
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, stored.to_string());
}

/// The settings [`store_kit_files`] kept for `config_path`, when every
/// file they came from is as it was (one that was absent still absent).
fn stored_kit_files(file: &Path, config_path: &Path) -> Option<KitFilesSettings> {
    let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    if stored.get("version")?.as_str()? != env!("CARGO_PKG_VERSION") {
        return None;
    }
    let sources: Vec<(PathBuf, Option<FileStamp>)> =
        serde_json::from_value(stored.get("sources")?.clone()).ok()?;
    if sources.first()?.0 != config_path
        || sources.iter().any(|(path, then)| file_stamp(path) != *then)
    {
        return None;
    }
    let [params, server, client, universal]: [String; 4] =
        serde_json::from_value(stored.get("settings")?.clone()).ok()?;
    Some(KitFilesSettings {
        params_path: params,
        server_hooks_path: server,
        client_hooks_path: client,
        universal_hooks_path: universal,
    })
}

/// Runs a script that prints a config's kit file settings as its last
/// `{…}` line, from the config's directory, and reads them.
fn run_kit_files_script(
    script: &str,
    args: &[&std::ffi::OsStr],
    config_path: &Path,
) -> Option<KitFilesSettings> {
    Some(match run_config_script(script, args, config_path)? {
        Some(value) => kit_files_from(&value),
        None => KitFilesSettings::default(),
    })
}

/// Runs a script from the config's directory and reads the last `{…}`
/// line it prints. `None` when Node can't be started or printed no such
/// line; `Some(None)` when the script did not finish in time.
fn run_config_script(
    script: &str,
    args: &[&std::ffi::OsStr],
    config_path: &Path,
) -> Option<Option<serde_json::Value>> {
    let mut child = std::process::Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(script)
        .args(args)
        .current_dir(config_path.parent()?)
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
    // A config that never settles (an open handle, a server started at
    // import time) must not hang the check.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Some(None);
            }
        }
    }
    let stdout = reader.join().ok()?;
    // The config may print; the result is the last line.
    let line = stdout.lines().rev().find(|l| l.starts_with('{'))?;
    Some(Some(serde_json::from_str(line).ok()?))
}

/// The kit file settings in a script's answer; the default for each one
/// it left out.
fn kit_files_from(value: &serde_json::Value) -> KitFilesSettings {
    let mut settings = KitFilesSettings::default();
    let field = |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::to_string);
    if let Some(p) = field("params") {
        settings.params_path = p;
    }
    if let Some(p) = field("server") {
        settings.server_hooks_path = p;
    }
    if let Some(p) = field("client") {
        settings.client_hooks_path = p;
    }
    if let Some(p) = field("universal") {
        settings.universal_hooks_path = p;
    }
    settings
}

/// Look up a property by its static key (`a`, `'a'`, `['a']`, `` [`a`] ``)
/// on an ObjectExpression and return the value expression. svelte-check
/// runs the config, so of duplicate keys the last one is the value.
fn lookup_object_property<'a>(
    obj: &'a ObjectExpression<'a>,
    key: &str,
) -> Option<&'a Expression<'a>> {
    match lookup_object_entry(obj, key)? {
        ConfigEntry::Value(value) => Some(value),
        ConfigEntry::Method(_) => None,
    }
}

/// What a config object gives a key: a value, or a method's function
/// (`warningFilter(w) { … }`, a getter or a setter).
enum ConfigEntry<'a> {
    Value(&'a Expression<'a>),
    Method(&'a oxc_ast::ast::Function<'a>),
}

/// The last entry for `key` in `obj`, method or not, as the object
/// itself would hold it.
fn lookup_object_entry<'a>(obj: &'a ObjectExpression<'a>, key: &str) -> Option<ConfigEntry<'a>> {
    obj.properties.iter().rev().find_map(|prop| match prop {
        ObjectPropertyKind::ObjectProperty(p) if p.key.is_specific_static_name(key) => {
            Some(ConfigEntry::Value(&p.value))
        }
        ObjectPropertyKind::MethodProperty(m) if m.key.is_specific_static_name(key) => {
            Some(ConfigEntry::Method(&m.value))
        }
        _ => None,
    })
}

impl WarningFilterPlan {
    fn partial(excerpt: &str) -> Self {
        Self {
            rules: Vec::new(),
            partial: true,
            constant: None,
            unrecognised_excerpt: Some(excerpt.to_string()),
        }
    }
}

/// `compilerOptions.warningFilter` inside the exported config object.
/// Export-shape traversal (default export, `module.exports`,
/// named-const indirection, `defineConfig` / `satisfies` wrappers) is
/// shared via [`default_export_config_object`].
fn extract_warning_filter<'a>(program: &'a oxc_ast::ast::Program<'a>) -> Option<ConfigEntry<'a>> {
    warning_filter_in_object(default_export_config_object(program)?)
}

/// Look up `compilerOptions.warningFilter` inside a top-level config
/// object.
fn warning_filter_in_object<'a>(obj: &'a ObjectExpression<'a>) -> Option<ConfigEntry<'a>> {
    lookup_object_entry(compiler_options_in_object(obj)?, "warningFilter")
}

/// Recognise `(w) => …` / `function (w) { … }` / `warningFilter(w) { … }`
/// and pull the first parameter's name.
fn filter_param_name<'a>(entry: &ConfigEntry<'a>) -> Option<&'a str> {
    match entry {
        ConfigEntry::Value(Expression::ArrowFunctionExpression(af)) => {
            first_param_name(&af.params.items)
        }
        ConfigEntry::Value(Expression::FunctionExpression(fe)) => {
            first_param_name(&fe.params.items)
        }
        ConfigEntry::Method(f) => first_param_name(&f.params.items),
        ConfigEntry::Value(_) => None,
    }
}

fn first_param_name<'a>(params: &'a [FormalParameter<'a>]) -> Option<&'a str> {
    let p = params.first()?;
    match &p.pattern {
        oxc_ast::ast::BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

/// Analyse the callback body. Arrow with expression body is the
/// common case; block body is supported for `if/return` shapes.
fn analyse_filter_body<'a>(
    entry: &ConfigEntry<'a>,
    param: &str,
    source: &str,
) -> WarningFilterPlan {
    let function = match entry {
        ConfigEntry::Value(Expression::ArrowFunctionExpression(af)) => {
            return analyse_arrow(af, param, source);
        }
        ConfigEntry::Value(Expression::FunctionExpression(fe)) => &**fe,
        ConfigEntry::Method(f) => *f,
        ConfigEntry::Value(_) => {
            return WarningFilterPlan::partial("filter is not a function expression");
        }
    };
    match &function.body {
        Some(body) => analyse_block(body, param, source),
        None => WarningFilterPlan::partial("function expression with no body"),
    }
}

fn analyse_arrow<'a>(
    af: &'a ArrowFunctionExpression<'a>,
    param: &str,
    source: &str,
) -> WarningFilterPlan {
    // A concise body (`(w) => !ignore.includes(w.code)`) carries the
    // expression directly; a braced body is a block to walk.
    match &af.body {
        ArrowFunctionBody::FunctionBody(block) => analyse_block(block, param, source),
        other => match other.as_expression() {
            Some(expr) => from_keep_expr(expr, param, source),
            None => WarningFilterPlan::partial("empty arrow body"),
        },
    }
}

fn analyse_block<'a>(block: &'a FunctionBody<'a>, param: &str, source: &str) -> WarningFilterPlan {
    analyse_block_stmt(&block.statements, param, source)
}

/// Walk a block body. Model: accumulate DropRules from each `if (X)
/// return false;` clause, and record `const ignore = [...]` arrays so
/// a trailing `return !ignore.includes(w.code)` can resolve them.
///
/// Keep-style `if (COND) return true;` statements can't be modelled
/// (we only translate drop rules), and they SHIELD everything after
/// them: at runtime the keep-if executes first, so a warning matching
/// both the keep-if and a later drop source is KEPT — translating that
/// later drop would over-suppress. Once a keep-if is seen, any
/// subsequent drop source (drop-if, blocklist return, keep-expr
/// return, or a `return false` default, which drops everything the
/// keep-ifs don't keep) degrades the plan to partial/unknown —
/// conservative keep-all with the stderr notice, never over-drop.
fn analyse_block_stmt<'a>(
    stmts: &'a [Statement<'a>],
    param: &str,
    source: &str,
) -> WarningFilterPlan {
    let mut rules: Vec<DropRule> = Vec::new();
    let mut arrays: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    let mut partial = false;
    let mut excerpt: Option<String> = None;
    // Source text of the first keep-if seen — doubles as the "a keep-if
    // shields later drops" flag and as the partial-notice excerpt.
    let mut keep_if: Option<String> = None;
    for stmt in stmts {
        match stmt {
            Statement::VariableDeclaration(vd) => {
                if let Some((name, list)) = extract_string_array_const(vd) {
                    arrays.insert(name, list);
                }
            }
            Statement::IfStatement(is) => match classify_if(is, param) {
                IfOutcome::DropWhenCondTrue(mut inner) => {
                    if keep_if.is_some() {
                        partial = true;
                        if excerpt.is_none() {
                            excerpt = keep_if.clone();
                        }
                    } else {
                        rules.append(&mut inner);
                    }
                }
                IfOutcome::Unhandled => {
                    partial = true;
                    if excerpt.is_none() {
                        excerpt = Some(source_slice(source, is.span.start, is.span.end));
                    }
                }
                IfOutcome::NoEffect => {
                    if keep_if.is_none() {
                        keep_if = Some(source_slice(source, is.span.start, is.span.end));
                    }
                }
            },
            Statement::ReturnStatement(ret) => {
                if let Some(arg) = &ret.argument {
                    // Evaluate as constant first.
                    if let Some(b) = constant_bool(arg) {
                        let mut out = WarningFilterPlan {
                            rules,
                            partial,
                            constant: None,
                            unrecognised_excerpt: excerpt,
                        };
                        // A `return false` default drops everything not
                        // explicitly kept. With no keep-ifs there IS
                        // nothing kept — the filter is constant-false
                        // (drop all; any drop-ifs above are a subset).
                        // With keep-ifs the kept subset is unmodelled →
                        // unknown, keep-all + notice.
                        if !b {
                            if let Some(k) = keep_if {
                                out.partial = true;
                                if out.unrecognised_excerpt.is_none() {
                                    out.unrecognised_excerpt = Some(k);
                                }
                            } else {
                                out.constant = Some(false);
                            }
                        }
                        return out;
                    }
                    if keep_if.is_some() {
                        // Preceding keep-if shields this return's drops.
                        partial = true;
                        if excerpt.is_none() {
                            excerpt = keep_if.clone();
                        }
                    } else if let Some(drops) = try_blocklist_return(arg, param, &arrays) {
                        // `return !ignore.includes(w.code)` shape.
                        rules.extend(drops);
                    } else {
                        // Re-evaluate as a keep-expr.
                        let sub = from_keep_expr(arg, param, source);
                        rules.extend(sub.rules);
                        if sub.partial {
                            partial = true;
                            if excerpt.is_none() {
                                excerpt = sub.unrecognised_excerpt;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    WarningFilterPlan {
        rules,
        partial,
        constant: None,
        unrecognised_excerpt: excerpt,
    }
}

enum IfOutcome {
    /// When the `if` condition holds, drop; translate to these rules.
    DropWhenCondTrue(Vec<DropRule>),
    /// The `if` either doesn't touch drops OR handles
    /// accept-cases we don't need to model.
    NoEffect,
    /// Unrecognised shape.
    Unhandled,
}

/// Classify `if (COND) return BOOL;` statements. Recognised shapes:
///   - `if (w.code === 'x') return false;` → drop code 'x'
///   - `if (COND) return true;`             → no-effect for drops
fn classify_if<'a>(is: &'a IfStatement<'a>, param: &str) -> IfOutcome {
    let Statement::ReturnStatement(ret) = &is.consequent else {
        return IfOutcome::Unhandled;
    };
    let Some(arg) = &ret.argument else {
        return IfOutcome::Unhandled;
    };
    let Some(b) = constant_bool(arg) else {
        return IfOutcome::Unhandled;
    };
    if b {
        // `if (COND) return true;` — semantically "keep if COND" which
        // doesn't add drops. If the callback has a mix of keep/drop
        // ifs we can't cleanly translate — flag that.
        return IfOutcome::NoEffect;
    }
    // `if (COND) return false;` — drop when COND is true.
    match drop_rules_from_drop_cond(&is.test, param) {
        Some(rules) => IfOutcome::DropWhenCondTrue(rules),
        None => IfOutcome::Unhandled,
    }
}

/// Translate a `(w) => EXPR` keep-expression into drop rules. A keep
/// expression returns `true` when the warning should be kept, so its
/// negation is the drop condition. We normalise via boolean algebra:
///   `!A && !B`      → drop if A OR B
///   `!A`            → drop if A
///   `A && B`        → keep both; no drops unless the leaves decode
///                      to drops (uncommon — usually for keep-case logic)
fn from_keep_expr<'a>(expr: &'a Expression<'a>, param: &str, source: &str) -> WarningFilterPlan {
    match drop_rules_from_keep_cond(expr, param) {
        Some(rules) => WarningFilterPlan {
            rules,
            partial: false,
            constant: None,
            unrecognised_excerpt: None,
        },
        None => {
            if let Some(b) = constant_bool(expr) {
                return WarningFilterPlan {
                    rules: Vec::new(),
                    partial: false,
                    constant: Some(b),
                    unrecognised_excerpt: None,
                };
            }
            WarningFilterPlan {
                rules: Vec::new(),
                partial: true,
                constant: None,
                unrecognised_excerpt: Some(source_slice(
                    source,
                    expr.span().start,
                    expr.span().end,
                )),
            }
        }
    }
}

/// Keep-condition → drop rules (negate the keep condition).
fn drop_rules_from_keep_cond<'a>(expr: &'a Expression<'a>, param: &str) -> Option<Vec<DropRule>> {
    match expr {
        Expression::ParenthesizedExpression(p) => drop_rules_from_keep_cond(&p.expression, param),
        Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
            // `!X`  → keep when X is false  → drop when X is true.
            drop_rules_from_drop_cond(&u.argument, param)
        }
        Expression::LogicalExpression(le) if le.operator == LogicalOperator::And => {
            // `A && B` — both must keep. Drop if A fails OR B fails.
            let a = drop_rules_from_keep_cond(&le.left, param)?;
            let b = drop_rules_from_keep_cond(&le.right, param)?;
            Some([a, b].concat())
        }
        Expression::BinaryExpression(be)
            if matches!(
                be.operator,
                BinaryOperator::StrictInequality | BinaryOperator::Inequality
            ) =>
        {
            // `w.code !== 'x'` — keep when code != x  → drop when code == x.
            translate_equality(&be.left, &be.right, param).map(|r| vec![r])
        }
        _ => None,
    }
}

/// Direct drop-condition expression (what sits inside an `if (X)
/// return false;`).
fn drop_rules_from_drop_cond<'a>(expr: &'a Expression<'a>, param: &str) -> Option<Vec<DropRule>> {
    match expr {
        Expression::ParenthesizedExpression(p) => drop_rules_from_drop_cond(&p.expression, param),
        Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
            // `!X` — negated drop condition. Negating again flips us
            // back to the keep-cond path.
            drop_rules_from_keep_cond(&u.argument, param)
        }
        Expression::LogicalExpression(le) if le.operator == LogicalOperator::Or => {
            // `A || B` as drop-cond: drop if either holds.
            let a = drop_rules_from_drop_cond(&le.left, param)?;
            let b = drop_rules_from_drop_cond(&le.right, param)?;
            Some([a, b].concat())
        }
        Expression::LogicalExpression(le) if le.operator == LogicalOperator::And => {
            // `A && B` as drop-cond — would require intersection. We
            // can't collapse to a single rule reliably; give up.
            None
        }
        Expression::BinaryExpression(be)
            if matches!(
                be.operator,
                BinaryOperator::StrictEquality | BinaryOperator::Equality
            ) =>
        {
            // `w.code === 'x'` → drop when code == x.
            translate_equality(&be.left, &be.right, param).map(|r| vec![r])
        }
        Expression::CallExpression(ce) => translate_call_drop(ce, param),
        Expression::ChainExpression(ch) => match &ch.expression {
            ChainElement::CallExpression(ce) => translate_call_drop(ce, param),
            _ => None,
        },
        _ => None,
    }
}

/// Match `w.code === 'x'` or `w.code !== 'x'`.
fn translate_equality<'a>(
    left: &'a Expression<'a>,
    right: &'a Expression<'a>,
    param: &str,
) -> Option<DropRule> {
    // Handle either ordering.
    if let Some(name) = member_access(left, param)
        && let Some(s) = string_literal(right)
    {
        return match name {
            "code" => Some(DropRule::CodeEquals(s.to_string())),
            _ => None,
        };
    }
    if let Some(name) = member_access(right, param)
        && let Some(s) = string_literal(left)
    {
        return match name {
            "code" => Some(DropRule::CodeEquals(s.to_string())),
            _ => None,
        };
    }
    None
}

/// Detect `w.code.startsWith('x')` / `w.code.includes('x')` /
/// `w.filename?.includes('x')` / `['x','y'].includes(w.code)`.
/// The array-includes shape expands to multiple rules.
fn translate_call_drop<'a>(ce: &'a CallExpression<'a>, param: &str) -> Option<Vec<DropRule>> {
    let Expression::StaticMemberExpression(sme) = &ce.callee else {
        return None;
    };
    let method = sme.property.name.as_str();
    let arg = ce.arguments.first().and_then(|a| a.as_expression());
    match &sme.object {
        // `w.code.X('arg')`
        Expression::StaticMemberExpression(lhs)
            if is_warning_member(&lhs.object, param) && lhs.property.name == "code" =>
        {
            let arg = arg?;
            let s = string_literal(arg)?;
            let rule = match method {
                "startsWith" => DropRule::CodePrefix(s.to_string()),
                "includes" => DropRule::CodeSubstring(s.to_string()),
                "endsWith" => DropRule::CodeSuffix(s.to_string()),
                _ => return None,
            };
            Some(vec![rule])
        }
        // `w.filename.X('arg')`
        Expression::StaticMemberExpression(lhs)
            if is_warning_member(&lhs.object, param) && lhs.property.name == "filename" =>
        {
            if method == "includes"
                && let Some(arg) = arg
                && let Some(s) = string_literal(arg)
            {
                return Some(vec![DropRule::FilenameContains(s.to_string())]);
            }
            None
        }
        // Optional-chain: `w.filename?.X('arg')`
        Expression::ChainExpression(ch) => {
            if let ChainElement::StaticMemberExpression(lhs) = &ch.expression
                && is_warning_member(&lhs.object, param)
                && lhs.property.name == "filename"
                && method == "includes"
                && let Some(arg) = arg
                && let Some(s) = string_literal(arg)
            {
                return Some(vec![DropRule::FilenameContains(s.to_string())]);
            }
            None
        }
        // `['a','b'].includes(w.code)`
        Expression::ArrayExpression(arr) if method == "includes" => {
            let arg = arg?;
            let name = member_access(arg, param)?;
            if name != "code" {
                return None;
            }
            let list = string_list_of_array(arr)?;
            Some(list.into_iter().map(DropRule::CodeEquals).collect())
        }
        _ => None,
    }
}

/// `return !ignore.includes(w.code);` where `ignore` is a known array.
fn try_blocklist_return<'a>(
    expr: &'a Expression<'a>,
    param: &str,
    arrays: &std::collections::HashMap<String, Vec<String>>,
) -> Option<Vec<DropRule>> {
    let Expression::UnaryExpression(u) = expr else {
        return None;
    };
    if u.operator != UnaryOperator::LogicalNot {
        return None;
    }
    let Expression::CallExpression(ce) = &u.argument else {
        return None;
    };
    let Expression::StaticMemberExpression(sme) = &ce.callee else {
        return None;
    };
    if sme.property.name != "includes" {
        return None;
    }
    let Expression::Identifier(id) = &sme.object else {
        return None;
    };
    let list = arrays.get(id.name.as_str())?;
    let arg = ce.arguments.first().and_then(|a| a.as_expression())?;
    let name = member_access(arg, param)?;
    if name != "code" {
        return None;
    }
    Some(list.iter().cloned().map(DropRule::CodeEquals).collect())
}

/// Extract `const NAME = ['a','b',...];` — used for the blocklist
/// pattern where a local array is checked in the return.
fn extract_string_array_const<'a>(
    vd: &'a VariableDeclaration<'a>,
) -> Option<(String, Vec<String>)> {
    let d = vd.declarations.first()?;
    let oxc_ast::ast::BindingPattern::BindingIdentifier(id) = &d.id else {
        return None;
    };
    let init = d.init.as_ref()?;
    let arr = match init {
        Expression::ArrayExpression(a) => a,
        _ => return None,
    };
    let list = string_list_of_array(arr)?;
    Some((id.name.to_string(), list))
}

fn string_list_of_array<'a>(arr: &'a ArrayExpression<'a>) -> Option<Vec<String>> {
    let mut out = Vec::with_capacity(arr.elements.len());
    for el in &arr.elements {
        let ArrayExpressionElement::StringLiteral(s) = el else {
            return None;
        };
        out.push(s.value.as_str()?.to_string());
    }
    Some(out)
}

/// Is `expr` the callback parameter (bare identifier)?
fn is_warning_member<'a>(expr: &'a Expression<'a>, param: &str) -> bool {
    matches!(expr, Expression::Identifier(id) if id.name == param)
}

/// `w.code` / `w.filename` → Some("code" | "filename"). Returns None
/// for other member accesses.
fn member_access<'a>(expr: &'a Expression<'a>, param: &str) -> Option<&'a str> {
    match expr {
        Expression::StaticMemberExpression(sme) if is_warning_member(&sme.object, param) => {
            Some(sme.property.name.as_str())
        }
        _ => None,
    }
}

fn string_literal<'a>(expr: &'a Expression<'a>) -> Option<&'a str> {
    match expr {
        Expression::StringLiteral(s) => s.value.as_str(),
        Expression::TemplateLiteral(tl) if tl.expressions.is_empty() && tl.quasis.len() == 1 => {
            tl.quasis[0].value.cooked.map_or(Some(""), |c| c.as_str())
        }
        _ => None,
    }
}

fn constant_bool<'a>(expr: &'a Expression<'a>) -> Option<bool> {
    match expr {
        Expression::BooleanLiteral(b) => Some(b.value),
        _ => None,
    }
}

fn source_slice(source: &str, start: u32, end: u32) -> String {
    let s = start as usize;
    let e = (end as usize).min(source.len());
    if s >= e {
        return String::new();
    }
    source[s..e].chars().take(120).collect()
}

use oxc_span::GetSpan;

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(src: &str) -> WarningFilterPlan {
        // Unique path per call so parallel tests don't race.
        let name = format!("svelte.config.{}.mjs", std::process::id());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, src).unwrap();
        analyse(&path).warning_filter_plan
    }

    fn forced_runes(src: &str) -> Option<bool> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("svelte.config.mjs");
        std::fs::write(&path, src).unwrap();
        analyse(&path).runes
    }

    fn vite_summary(src: &str) -> Option<SvelteConfigSummary> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vite.config.ts");
        std::fs::write(&path, src).unwrap();
        analyse_vite_config(&path)
    }

    #[test]
    fn duplicate_config_keys_take_the_last_value() {
        assert_eq!(
            forced_runes(
                "export default { compilerOptions: { runes: false }, compilerOptions: { runes: true } };"
            ),
            Some(true)
        );
        assert_eq!(
            forced_runes(
                "export default { compilerOptions: { runes: true }, compilerOptions: { runes: false } };"
            ),
            Some(false)
        );
    }

    #[test]
    fn computed_config_keys_with_static_names_are_read() {
        assert_eq!(
            forced_runes("export default { [`compilerOptions`]: { ['runes']: true } };"),
            Some(true)
        );
    }

    #[test]
    fn vite_sveltekit_inline_warning_filter() {
        let s = vite_summary(
            r#"
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';
export default defineConfig({
  plugins: [sveltekit({
    compilerOptions: { warningFilter: (w) => w.code !== 'state_referenced_locally' }
  })]
});
"#,
        )
        .expect("inline sveltekit options must be analysed");
        assert!(!s.warning_filter_plan.partial);
        assert_eq!(
            s.warning_filter_plan.rules,
            vec![DropRule::CodeEquals("state_referenced_locally".into())]
        );
    }

    #[test]
    fn vite_sveltekit_inline_kit_files_and_namespace() {
        // In the inline plugin form the `kit` fields spread to the top
        // level, so `files` sits beside `compilerOptions` (not under a
        // `kit` key).
        let s = vite_summary(
            r#"
import { sveltekit } from '@sveltejs/kit/vite';
export default {
  plugins: [sveltekit({
    compilerOptions: { runes: true },
    files: { params: 'src/lib/params' }
  })]
};
"#,
        )
        .expect("inline sveltekit options must be analysed");
        assert_eq!(s.runes, Some(true));
        assert_eq!(s.kit_files_settings.params_path, "src/lib/params");
    }

    #[test]
    fn vite_bare_sveltekit_no_options_falls_back() {
        // `sveltekit()` with no inline options → the plugin would load
        // svelte.config.js at runtime; statically we can't, so we return
        // None and the caller falls back to svelte.config.js.
        assert!(
            vite_summary(
                "import { sveltekit } from '@sveltejs/kit/vite';\nexport default { plugins: [sveltekit()] };"
            )
            .is_none()
        );
    }

    #[test]
    fn vite_plain_svelte_plugin_extracts_compiler_options_only() {
        // Non-Kit project: the bare `svelte()` plugin carries
        // compilerOptions but no `files`.
        let s = vite_summary(
            r#"
import { svelte } from '@sveltejs/vite-plugin-svelte';
export default {
  plugins: [svelte({
    compilerOptions: { runes: true },
    files: { params: 'ignored' }
  })]
};
"#,
        )
        .expect("inline svelte plugin options must be analysed");
        assert_eq!(s.runes, Some(true));
        // `files` is a Kit-only concept — the bare svelte plugin's
        // `files` (if any) is not read as kit.files.
        assert_eq!(
            s.kit_files_settings,
            crate::svelte_config::KitFilesSettings::default()
        );
    }

    #[test]
    fn vite_no_svelte_plugin_returns_none() {
        assert!(
            vite_summary(
                "import react from '@vitejs/plugin-react';\nexport default { plugins: [react()] };"
            )
            .is_none()
        );
        // No plugins array at all.
        assert!(vite_summary("export default { server: { port: 3000 } };").is_none());
    }

    #[test]
    fn find_vite_config_probes_workspace() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(find_vite_config(dir.path()), None);
        let p = dir.path().join("vite.config.ts");
        std::fs::write(&p, "export default {};").unwrap();
        assert_eq!(find_vite_config(dir.path()), Some(p));
    }

    #[test]
    fn find_svelte_config_probes_workspace_only_not_ancestors() {
        // Mirror upstream's `traverse: false`: a config in an ANCESTOR
        // of the workspace must NOT be picked up. Layout:
        //   root/svelte.config.js   (ancestor — must be ignored)
        //   root/app/               (workspace — no config)
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("svelte.config.js"), "export default {};").unwrap();
        let app = root.path().join("app");
        std::fs::create_dir(&app).unwrap();

        // Config-less workspace → None, even though an ancestor has one.
        assert_eq!(find_svelte_config(&app), None);

        // A config IN the workspace dir is found.
        let local = app.join("svelte.config.js");
        std::fs::write(&local, "export default {};").unwrap();
        assert_eq!(find_svelte_config(&app), Some(local));
    }

    #[test]
    fn config_resolver_nearest_config_wins_root_is_fallback() {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path().to_path_buf();
        let app = root.join("packages/app");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::create_dir_all(root.join("lib")).unwrap();
        std::fs::write(
            app.join("svelte.config.js"),
            "export default { compilerOptions: { runes: true, warningFilter: (w) => !w.code.startsWith('a11y_') } };",
        )
        .unwrap();

        let mut resolver =
            ConfigResolver::new(root.clone(), ResolvedConfig::default(), false, false);
        let nested_file = app.join("src/App.svelte");
        let root_file = root.join("lib/Root.svelte");
        resolver.prime([&nested_file, &root_file]);

        // Nearest config (packages/app) wins for files under it…
        let nested = resolver.for_path(&nested_file);
        assert_eq!(nested.runes, Some(true));
        assert!(
            nested
                .warning_filter_plan
                .should_drop("a11y_missing_attribute", None)
        );
        // …and it REPLACES the root config outright (no merging).
        let at_root = resolver.for_path(&root_file);
        assert_eq!(at_root.runes, None);
        assert!(
            !at_root
                .warning_filter_plan
                .should_drop("a11y_missing_attribute", None)
        );
        // Unprimed paths fall back to the root config.
        let stray = root.join("never/primed/X.svelte");
        assert_eq!(resolver.for_path(&stray).runes, None);
    }

    #[test]
    fn config_resolver_walks_up_to_nearest_ancestor_below_root() {
        // Config sits at packages/app; the file is two levels deeper.
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path().to_path_buf();
        let deep = root.join("packages/app/src/lib/deep");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(
            root.join("packages/app/svelte.config.js"),
            "export default { compilerOptions: { runes: true } };",
        )
        .unwrap();

        let mut resolver = ConfigResolver::new(root, ResolvedConfig::default(), false, false);
        let file = deep.join("Deep.svelte");
        resolver.prime([&file]);
        assert_eq!(resolver.for_path(&file).runes, Some(true));
    }

    #[test]
    fn config_resolver_explicit_config_ignores_nested() {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path().to_path_buf();
        let app = root.join("packages/app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(
            app.join("svelte.config.js"),
            "export default { compilerOptions: { runes: true } };",
        )
        .unwrap();

        // --config pins the root resolution for every file.
        let mut resolver = ConfigResolver::new(
            root,
            ResolvedConfig {
                warning_filter_plan: WarningFilterPlan::default(),
                runes: Some(false),
                ..ResolvedConfig::default()
            },
            true,
            true,
        );
        let file = app.join("App.svelte");
        resolver.prime([&file]);
        assert_eq!(resolver.for_path(&file).runes, Some(false));
    }

    #[test]
    fn config_resolver_searches_above_a_workspace_without_config() {
        // The workspace (packages/app) has no config of its own; the
        // nearest one is two levels up.
        let ws = tempfile::tempdir().unwrap();
        let top = ws.path().to_path_buf();
        let app = top.join("packages/app");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::write(
            top.join("svelte.config.js"),
            "export default { compilerOptions: { runes: true } };",
        )
        .unwrap();
        let file = app.join("src/A.svelte");

        let mut resolver =
            ConfigResolver::new(app.clone(), ResolvedConfig::default(), false, false);
        resolver.prime([&file]);
        assert_eq!(resolver.for_path(&file).runes, Some(true));

        // A workspace with its own config ends the search there.
        let mut resolver = ConfigResolver::new(app, ResolvedConfig::default(), false, true);
        resolver.prime([&file]);
        assert_eq!(resolver.for_path(&file).runes, None);
    }

    #[test]
    fn config_resolver_searches_above_a_vite_config_without_svelte_plugin() {
        // A monorepo package with its own vite.config but no Svelte
        // plugin takes the root svelte.config; one whose vite.config
        // registers the plugin (options unreadable) stops there.
        let ws = tempfile::tempdir().unwrap();
        let top = ws.path().to_path_buf();
        std::fs::write(
            top.join("svelte.config.js"),
            "export default { compilerOptions: { runes: true } };",
        )
        .unwrap();
        let plain = top.join("packages/plain");
        let kit = top.join("packages/kit");
        for dir in [&plain, &kit] {
            std::fs::create_dir_all(dir.join("src")).unwrap();
        }
        std::fs::write(
            plain.join("vite.config.ts"),
            "import { defineConfig } from 'vite';\nexport default defineConfig({ plugins: [] });",
        )
        .unwrap();
        std::fs::write(
            kit.join("vite.config.ts"),
            "import { sveltekit } from '@sveltejs/kit/vite';\nexport default { plugins: [sveltekit()] };",
        )
        .unwrap();
        let plain_file = plain.join("src/A.svelte");
        let kit_file = kit.join("src/A.svelte");

        let mut resolver = ConfigResolver::new(
            top.join("packages"),
            ResolvedConfig::default(),
            false,
            false,
        );
        resolver.prime([&plain_file, &kit_file]);
        assert_eq!(resolver.for_path(&plain_file).runes, Some(true));
        assert_eq!(resolver.for_path(&kit_file).runes, None);
    }

    #[test]
    fn kit_files_paths_are_taken_verbatim() {
        let s = summary_of(
            "export default { kit: { files: { params: './src/m/', hooks: { server: './src/hooks.server' } } } };",
        );
        assert!(!s.kit_files_unresolved);
        assert_eq!(s.kit_files_settings.params_path, "./src/m/");
        assert_eq!(s.kit_files_settings.server_hooks_path, "./src/hooks.server");
        assert_eq!(s.kit_files_settings.client_hooks_path, "src/hooks.client");
    }

    #[test]
    fn kit_files_string_hooks_keep_every_default() {
        // `files.hooks?.server` on a string is undefined.
        let s = summary_of("export default { kit: { files: { hooks: 'src/h' } } };");
        assert!(!s.kit_files_unresolved);
        assert_eq!(s.kit_files_settings, KitFilesSettings::default());
    }

    #[test]
    fn kit_files_top_level_files_wins_over_kit() {
        let s = summary_of(
            "export default { files: { params: 'a' }, kit: { files: { params: 'b' } } };",
        );
        assert_eq!(s.kit_files_settings.params_path, "a");
    }

    #[test]
    fn kit_files_computed_values_are_unresolved() {
        for src in [
            "import path from 'node:path';\nexport default { kit: { files: { params: path.join('src', 'm') } } };",
            "import { files } from './f.js';\nexport default { kit: { files } };",
            "const kit = { files: {} };\nexport default { kit: { ...kit } };",
            "export default makeConfig();",
        ] {
            assert!(summary_of(src).kit_files_unresolved, "{src}");
        }
        assert!(!summary_of("export default { compilerOptions: {} };").kit_files_unresolved);
    }

    #[test]
    fn kit_files_are_read_by_running_the_config() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("files.js"),
            "export const files = { params: ['src', 'matchers'].join('/'), hooks: { client: 'c' } };",
        )
        .unwrap();
        let path = dir.path().join("svelte.config.mjs");
        std::fs::write(
            &path,
            "import { files } from './files.js';\nconsole.log('noise');\nexport default { kit: { files } };",
        )
        .unwrap();
        // Without Node on the machine the static defaults stay.
        if std::process::Command::new("node")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let s = analyse_with_kit_files(&path);
        assert!(!s.kit_files_unresolved);
        assert_eq!(s.kit_files_settings.params_path, "src/matchers");
        assert_eq!(s.kit_files_settings.client_hooks_path, "c");
        assert_eq!(s.kit_files_settings.server_hooks_path, "src/hooks.server");

        // A config that throws while loading yields the defaults.
        std::fs::write(
            &path,
            "throw new Error('no');\nexport default { kit: { files } };",
        )
        .unwrap();
        assert_eq!(
            analyse_with_kit_files(&path).kit_files_settings,
            KitFilesSettings::default()
        );
    }

    fn summary_of(src: &str) -> SvelteConfigSummary {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("svelte.config.mjs");
        std::fs::write(&path, src).unwrap();
        analyse(&path)
    }

    #[test]
    fn script_preprocessors_that_transpile_typescript() {
        let transpiles = |src: &str| summary_of(src).ts_scripts_transpiled;
        let vite = "import { vitePreprocess } from '@sveltejs/vite-plugin-svelte';\n";
        assert!(!transpiles("export default {};"));
        assert!(!transpiles(&format!(
            "{vite}export default {{ preprocess: vitePreprocess() }};"
        )));
        assert!(!transpiles(&format!(
            "{vite}export default {{ preprocess: vitePreprocess({{ script: false }}) }};"
        )));
        assert!(transpiles(&format!(
            "{vite}export default {{ preprocess: vitePreprocess({{ script: true }}) }};"
        )));
        assert!(transpiles(&format!(
            "{vite}const pre = [vitePreprocess({{ script: true }})];\nexport default {{ preprocess: pre }};"
        )));
        assert!(transpiles(
            "import { vitePreprocess } from '@sveltejs/kit/vite';\nexport default { preprocess: [vitePreprocess({ script: true })] };"
        ));
        assert!(transpiles(
            "import sveltePreprocess from 'svelte-preprocess';\nexport default { preprocess: sveltePreprocess() };"
        ));
        assert!(!transpiles(
            "import sveltePreprocess from 'svelte-preprocess';\nexport default { preprocess: sveltePreprocess({ typescript: false }) };"
        ));
        assert!(transpiles(
            "export default { preprocess: { script: ({ content }) => ({ code: content }) } };"
        ));
        assert!(!transpiles(
            "import { mdsvex } from 'mdsvex';\nexport default { preprocess: [mdsvex()] };"
        ));
    }

    #[test]
    fn compiler_options_runes_boolean_extracted() {
        assert_eq!(
            summary_of("export default { compilerOptions: { runes: true } };").runes,
            Some(true)
        );
        assert_eq!(
            summary_of("export default { compilerOptions: { runes: false } };").runes,
            Some(false)
        );
        // Absent → auto-detect.
        assert_eq!(
            summary_of("export default { compilerOptions: {} };").runes,
            None
        );
        assert_eq!(summary_of("export default {};").runes, None);
        // Non-literal (can't be evaluated statically) → auto-detect.
        assert_eq!(
            summary_of("const flag = true;\nexport default { compilerOptions: { runes: flag } };")
                .runes,
            None
        );
    }

    #[test]
    fn vite_inline_plugin_runes_extracted() {
        let s = vite_summary(
            r#"
import { sveltekit } from '@sveltejs/kit/vite';
export default { plugins: [sveltekit({ compilerOptions: { runes: true } })] };
"#,
        )
        .expect("inline sveltekit options must be analysed");
        assert_eq!(s.runes, Some(true));
    }

    #[test]
    fn vite_function_form_define_config_is_read() {
        // Vite calls a function given to `defineConfig` for the config;
        // the object it returns holds the plugins.
        let plugins =
            "plugins: [sveltekit({ compilerOptions: { experimental: { async: true } } })]";
        for config in [
            format!("defineConfig(({{ mode }}) => {{\n  return {{ {plugins} }};\n}})"),
            format!("defineConfig(() => ({{ {plugins} }}))"),
            format!("defineConfig(async () => {{ return {{ {plugins} }}; }})"),
            format!("defineConfig(function () {{ return {{ {plugins} }}; }})"),
            format!("defineConfig(() => {{ const config = {{ {plugins} }}; return config; }})"),
        ] {
            let s = vite_summary(&format!(
                "import {{ sveltekit }} from '@sveltejs/kit/vite';\n\
                 import {{ defineConfig }} from 'vite';\n\
                 export default {config};\n"
            ));
            let s = s.unwrap_or_else(|| panic!("not read: {config}"));
            assert!(s.experimental_async, "{config}");
        }
    }

    #[test]
    fn stored_kit_files_last_until_a_source_changes() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("vite.config.js");
        let absent = dir.path().join("svelte.config.js");
        std::fs::write(&config, "export default {};").unwrap();
        let stored = dir.path().join("cache/kit-files.json");
        let settings = KitFilesSettings {
            params_path: "/w/src/matchers".into(),
            ..KitFilesSettings::default()
        };
        let sources = vec![
            (config.clone(), file_stamp(&config)),
            (absent.clone(), file_stamp(&absent)),
        ];
        store_kit_files(&stored, &sources, &settings);
        let read = stored_kit_files(&stored, &config).expect("unchanged sources");
        assert_eq!(read.params_path, "/w/src/matchers");
        assert_eq!(read.universal_hooks_path, settings.universal_hooks_path);

        // Stored for another config.
        assert!(stored_kit_files(&stored, &dir.path().join("vite.config.ts")).is_none());
        // A file that was absent appears.
        std::fs::write(&absent, "export default {};").unwrap();
        assert!(stored_kit_files(&stored, &config).is_none());
        std::fs::remove_file(&absent).unwrap();
        assert!(stored_kit_files(&stored, &config).is_some());
        // The config changes.
        std::fs::write(&config, "export default { plugins: [] };").unwrap();
        assert!(stored_kit_files(&stored, &config).is_none());
    }

    #[test]
    fn vite_function_form_with_two_returns_is_not_guessed() {
        let s = vite_summary(
            r#"
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';
export default defineConfig(({ mode }) => {
  if (mode === 'test') return { plugins: [] };
  return { plugins: [sveltekit({ compilerOptions: { experimental: { async: true } } })] };
});
"#,
        );
        assert!(s.is_none());
    }

    fn analyse_cjs(src: &str) -> SvelteConfigSummary {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("svelte.config.cjs");
        std::fs::write(&path, src).unwrap();
        analyse(&path)
    }

    #[test]
    fn cjs_module_exports_object_literal_is_analysed() {
        // CommonJS configs assign the config to `module.exports` instead
        // of `export default` — upstream's loadConfig executes the module
        // and Node maps module.exports to the imported default export.
        let s = analyse_cjs(
            r#"
module.exports = {
  compilerOptions: {
    runes: true,
    warningFilter: (w) => !w.code.startsWith('a11y_')
  },
  kit: { files: { params: 'src/matchers' } }
};
"#,
        );
        assert_eq!(
            s.warning_filter_plan.rules,
            vec![DropRule::CodePrefix("a11y_".into())]
        );
        assert!(!s.warning_filter_plan.partial);
        assert_eq!(s.kit_files_settings.params_path, "src/matchers");
        assert_eq!(s.runes, Some(true));
    }

    #[test]
    fn cjs_module_exports_named_const_is_analysed() {
        let s = analyse_cjs(
            r#"
const config = {
  compilerOptions: { warningFilter: (w) => w.code !== 'css_unused_selector' }
};
module.exports = config;
"#,
        );
        assert_eq!(
            s.warning_filter_plan.rules,
            vec![DropRule::CodeEquals("css_unused_selector".into())]
        );
    }

    #[test]
    fn cjs_unrelated_member_assignment_is_ignored() {
        // Only `module.exports = …` counts; other member assignments
        // must not be mistaken for the config object.
        let s = analyse_cjs(
            r#"
const cache = {};
cache.exports = { compilerOptions: { runes: true } };
module.other = { compilerOptions: { runes: true } };
"#,
        );
        assert_eq!(s.runes, None);
        assert!(s.warning_filter_plan.rules.is_empty());
    }

    #[test]
    fn equals_code_drops_single() {
        let p = plan(
            r#"
export default {
  compilerOptions: {
    warningFilter: (w) => w.code !== 'state_referenced_locally'
  }
};
"#,
        );
        assert!(!p.partial);
        assert_eq!(
            p.rules,
            vec![DropRule::CodeEquals("state_referenced_locally".into())]
        );
    }

    #[test]
    fn starts_with_a11y() {
        let p = plan(
            r#"
export default {
  compilerOptions: {
    warningFilter: (w) => !w.code.startsWith('a11y_')
  }
};
"#,
        );
        assert_eq!(p.rules, vec![DropRule::CodePrefix("a11y_".into())]);
    }

    #[test]
    fn node_modules_filename_drop() {
        let p = plan(
            r#"
export default {
  compilerOptions: {
    warningFilter: (w) => !w.filename?.includes('node_modules') && !w.code.startsWith('a11y')
  }
};
"#,
        );
        assert!(
            p.rules
                .contains(&DropRule::FilenameContains("node_modules".into()))
        );
        assert!(p.rules.contains(&DropRule::CodePrefix("a11y".into())));
    }

    #[test]
    fn block_body_if_return_false() {
        let p = plan(
            r#"
export default {
  compilerOptions: {
    warningFilter: (w) => {
      if (w.code === 'state_referenced_locally') return false;
      return true;
    }
  }
};
"#,
        );
        assert_eq!(
            p.rules,
            vec![DropRule::CodeEquals("state_referenced_locally".into())]
        );
    }

    #[test]
    fn named_const_export() {
        let p = plan(
            r#"
const config = {
  compilerOptions: {
    warningFilter: (w) => w.code !== 'x'
  }
};
export default config;
"#,
        );
        assert_eq!(p.rules, vec![DropRule::CodeEquals("x".into())]);
    }

    #[test]
    fn constant_filter_false_drops_all() {
        let p = plan(
            r#"
export default {
  compilerOptions: {
    warningFilter: (w) => false
  }
};
"#,
        );
        assert_eq!(p.constant, Some(false));
        assert!(p.should_drop("anything", None));
    }

    #[test]
    fn allowlist_keep_if_then_return_false_is_unknown_not_constant() {
        // `if (COND) return true; return false;` keeps COND-matching
        // warnings at runtime. We don't model keep-rules, so the plan
        // must fall back to unknown (partial, keep everything) — NOT
        // constant-false, which would drop the warnings the user's
        // filter explicitly keeps.
        let p = plan(
            r#"
export default {
  compilerOptions: {
    warningFilter: (w) => {
      if (w.code.startsWith('a11y_')) return true;
      return false;
    }
  }
};
"#,
        );
        assert_eq!(p.constant, None);
        assert!(p.partial);
        assert!(p.rules.is_empty());
        assert!(!p.should_drop("a11y_click_events_have_key_events", None));
        // Conservative: unknown filters keep everything (stderr notice
        // + --compiler-warnings escape hatch), never over-drop.
        assert!(!p.should_drop("css_unused_selector", None));
    }

    #[test]
    fn drop_if_then_return_false_stays_constant_false() {
        // With only drop-ifs before it, a trailing `return false`
        // genuinely drops every warning — the collected rules are a
        // subset of "drop all", so constant-false is exact.
        let p = plan(
            r#"
export default {
  compilerOptions: {
    warningFilter: (w) => {
      if (w.code === 'x') return false;
      return false;
    }
  }
};
"#,
        );
        assert_eq!(p.constant, Some(false));
        assert!(p.should_drop("anything", None));
    }

    #[test]
    fn drop_if_after_keep_if_is_shielded_and_partial() {
        // `if (A) return true; if (B) return false; return true;` — a
        // warning matching BOTH A and B is kept at runtime (A executes
        // first), so translating B into a drop rule would over-drop.
        let p = plan(
            r#"
export default {
  compilerOptions: {
    warningFilter: (w) => {
      if (w.code.startsWith('a11y_')) return true;
      if (w.code === 'css_unused_selector') return false;
      return true;
    }
  }
};
"#,
        );
        assert!(p.partial);
        assert!(p.rules.is_empty());
        assert!(!p.should_drop("css_unused_selector", None));
    }

    #[test]
    fn drop_if_before_keep_if_keeps_the_drop_rule() {
        // Drops that precede the first keep-if execute before it at
        // runtime, so they translate exactly.
        let p = plan(
            r#"
export default {
  compilerOptions: {
    warningFilter: (w) => {
      if (w.code === 'css_unused_selector') return false;
      if (w.code.startsWith('a11y_')) return true;
      return true;
    }
  }
};
"#,
        );
        assert!(!p.partial);
        assert_eq!(
            p.rules,
            vec![DropRule::CodeEquals("css_unused_selector".into())]
        );
    }

    #[test]
    fn blocklist_return_after_keep_if_is_shielded_and_partial() {
        // `if (A) return true; return !ignore.includes(w.code);` — the
        // keep-if shields ignore-list members matching A.
        let p = plan(
            r#"
export default {
  compilerOptions: {
    warningFilter: (w) => {
      if (w.code.startsWith('a11y_')) return true;
      const ignore = ['a11y_no_static_element_interactions', 'css_unused_selector'];
      return !ignore.includes(w.code);
    }
  }
};
"#,
        );
        assert!(p.partial);
        assert!(p.rules.is_empty());
        assert!(!p.should_drop("a11y_no_static_element_interactions", None));
    }

    #[test]
    fn unrecognised_callback_partial() {
        let p = plan(
            r#"
export default {
  compilerOptions: {
    warningFilter: (w) => someFn(w)
  }
};
"#,
        );
        assert!(p.partial);
        assert!(p.rules.is_empty());
        // No filter should apply when partial with no rules.
        assert!(!p.should_drop("any_code", None));
    }

    #[test]
    fn no_filter_empty_plan() {
        let p = plan(
            r#"
export default { compilerOptions: {} };
"#,
        );
        assert!(p.rules.is_empty());
        assert!(!p.partial);
    }

    #[test]
    fn should_drop_matches() {
        let p = WarningFilterPlan {
            rules: vec![
                DropRule::CodePrefix("a11y_".into()),
                DropRule::CodeEquals("css_unused_selector".into()),
                DropRule::FilenameContains("node_modules".into()),
            ],
            ..Default::default()
        };
        assert!(p.should_drop("a11y_anything", None));
        assert!(p.should_drop("css_unused_selector", None));
        assert!(!p.should_drop("state_referenced_locally", None));
        assert!(p.should_drop(
            "state_referenced_locally",
            Some(Path::new("/app/node_modules/pkg/Foo.svelte"))
        ));
    }

    #[test]
    fn vite_config_extracts_static_compiler_options_json() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("vite.config.ts");
        std::fs::write(
            &cfg,
            r#"
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';
export default defineConfig({
  plugins: [
    sveltekit({
      compilerOptions: {
        experimental: { async: true },
        runes: true,
        warningFilter: (w) => w.code !== 'a11y_missing_attribute'
      }
    })
  ]
});
"#,
        )
        .unwrap();
        let summary = analyse_vite_config(&cfg).expect("vite config parsed");
        assert_eq!(
            summary.bridge.compiler_options,
            Some(serde_json::json!({
                "experimental": { "async": true },
                "runes": true
            }))
        );
    }

    #[test]
    fn vite_config_svelte_plugin_extracts_static_compiler_options_json() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = tmp.path().join("vite.config.ts");
        std::fs::write(
            &cfg,
            r#"
import { svelte } from '@sveltejs/vite-plugin-svelte';
export default {
  plugins: [
    svelte({
      compilerOptions: {
        experimental: { async: true }
      }
    })
  ]
};
"#,
        )
        .unwrap();
        let summary = analyse_vite_config(&cfg).expect("vite config parsed");
        assert_eq!(
            summary.bridge.compiler_options,
            Some(serde_json::json!({ "experimental": { "async": true } }))
        );
    }

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn svelte_plugin_options_merge_over_svelte_config() {
        let tmp = tempfile::tempdir().unwrap();
        let base = write(
            tmp.path(),
            "svelte.config.js",
            "import { vitePreprocess } from '@sveltejs/vite-plugin-svelte';\nexport default { preprocess: vitePreprocess(), compilerOptions: { experimental: { async: true } } };\n",
        );
        let cfg = write(
            tmp.path(),
            "vite.config.ts",
            "import { svelte } from '@sveltejs/vite-plugin-svelte';\nexport default { plugins: [svelte({ compilerOptions: { runes: true } })] };\n",
        );
        let summary = analyse_vite_config(&cfg).expect("vite config parsed");
        assert!(summary.experimental_async);
        assert_eq!(summary.runes, Some(true));
        assert!(summary.preprocess_configured);
        assert_eq!(summary.bridge.svelte_config, Some(base));
        assert_eq!(
            summary.bridge.compiler_options,
            Some(serde_json::json!({ "runes": true }))
        );
    }

    #[test]
    fn svelte_plugin_inline_setting_wins_over_svelte_config() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            "svelte.config.js",
            "export default { compilerOptions: { runes: false, experimental: { async: true } } };\n",
        );
        let cfg = write(
            tmp.path(),
            "vite.config.ts",
            "import { svelte } from '@sveltejs/vite-plugin-svelte';\nexport default { plugins: [svelte({ compilerOptions: { runes: true, experimental: { async: false } } })] };\n",
        );
        let summary = analyse_vite_config(&cfg).expect("vite config parsed");
        assert!(!summary.experimental_async);
        assert_eq!(summary.runes, Some(true));
    }

    #[test]
    fn svelte_plugin_config_file_false_skips_svelte_config() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            "svelte.config.js",
            "export default { compilerOptions: { experimental: { async: true } } };\n",
        );
        let cfg = write(
            tmp.path(),
            "vite.config.ts",
            "import { svelte } from '@sveltejs/vite-plugin-svelte';\nexport default { plugins: [svelte({ configFile: false, compilerOptions: { runes: true } })] };\n",
        );
        let summary = analyse_vite_config(&cfg).expect("vite config parsed");
        assert!(!summary.experimental_async);
        assert_eq!(summary.bridge.svelte_config, None);
    }

    #[test]
    fn svelte_plugin_named_config_file_is_merged() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("cfg")).unwrap();
        let base = write(
            &tmp.path().join("cfg"),
            "custom.js",
            "export default { compilerOptions: { experimental: { async: true } } };\n",
        );
        let cfg = write(
            tmp.path(),
            "vite.config.ts",
            "import { svelte } from '@sveltejs/vite-plugin-svelte';\nexport default { plugins: [svelte({ configFile: './cfg/custom.js', compilerOptions: { runes: true } })] };\n",
        );
        let summary = analyse_vite_config(&cfg).expect("vite config parsed");
        assert!(summary.experimental_async);
        assert_eq!(summary.bridge.svelte_config, Some(base));
    }

    #[test]
    fn sveltekit_plugin_options_ignore_svelte_config() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            "svelte.config.js",
            "export default { compilerOptions: { experimental: { async: true } } };\n",
        );
        let cfg = write(
            tmp.path(),
            "vite.config.ts",
            "import { sveltekit } from '@sveltejs/kit/vite';\nexport default { plugins: [sveltekit({ compilerOptions: { runes: true } })] };\n",
        );
        let summary = analyse_vite_config(&cfg).expect("vite config parsed");
        assert!(!summary.experimental_async);
        assert_eq!(summary.bridge.svelte_config, None);
    }

    #[test]
    fn svelte_plugin_over_ts_svelte_config_merges_static_options() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            "svelte.config.ts",
            "export default { compilerOptions: { runes: false, experimental: { async: true } } };\n",
        );
        let cfg = write(
            tmp.path(),
            "vite.config.ts",
            "import { svelte } from '@sveltejs/vite-plugin-svelte';\nexport default { plugins: [svelte({ compilerOptions: { runes: true } })] };\n",
        );
        let summary = analyse_vite_config(&cfg).expect("vite config parsed");
        assert_eq!(summary.bridge.svelte_config, None);
        assert_eq!(
            summary.bridge.compiler_options,
            Some(serde_json::json!({ "runes": true, "experimental": { "async": true } }))
        );
    }

    #[test]
    fn svelte_config_js_is_imported_by_the_bridge_without_static_options() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg = write(
            tmp.path(),
            "svelte.config.js",
            "export default { compilerOptions: { experimental: { async: true } } };\n",
        );
        let summary = analyse(&cfg);
        assert_eq!(summary.bridge.svelte_config, Some(cfg));
        assert_eq!(summary.bridge.compiler_options, None);
        assert!(summary.bridge.disable_config_discovery);
    }

    #[test]
    fn merged_compile_options_are_validated_together() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            "svelte.config.js",
            "export default { compilerOptions: { dev: 'yes' } };\n",
        );
        let overridden = write(
            tmp.path(),
            "vite.config.ts",
            "import { svelte } from '@sveltejs/vite-plugin-svelte';\nexport default { plugins: [svelte({ compilerOptions: { dev: true } })] };\n",
        );
        assert!(
            analyse_vite_config(&overridden)
                .unwrap()
                .compile_options
                .is_none()
        );
        let kept = write(
            tmp.path(),
            "vite.config.ts",
            "import { svelte } from '@sveltejs/vite-plugin-svelte';\nexport default { plugins: [svelte({ compilerOptions: { runes: true } })] };\n",
        );
        assert!(
            analyse_vite_config(&kept)
                .unwrap()
                .compile_options
                .is_some()
        );
    }
}
