//! The CSS the compiler reads when the project preprocesses styles.
//!
//! With a `preprocess` in the Svelte config, the language server runs it
//! over each component before compiling, and maps every position the
//! compiler reports back through the preprocessing's source map. The
//! preprocessors are JavaScript (`vitePreprocess`, `svelte-preprocess`,
//! PostCSS and its plugins, Sass), so the only way to know the CSS the
//! compiler reads is to run them: on Node, as svelte-check does. The
//! config is found as the language server finds it (a `vite.config` with
//! the Svelte plugin's options, else a `svelte.config`), from the
//! component's directory, or in TypeScript 7 mode its project's.
//!
//! Only the style preprocessors run; scripts and markup are modelled as
//! before. A component's answer is kept on disk, keyed by its text and
//! by every config file the search for its config can reach, the files
//! beside them that configure the tools, and the nearest lockfile, so a
//! run after the first starts Node only for what changed.
//!
//! The lint pass reads plain `<style>` blocks as written to begin with
//! (what most preprocessors leave them as), and skips a `<style lang>`.
//! Once the answers are in, a component whose CSS differs from that
//! guess is linted again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rayon::prelude::*;

use crate::NativeFileDiagnostics;
use crate::fallback_transpile::Preprocessed;
use crate::svelte_config::ResolvedConfig;
use svn_svelte_compiler::StylePreprocess;

/// Bumped when what is cached changes shape or meaning.
const CACHE_VERSION: &str = "styles-2";

/// One component to preprocess.
pub(crate) struct Item {
    /// Where the caller keeps its result.
    pub idx: usize,
    pub path: PathBuf,
    pub source: Arc<str>,
    /// Where its config is looked up from.
    pub config_directory: PathBuf,
}

/// Whether a component may need its styles preprocessed: its config
/// has a `preprocess`, and it has a `<style>`.
pub(crate) fn wanted(source: &str, config: &ResolvedConfig) -> bool {
    config.preprocess_configured && source.contains("<style")
}

/// What the project's style preprocessors make of each item, from the
/// cache or from Node. `explicit` is `--config` with the directory it
/// applies below.
pub(crate) fn answers(
    workspace: &Path,
    explicit: Option<(&Path, &Path)>,
    items: Vec<Item>,
) -> Vec<(usize, StylePreprocess)> {
    let cache_dir = svn_typecheck::cache::CacheLayout::for_workspace(workspace)
        .root
        .join("styles");
    let mut environments: HashMap<PathBuf, blake3::Hash> = HashMap::new();
    let mut found = Vec::with_capacity(items.len());
    let mut misses: Vec<(Item, PathBuf)> = Vec::new();
    for item in items {
        let environment = *environments
            .entry(item.config_directory.clone())
            .or_insert_with(|| environment_hash(&item.config_directory, explicit));
        let mut key = blake3::Hasher::new();
        key.update(CACHE_VERSION.as_bytes());
        key.update(environment.as_bytes());
        key.update(item.path.to_string_lossy().as_bytes());
        key.update(&[0]);
        key.update(item.source.as_bytes());
        let file = cache_dir.join(format!("{}.json", key.finalize().to_hex()));
        match std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<StylePreprocess>(&bytes).ok())
        {
            Some(answer) => found.push((item.idx, answer)),
            None => misses.push((item, file)),
        }
    }
    if misses.is_empty() {
        return found;
    }
    let inputs: Vec<svn_svelte_compiler::StyleInput<'_>> = misses
        .iter()
        .map(|(item, _)| svn_svelte_compiler::StyleInput {
            file: &item.path,
            source: &item.source,
            config_directory: &item.config_directory,
        })
        .collect();
    let answers = svn_svelte_compiler::preprocess_styles(workspace, explicit, &inputs);
    let _ = std::fs::create_dir_all(&cache_dir);
    for ((item, file), answer) in misses.iter().zip(answers) {
        if answer != StylePreprocess::NotRun
            && let Ok(json) = serde_json::to_vec(&answer)
        {
            let _ = std::fs::write(file, json);
        }
        found.push((item.idx, answer));
    }
    found
}

/// What, besides the component, decides what the preprocessors make of
/// it: each config file the search from `directory` can reach (the
/// search goes on above a `vite.config` without the Svelte plugin), the
/// files beside them that configure the tools they run, and the
/// lockfile nearest to them (the tools' versions).
fn environment_hash(directory: &Path, explicit: Option<(&Path, &Path)>) -> blake3::Hash {
    const CONFIGS: &[&str] = &[
        "vite.config.js",
        "vite.config.mjs",
        "vite.config.ts",
        "vite.config.cjs",
        "vite.config.mts",
        "vite.config.cts",
        "svelte.config.js",
        "svelte.config.cjs",
        "svelte.config.mjs",
        "svelte.config.ts",
        "svelte.config.mts",
    ];
    const BESIDE: &[&str] = &[
        "package.json",
        "postcss.config.js",
        "postcss.config.cjs",
        "postcss.config.mjs",
        "postcss.config.ts",
        "postcss.config.cts",
        "postcss.config.mts",
        ".postcssrc",
        ".postcssrc.json",
        ".postcssrc.js",
        ".postcssrc.cjs",
        ".postcssrc.mjs",
        ".postcssrc.yaml",
        ".postcssrc.yml",
        "tailwind.config.js",
        "tailwind.config.cjs",
        "tailwind.config.mjs",
        "tailwind.config.ts",
    ];
    const LOCKFILES: &[&str] = &[
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
    ];
    let mut hasher = blake3::Hasher::new();
    let mut add = |path: &Path| {
        hasher.update(path.to_string_lossy().as_bytes());
        hasher.update(&[0]);
        if let Ok(bytes) = std::fs::read(path) {
            hasher.update(&bytes);
        }
        hasher.update(&[0]);
    };
    let beside = |dir: &Path, add: &mut dyn FnMut(&Path)| {
        for name in BESIDE {
            let path = dir.join(name);
            if path.is_file() {
                add(&path);
            }
        }
    };
    if let Some((config, root)) = explicit
        && directory.starts_with(root)
    {
        add(config);
        if let Some(dir) = config.parent() {
            beside(dir, &mut add);
        }
    }
    let mut lockfile_found = false;
    for dir in directory.ancestors() {
        let mut has_config = false;
        for name in CONFIGS {
            let path = dir.join(name);
            if path.is_file() {
                add(&path);
                has_config = true;
            }
        }
        if has_config {
            beside(dir, &mut add);
        }
        if !lockfile_found
            && let Some(path) = LOCKFILES
                .iter()
                .map(|name| dir.join(name))
                .find(|path| path.is_file())
        {
            add(&path);
            lockfile_found = true;
        }
    }
    hasher.finalize()
}

/// Lint again each component whose CSS the compiler reads differently
/// from how the first pass read it. `lint` lints a component as written
/// (with `styles_as_written` when its `<style lang>` turns out to be the
/// CSS the compiler reads), or as preprocessed, mapping back. Returns
/// the new results, by item index, with the preprocessed text each was
/// linted from.
pub(crate) fn relint<L>(
    answers: Vec<(usize, StylePreprocess)>,
    source_of: impl Fn(usize) -> (PathBuf, Arc<str>) + Sync,
    lint: L,
) -> Vec<(usize, NativeFileDiagnostics, Option<Preprocessed>)>
where
    L: Fn(usize, &Path, &str, Option<&Preprocessed>, bool) -> Option<NativeFileDiagnostics> + Sync,
{
    answers
        .into_par_iter()
        .filter_map(|(idx, answer)| {
            let (path, source) = source_of(idx);
            match answer {
                StylePreprocess::Changed { code, mappings } => {
                    let pre = Preprocessed::from_styles(code, &mappings)?;
                    let result = lint(idx, &path, &source, Some(&pre), false)?;
                    Some((idx, result, Some(pre)))
                }
                // The first pass skipped a `<style lang>`, which the
                // preprocessors turn out to leave as it is.
                StylePreprocess::Unchanged if has_style_lang(&source) => {
                    let result = lint(idx, &path, &source, None, true)?;
                    Some((idx, result, None))
                }
                // svelte-check never compiles the component: the error
                // is all it reports of it.
                StylePreprocess::Threw(error) => Some((
                    idx,
                    NativeFileDiagnostics {
                        path: path.clone(),
                        diags: vec![error_diagnostic(&path, &source, &error)],
                        broken: false,
                        warnings: Vec::new(),
                        needs_real_transpile: false,
                        bidi: svn_lint::BidiTrace::Untouched,
                        unread: false,
                    },
                    None,
                )),
                StylePreprocess::Unchanged | StylePreprocess::NotRun => None,
            }
        })
        .collect()
}

/// The preprocessing running beside the type check (default mode).
pub(crate) struct Running {
    handle: Option<std::thread::JoinHandle<Vec<(usize, StylePreprocess)>>>,
}

impl Running {
    /// The answers, once the thread is done.
    pub(crate) fn join(mut self) -> Vec<(usize, StylePreprocess)> {
        self.handle
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default()
    }
}

impl Drop for Running {
    /// A run that ends early still waits for Node, which it would
    /// otherwise leave running.
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Start [`answers`] on a thread of its own.
pub(crate) fn start(
    workspace: &Path,
    explicit: Option<(PathBuf, PathBuf)>,
    items: Vec<Item>,
) -> Option<Running> {
    if items.is_empty() {
        return None;
    }
    let workspace = workspace.to_path_buf();
    let handle = std::thread::Builder::new()
        .name("svn-style-preprocess".into())
        .spawn(move || {
            let explicit = explicit
                .as_ref()
                .map(|(config, root)| (config.as_path(), root.as_path()));
            answers(&workspace, explicit, items)
        })
        .ok()?;
    Some(Running {
        handle: Some(handle),
    })
}

/// The top-level `<style>` names a language other than CSS.
fn has_style_lang(source: &str) -> bool {
    let (doc, _) = svn_parser::parse_sections(source);
    doc.style.as_ref().is_some_and(|style| {
        svn_parser::document::language_attribute(&style.attrs)
            .map(|l| l.strip_prefix("text/").unwrap_or(l))
            .is_some_and(|l| !l.is_empty() && l != "css")
    })
}

/// The language server's diagnostic for an error a style preprocessor
/// threw (`getStyleErrorDiagnostics`, or `getOtherErrorDiagnostics`
/// when it finds no style tag).
fn error_diagnostic(
    path: &Path,
    source: &str,
    error: &svn_svelte_compiler::StyleError,
) -> svn_typecheck::CheckDiagnostic {
    const SCSS_NODE_RUNTIME_HINT: &str = "If you use SCSS, it may be necessary to add the path to your NODE runtime to the setting `svelte.language-server.runtime`, or use `sass` instead of `node-sass`. ";
    let missing_tool = |message: &str, what: &str, hint: &str| {
        format!(
            "{message}\n\nThe file cannot be parsed because {what} requires a preprocessor that \
             doesn't seem to be setup or failed during setup. Did you setup a `svelte.config.js` \
             or `vite.config.js`? {hint}\n\nSee \
             https://github.com/sveltejs/language-tools/tree/master/docs#using-with-preprocessors \
             for more info."
        )
    };
    let message = error.message.as_deref().unwrap_or("");
    let last_part = |p: &str| {
        p.replace('\\', "/")
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_string()
    };
    let (doc, errors) = svn_parser::parse_sections(source);
    let style_start = doc
        .style
        .as_ref()
        .map(|s| s.content_range.start)
        .or_else(|| {
            errors.iter().find_map(|e| match e {
                svn_parser::ParseError::UnterminatedTag {
                    tag_name: "style",
                    range,
                } => Some(range.end),
                _ => None,
            })
        });
    let diagnostic =
        |line: u32, character: u32, end: (u32, u32), severity, source, message: String| {
            svn_typecheck::CheckDiagnostic {
                source_path: path.to_path_buf(),
                line: line + 1,
                column: character + 1,
                end_line: end.0 + 1,
                end_column: end.1 + 1,
                severity,
                code: svn_typecheck::DiagnosticCode::Missing,
                message,
                source,
                code_description_url: None,
                position_unknown: false,
            }
        };
    let Some(style_start) = style_start else {
        let message = if error.cannot_find_modules {
            missing_tool(message, "it", "")
        } else if message.is_empty() {
            "Error. Transpilation failed.".to_string()
        } else {
            message.to_string()
        };
        return diagnostic(
            0,
            0,
            (0, 5),
            svn_typecheck::Severity::Warning,
            svn_typecheck::DiagnosticSource::Svelte,
            message,
        );
    };
    // The error may lie in another file the preprocessor mixed in.
    let other_file = error
        .file
        .as_deref()
        .is_some_and(|f| last_part(f) != last_part(&path.to_string_lossy()));
    let message = if error.cannot_find_modules {
        let hint = if message.contains("node-sass") {
            SCSS_NODE_RUNTIME_HINT
        } else {
            ""
        };
        missing_tool(message, "style", hint)
    } else {
        let text = [error.formatted.as_deref(), error.message.as_deref()]
            .into_iter()
            .flatten()
            .find(|t| !t.is_empty())
            .unwrap_or("Style error. Transpilation failed.");
        if other_file {
            format!("Error in referenced file\n\n{text}")
        } else {
            text.to_string()
        }
    };
    let start = svn_core::PositionMap::new(source).position_of(style_start);
    let (line, character) = match (error.line, error.column) {
        (Some(line), Some(column)) if !other_file => (
            (i64::from(start.line) + line - 1).max(0) as u32,
            column.max(0) as u32,
        ),
        _ => (start.line, start.character),
    };
    diagnostic(
        line,
        character,
        (line, character),
        svn_typecheck::Severity::Error,
        svn_typecheck::DiagnosticSource::SvelteStyle,
        message,
    )
}
