//! The CSS the compiler reads when the project preprocesses styles.
//!
//! With a `preprocess` in the Svelte config, the language server runs it
//! over each component before compiling, and maps every position the
//! compiler reports back through the preprocessing's source map. The
//! preprocessors are JavaScript (`vitePreprocess`, `svelte-preprocess`,
//! PostCSS and its plugins, Sass), so the only way to know the CSS the
//! compiler reads is to run them: on Node, as svelte-check does, beside
//! the type check.
//!
//! Only the style preprocessors run; scripts and markup are modelled as
//! before. A component's answer is kept on disk, keyed by its text and
//! by the config and the files that steer the preprocessors, so a run
//! after the first starts Node only for what changed.
//!
//! The lint pass reads plain `<style>` blocks as written to begin with
//! (what most preprocessors leave them as), and skips a `<style lang>`.
//! Once the answers are in, a component whose CSS differs from that
//! guess is linted again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rayon::prelude::*;

use crate::fallback_transpile::Preprocessed;
use crate::svelte_config::ConfigResolver;
use crate::{NativeFileDiagnostics, NativeLint};
use svn_svelte_compiler::StylePreprocess;

/// Bumped when what is cached changes shape or meaning.
const CACHE_VERSION: &str = "styles-1";

/// The components the cache has no answer for, by config module:
/// (index, path, text, cache file).
type Misses = HashMap<PathBuf, Vec<(usize, PathBuf, Arc<str>, PathBuf)>>;

/// The preprocessing under way, started by [`start`].
pub(crate) struct StylePreprocessing {
    /// Answers known before starting: from the cache.
    known: Vec<(usize, StylePreprocess)>,
    /// The thread asking Node for the rest.
    running: Option<std::thread::JoinHandle<Vec<(usize, StylePreprocess)>>>,
}

impl Drop for StylePreprocessing {
    /// A run that ends early still waits for Node, which it would
    /// otherwise leave running.
    fn drop(&mut self) {
        if let Some(handle) = self.running.take() {
            let _ = handle.join();
        }
    }
}

/// Start preprocessing the styles of every linted component whose
/// config preprocesses them.
pub(crate) fn start(
    workspace: &Path,
    sources: &[(PathBuf, Arc<str>)],
    results: &[Option<NativeFileDiagnostics>],
    resolver: &ConfigResolver,
) -> Option<StylePreprocessing> {
    let cache_dir = svn_typecheck::cache::CacheLayout::for_workspace(workspace)
        .root
        .join("styles");
    let mut environments: HashMap<PathBuf, blake3::Hash> = HashMap::new();
    let mut known = Vec::new();
    // Per config module: (index, path, source, cache file).
    let mut misses: Misses = HashMap::new();
    for (idx, result) in results.iter().enumerate() {
        if !result.as_ref().is_some_and(|r| !r.broken) {
            continue;
        }
        let (path, source) = &sources[idx];
        if !source.contains("<style") {
            continue;
        }
        let Some(module) = resolver.for_path(path).preprocess_module.clone() else {
            continue;
        };
        let environment = *environments
            .entry(module.clone())
            .or_insert_with(|| environment_hash(&module));
        let mut key = blake3::Hasher::new();
        key.update(CACHE_VERSION.as_bytes());
        key.update(environment.as_bytes());
        key.update(path.to_string_lossy().as_bytes());
        key.update(&[0]);
        key.update(source.as_bytes());
        let file = cache_dir.join(format!("{}.json", key.finalize().to_hex()));
        match std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<StylePreprocess>(&bytes).ok())
        {
            Some(answer) => known.push((idx, answer)),
            None => {
                misses
                    .entry(module)
                    .or_default()
                    .push((idx, path.clone(), source.clone(), file))
            }
        }
    }
    if known.is_empty() && misses.is_empty() {
        return None;
    }
    let running = (!misses.is_empty())
        .then(|| {
            std::thread::Builder::new()
                .name("svn-style-preprocess".into())
                .spawn(move || run(misses, &cache_dir))
                .ok()
        })
        .flatten();
    Some(StylePreprocessing { known, running })
}

/// Ask Node for each config's components, and keep the answers.
fn run(misses: Misses, cache_dir: &Path) -> Vec<(usize, StylePreprocess)> {
    let groups: Vec<_> = misses.into_iter().collect();
    groups
        .into_par_iter()
        .flat_map(|(module, components)| {
            let inputs: Vec<(&Path, &str)> = components
                .iter()
                .map(|(_, path, source, _)| (path.as_path(), &**source))
                .collect();
            let answers = svn_svelte_compiler::preprocess_styles(&module, &inputs);
            let _ = std::fs::create_dir_all(cache_dir);
            components
                .iter()
                .zip(answers)
                .map(|((idx, _, _, file), answer)| {
                    if answer != StylePreprocess::NotRun
                        && let Ok(json) = serde_json::to_vec(&answer)
                    {
                        let _ = std::fs::write(file, json);
                    }
                    (*idx, answer)
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// What, besides the component, decides what the preprocessors make
/// of it: the config itself, the files beside it that configure the
/// tools it runs, and the lockfile nearest to it (the tools' versions).
fn environment_hash(module: &Path) -> blake3::Hash {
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
        "vite.config.js",
        "vite.config.cjs",
        "vite.config.mjs",
        "vite.config.ts",
        "vite.config.cts",
        "vite.config.mts",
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
    add(module);
    let Some(dir) = module.parent() else {
        return hasher.finalize();
    };
    for name in BESIDE {
        let path = dir.join(name);
        if path.is_file() {
            add(&path);
        }
    }
    'up: for ancestor in dir.ancestors() {
        for name in LOCKFILES {
            let path = ancestor.join(name);
            if path.is_file() {
                add(&path);
                break 'up;
            }
        }
    }
    hasher.finalize()
}

/// Lint again each component whose CSS the compiler reads differently
/// from how the first pass read it, mapping its diagnostics back. A
/// component keeps its first result when the preprocessors threw or
/// could not run. Returns the preprocessed components, by index.
pub(crate) fn relint(
    preprocessing: Option<StylePreprocessing>,
    sources: &[(PathBuf, Arc<str>)],
    results: &mut [Option<NativeFileDiagnostics>],
    native: &NativeLint<'_>,
) -> HashMap<usize, Preprocessed> {
    let mut preprocessed = HashMap::new();
    let Some(mut preprocessing) = preprocessing else {
        return preprocessed;
    };
    let mut answers = std::mem::take(&mut preprocessing.known);
    if let Some(handle) = preprocessing.running.take()
        && let Ok(found) = handle.join()
    {
        answers.extend(found);
    }
    let relinted: Vec<_> = answers
        .into_par_iter()
        .filter_map(|(idx, answer)| {
            let (path, source) = &sources[idx];
            match answer {
                StylePreprocess::Changed { code, mappings } => {
                    let pre = Preprocessed::from_styles(code, &mappings)?;
                    let result = native.lint(idx, path, source, Some(&pre), 0)?;
                    Some((idx, result, Some(pre)))
                }
                // The first pass skipped a `<style lang>`, which the
                // preprocessors turn out to leave as it is.
                StylePreprocess::Unchanged if has_style_lang(source) => {
                    let result = native.lint_with(idx, path, source, None, 0, true)?;
                    Some((idx, result, None))
                }
                // svelte-check never compiles the component: the error
                // is all it reports of it.
                StylePreprocess::Threw(error) => Some((
                    idx,
                    NativeFileDiagnostics {
                        path: path.clone(),
                        diags: vec![error_diagnostic(path, source, &error)],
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
        .collect();
    for (idx, result, pre) in relinted {
        results[idx] = Some(result);
        if let Some(pre) = pre {
            preprocessed.insert(idx, pre);
        }
    }
    preprocessed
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
