//! svelte-check's `css` diagnostics.
//!
//! Besides the compiler, svelte-check runs svelte-language-server's CSS
//! plugin over each component: vscode-css-languageservice reads the
//! first top-level `<style>` and reports its syntax errors and lint
//! warnings (empty rulesets, vendor prefixes, unknown properties, ...),
//! labelled `css`, `scss` or `less` by the style's language. Their
//! positions come from that library's own parser and error recovery, so
//! the only way to report the same is to run it: the plugin's code and
//! the library, bundled from the versions svelte-check ships
//! (`scripts/css-validate`), on a JS runtime.
//!
//! Each component's answer is kept on disk, keyed by its text and the
//! bundled checker, so a run after the first starts no runtime for
//! components that did not change.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use svn_svelte_compiler::CssDiagnostic;
use svn_typecheck::{CheckDiagnostic, DiagnosticCode, DiagnosticSource, Severity};

/// Bumped when what is cached changes shape or meaning.
const CACHE_VERSION: &str = "css-1";

/// One component to check.
pub(crate) struct Item {
    /// Where the caller keeps its result.
    pub idx: usize,
    pub path: PathBuf,
    pub source: Arc<str>,
}

/// Whether the CSS plugin can report anything for a component: only a
/// `<style>` element is read.
pub(crate) fn wanted(source: &str) -> bool {
    source.contains("<style")
}

/// The checking, running on a thread of its own.
pub(crate) struct Running {
    handle: Option<std::thread::JoinHandle<Answers>>,
}

/// Each item's diagnostics, and whether some could not be checked
/// because no JS runtime answered.
#[derive(Default)]
pub(crate) struct Answers {
    pub per_item: Vec<(usize, Vec<CheckDiagnostic>)>,
    pub not_run: bool,
}

impl Answers {
    /// Say on stderr when components went unchecked.
    pub(crate) fn note_if_not_run(&self) {
        if self.not_run {
            svn_core::notes::say_once(
                "svelte-check-native: CSS diagnostics were not checked: no JavaScript runtime (node or bun) answered",
            );
        }
    }
}

impl Running {
    /// The answers, once the thread is done.
    pub(crate) fn join(mut self) -> Answers {
        self.handle
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default()
    }
}

impl Drop for Running {
    /// A run that ends early still waits for the runtime, which it would
    /// otherwise leave running.
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Start checking `items` on a thread of its own.
pub(crate) fn start(workspace: &Path, items: Vec<Item>) -> Running {
    let workspace = workspace.to_path_buf();
    Running {
        handle: Some(std::thread::spawn(move || answers(&workspace, items))),
    }
}

fn answers(workspace: &Path, items: Vec<Item>) -> Answers {
    let cache_dir = svn_typecheck::cache::CacheLayout::for_workspace(workspace)
        .root
        .join("css");
    let checker = blake3::hash(svn_svelte_compiler::css_validator_text().as_bytes());
    let mut out = Answers::default();
    let mut misses: Vec<(Item, PathBuf)> = Vec::new();
    for item in items {
        let mut key = blake3::Hasher::new();
        key.update(CACHE_VERSION.as_bytes());
        key.update(checker.as_bytes());
        key.update(item.source.as_bytes());
        let file = cache_dir.join(format!("{}.json", key.finalize().to_hex()));
        match std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<CssDiagnostic>>(&bytes).ok())
        {
            Some(found) => out.per_item.push((item.idx, lift(&item.path, found))),
            None => misses.push((item, file)),
        }
    }
    if misses.is_empty() {
        return out;
    }
    let request: Vec<(&str, Option<&str>)> = misses
        .iter()
        .map(|(item, _)| (&*item.source, None))
        .collect();
    let Some(answers) = svn_svelte_compiler::validate_css(&request) else {
        out.not_run = true;
        return out;
    };
    let _ = std::fs::create_dir_all(&cache_dir);
    for ((item, file), answer) in misses.into_iter().zip(answers) {
        // A component the checker threw on reports nothing, as the
        // language server logs the error and goes on.
        let Some(found) = answer else { continue };
        if let Ok(json) = serde_json::to_vec(&found) {
            let _ = std::fs::write(&file, json);
        }
        out.per_item.push((item.idx, lift(&item.path, found)));
    }
    out
}

/// The plugin's diagnostics as svelte-check prints them.
fn lift(path: &Path, found: Vec<CssDiagnostic>) -> Vec<CheckDiagnostic> {
    found
        .into_iter()
        .filter_map(|d| {
            // vscode-css reports errors and warnings only.
            let severity = match d.severity {
                Some(1) => Severity::Error,
                Some(2) => Severity::Warning,
                _ => return None,
            };
            let source = match d.source.as_str() {
                "scss" => DiagnosticSource::Scss,
                "less" => DiagnosticSource::Less,
                _ => DiagnosticSource::Css,
            };
            Some(CheckDiagnostic {
                source_path: path.to_path_buf(),
                line: d.range.start.line + 1,
                column: d.range.start.character + 1,
                end_line: d.range.end.line + 1,
                end_column: d.range.end.character + 1,
                severity,
                code: d.code.map_or(DiagnosticCode::Missing, DiagnosticCode::Slug),
                message: d.message,
                source,
                code_description_url: None,
                position_unknown: false,
            })
        })
        .collect()
}
