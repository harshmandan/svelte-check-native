#![cfg_attr(test, allow(clippy::expect_used, clippy::unwrap_used))]

//! Native Svelte compile-warning lint pass.
//!
//! Reproduces `svelte/compiler`'s `compile(..., { generate: false })`
//! warning set in Rust so we can drop the multi-worker Node bridge.
//!
//! Architecture:
//!
//! - **Code catalog** (`codes.rs`, `messages.rs`) — generated from
//!   `.svelte-upstream/svelte/packages/svelte/messages/compile-warnings/*.md`
//!   by `cargo run -p xtask --bin regen-lint-catalog`. Every known warning
//!   has a stable `Code` enum variant + a message-building function.
//!
//! - **`LintContext`** — per-file state: warnings sink, ignore stack,
//!   ignore map (for post-walk fires), source text, position map. Mirrors
//!   upstream's module-global `state.js` but per-call.
//!
//! - **Rules** (`rules/*.rs`) — one module per warning family. Each
//!   exports functions that take a node + the context and push warnings
//!   when the pattern fires. Rules are called from a single walker that
//!   traverses the template AST + JS/TS AST in one pass.
//!
//! - **Ignore stack** — `<!-- svelte-ignore CODE -->` comment handling
//!   mirrors `utils/extract_svelte_ignore.js` byte-for-byte (legacy
//!   code renames, runes-mode comma separators, fuzzymatch
//!   suggestions).
//!
//! Public entry points:
//!
//! - [`lint_file`] — run the full warning pass on one file (parses
//!   internally).
//! - [`lint_parsed`] — run the pass on an already-parsed document,
//!   reusing the caller's parse + position map.

mod a11y_constants;
mod aria_data;
mod codes;
mod compat;
mod compile_options;
mod context;
mod css;
mod fuzzymatch;
// The vendored HTML5 tree-validation tables live in `svn-parser` (the
// parser needs `closing_tag_omitted` for implicit-close handling); this
// alias keeps the `crate::html5::*` paths working here unchanged.
use svn_parser::html5;
mod html_decode;
mod html_entities;
mod ignore;
mod messages;
mod parse_errors;
mod parse_rejection;
mod rules;
mod scope;
mod scope_rune_detection;
// `scope_types` holds the public data types (Binding, Scope, …);
// `scope` re-exports them, so callers reach them as
// `crate::scope::Binding` etc. unchanged.
mod scope_types;
mod scope_util;
mod transpile_sensitive;
mod walk;

use std::path::Path;

pub use codes::{CODES, Code, is_warning_code};
pub use compat::{CompatFeatures, SvelteVersion, detect_for_workspace};
pub use compile_options::{
    CompileOptionsCheck, CustomRendererOption, LateOption, OptionValue, check_compile_options,
};
pub use context::{LintContext, Warning};
pub use parse_rejection::{
    script_tag_rejected, template_parse_rejected, template_structure_rejected,
};
pub use rules::bidi_state::{BidiTrace, RegexUse};

/// The project compiler options the pass honours (from the nearest
/// Svelte config).
#[derive(Debug, Clone, Default)]
pub struct LintOptions {
    /// `compilerOptions.runes`: forces the mode when set.
    pub runes: Option<bool>,
    /// `compilerOptions.experimental.async`.
    pub experimental_async: bool,
    /// The project's preprocessors transpile `<script lang="ts">`
    /// bodies to JavaScript before the compiler runs.
    pub ts_scripts_transpiled: bool,
    /// The project's Svelte config supplies its own `preprocess` (the
    /// language server's fallback preprocessor does not count).
    pub preprocess_configured: bool,
    /// The text linted is what the project's style preprocessors made
    /// of the component: its `<style lang>` is CSS now, and is read.
    pub styles_preprocessed: bool,
    /// What the compiler's validation of the config's
    /// `compilerOptions` reports (see [`check_compile_options`]).
    pub compile_options: Option<std::sync::Arc<CompileOptionsCheck>>,
    /// The compile options' warnings this component shows. The compiler
    /// warns about an option once per process, so only the first
    /// component compiled with it shows each (the caller decides which).
    pub compile_option_warnings: Vec<(Code, String)>,
    /// The `lastIndex` the compiler's bidirectional-character regex
    /// holds when this component is compiled: it is shared by every
    /// compile in the process (see [`LintReport::bidi`]).
    pub bidi_last_index: u32,
    /// The caller has already asked [`template_parse_rejected`] about
    /// this template and it is not rejected. Reading every expression
    /// of the template again to find the parser's first error would
    /// find none, at the cost of the whole first reading.
    pub template_parse_accepted: bool,
    /// The section parse's errors, when the caller wants what the
    /// compiler throws reading the top-level tags reported too (a
    /// duplicate `<script>`, an invalid `context`): a caller that
    /// leaves such a component out passes `None`.
    pub section_errors: Option<Vec<svn_parser::ParseError>>,
}

/// Report the compile options' validation before anything else: its
/// warnings (on the first component only) and its error, which the
/// compiler throws before reading the component.
fn report_compile_options(options: &LintOptions, ctx: &mut LintContext<'_>) {
    let at = svn_core::Range::new(0, 0);
    for (code, message) in &options.compile_option_warnings {
        ctx.emit(*code, message.clone(), at);
    }
    let Some(check) = &options.compile_options else {
        return;
    };
    if let Some((code, message)) = &check.error {
        ctx.emit_error(*code, message.clone(), at);
    }
    ctx.compile_options_late_error = check.late_error.clone();
}

/// Run the compile-warning pass on one source file.
///
/// `source` is the raw `.svelte` file contents; `path` is informational
/// and used only for diagnostic output. `runes` selects runes mode;
/// if `None` it's auto-detected following upstream's logic (instance
/// script contains a rune reference or filename is `.svelte.{js,ts}`).
/// `compat` gates rules that evolved across svelte versions; pass
/// [`CompatFeatures::MODERN`] when the user's svelte version is
/// unknown (matches what the upstream validator suite enforces).
pub fn lint_file(
    source: &str,
    path: &Path,
    runes: Option<bool>,
    compat: CompatFeatures,
) -> Vec<Warning> {
    let options = LintOptions {
        runes,
        ..LintOptions::default()
    };
    lint_file_with_options(source, path, options, compat)
}

/// [`lint_file`] with the full set of project compiler options.
pub fn lint_file_with_options(
    source: &str,
    path: &Path,
    options: LintOptions,
    compat: CompatFeatures,
) -> Vec<Warning> {
    lint_file_or_exception(source, path, options, compat).0
}

/// [`lint_file_with_options`], and the message of the JavaScript
/// exception the compiler breaks with on this component, if it does.
pub fn lint_file_or_exception(
    source: &str,
    path: &Path,
    options: LintOptions,
    compat: CompatFeatures,
) -> (Vec<Warning>, Option<String>) {
    let mut ctx = LintContext::new(source);
    ctx.compat = compat;
    ctx.experimental_async = options.experimental_async;
    ctx.custom_renderer_option = options
        .compile_options
        .as_ref()
        .map_or(CustomRendererOption::Off, |check| check.custom_renderer);
    ctx.custom_element_option = options
        .compile_options
        .as_ref()
        .is_some_and(|check| check.custom_element);
    ctx.ts_scripts_transpiled = options.ts_scripts_transpiled;
    ctx.preprocess_configured = options.preprocess_configured;
    ctx.styles_preprocessed = options.styles_preprocessed;
    report_compile_options(&options, &mut ctx);
    // `walk` resolves runes mode from the document it parses (reusing
    // that parse) — pass the caller's hint through rather than running
    // a separate `infer_runes_mode` parse here.
    crate::walk::walk(source, path, options.runes, &mut ctx);
    let exception = ctx.take_exception();
    (ctx.take_warnings(), exception)
}

/// Run the warning pass on an ALREADY-PARSED document.
///
/// The CLI's fused native pass parses each `.svelte` file once — for
/// both fatal-compile-error detection and this lint walk — and builds
/// one [`PositionMap`](svn_core::PositionMap) per file. This entry lets
/// it hand the parse (`doc` + `fragment`) and the map straight in,
/// instead of [`lint_file`] re-parsing and re-indexing the source;
/// `scripts` are the parses of its scripts the other passes share.
/// `options.runes`/`compat` behave as `runes`/`compat` in [`lint_file`].
#[allow(clippy::too_many_arguments)]
pub fn lint_parsed<'src>(
    doc: &svn_parser::Document<'_>,
    fragment: &svn_parser::ast::Fragment,
    scripts: &svn_parser::ScriptParses<'_>,
    source: &'src str,
    positions: svn_core::PositionMap<'src>,
    path: &Path,
    options: LintOptions,
    compat: CompatFeatures,
) -> LintReport {
    let mut ctx = LintContext::with_positions(source, positions);
    ctx.compat = compat;
    ctx.experimental_async = options.experimental_async;
    ctx.custom_renderer_option = options
        .compile_options
        .as_ref()
        .map_or(CustomRendererOption::Off, |check| check.custom_renderer);
    ctx.custom_element_option = options
        .compile_options
        .as_ref()
        .is_some_and(|check| check.custom_element);
    ctx.ts_scripts_transpiled = options.ts_scripts_transpiled;
    ctx.preprocess_configured = options.preprocess_configured;
    ctx.styles_preprocessed = options.styles_preprocessed;
    ctx.bidi_last_index = options.bidi_last_index;
    ctx.template_parse_accepted = options.template_parse_accepted;
    report_compile_options(&options, &mut ctx);
    // The compiler ends the `<style>` where its stylesheet reading ends,
    // which may be past a `</style>` in a comment or string: the caller's
    // parse ended it earlier, so the component is read again as `walk`
    // reads it.
    // svelte-check's own reading of the style tag still ends at that
    // first `</style>`; an unused selector it finds outside is shown at
    // the start of the tag's content (`adjustMappings`).
    let mut style_as_seen = None;
    match crate::css::compiler_split(doc, source) {
        Some(text) => {
            style_as_seen = doc.style.as_ref().map(|s| s.content_range);
            let (doc, errors) = svn_parser::parse_sections(&text);
            let (fragment, _) = svn_parser::parse_all_template_runs(&text, &doc.template.text_runs);
            let script_alloc = oxc_allocator::Allocator::default();
            let scripts = svn_parser::ScriptParses::new(&script_alloc, &doc);
            let section_errors = options.section_errors.as_ref().map(|_| errors.as_slice());
            check_parsed(
                &doc,
                &fragment,
                &scripts,
                section_errors,
                source,
                path,
                options.runes,
                &mut ctx,
            );
        }
        None => check_parsed(
            doc,
            fragment,
            scripts,
            options.section_errors.as_deref(),
            source,
            path,
            options.runes,
            &mut ctx,
        ),
    }
    let exception = ctx.take_exception();
    let needs_real_transpile = ctx.needs_real_transpile && !ctx.real_transpile_unavailable;
    // A compile that throws never reaches the analysis, where the regex
    // is used.
    let bidi = if ctx.errored {
        BidiTrace::Untouched
    } else {
        std::mem::take(&mut ctx.bidi_trace)
    };
    let mut warnings = ctx.take_warnings();
    if let Some(range) = style_as_seen {
        let map = svn_core::PositionMap::new(source);
        let (from, to) = map.range_positions(range);
        let (from, to) = ((from.line + 1, from.character), (to.line + 1, to.character));
        for w in &mut warnings {
            let at = (w.start_line, w.start_column);
            if w.code == Code::css_unused_selector && !(from <= at && at <= to) {
                (w.start_line, w.start_column) = from;
                (w.end_line, w.end_column) = from;
            }
        }
    }
    LintReport {
        warnings,
        exception,
        needs_real_transpile,
        bidi,
    }
}

/// The tag errors the caller's section parse reports, when it asks for
/// them, else the whole warning walk.
#[allow(clippy::too_many_arguments)]
fn check_parsed(
    doc: &svn_parser::Document<'_>,
    fragment: &svn_parser::ast::Fragment,
    scripts: &svn_parser::ScriptParses<'_>,
    section_errors: Option<&[svn_parser::ParseError]>,
    source: &str,
    path: &Path,
    runes: Option<bool>,
    ctx: &mut LintContext<'_>,
) {
    let stopped = section_errors
        .is_some_and(|errors| crate::walk::report_tag_errors(doc, fragment, source, errors, ctx));
    if !stopped {
        crate::walk::walk_parsed(doc, fragment, scripts, source, path, runes, ctx);
    }
}

/// What the compile-warning pass found in one component.
#[derive(Debug, Clone, Default)]
pub struct LintReport {
    /// The compiler's warnings, or the one compile error it threw.
    pub warnings: Vec<Warning>,
    /// The message of the JavaScript exception the compiler crashed
    /// with instead of compiling the component. svelte-check reports
    /// it as an error with no code, at the start of the file.
    pub exception: Option<String>,
    /// The warnings come from modelling TypeScript's transpile, and the
    /// component has something that model cannot follow: the caller
    /// should lint the real transpiled component instead (see
    /// `transpile_sensitive`). Only set when the project has no Svelte
    /// config, so the language server's fallback TypeScript transpile
    /// is the preprocessor.
    pub needs_real_transpile: bool,
    /// What compiling this component does to the compiler's shared
    /// bidirectional-character regex, for running components in the
    /// order the compiler sees them.
    pub bidi: BidiTrace,
}
