//! Per-file lint state.
//!
//! Corresponds to upstream `svelte/src/compiler/state.js` — but scoped
//! per call (one `LintContext` per file) so the whole pass is
//! rayon-parallelizable.

use std::collections::HashSet;

use smol_str::SmolStr;
use svn_core::{PositionMap, Range};

use crate::codes::Code;

/// A single emitted warning.
///
/// Byte-offset range + resolved positions: 1-based lines, 0-based
/// columns in UTF-16 code units. Message text
/// already has the `\nhttps://svelte.dev/e/<code>` docs-URL tail
/// appended — matches `svelte/compiler`'s output verbatim.
#[derive(Debug, Clone)]
pub struct Warning {
    pub code: Code,
    /// Compiler errors (`e.*` upstream) ride the same channel as
    /// warnings; the CLI reports them at error severity.
    pub is_error: bool,
    /// Rendered message (including docs URL line).
    pub message: String,
    pub range: Range,
    /// 1-based line, 0-based column (UTF-16 code units); CLI adds +1 to column.
    pub start_line: u32,
    pub start_column: u32,
    pub end_line: u32,
    pub end_column: u32,
}

/// Whether the file opts into custom-element output via
/// `<svelte:options customElement={…}>`, parsed alongside a crude
/// inspection of the object literal's `props` key. `None` when the
/// component is not a custom element.
///
/// The compiler's `analysis.custom_element`: set by the tag, or by the
/// `customElement: true` compile option. Drives
/// `custom_element_props_identifier`.
#[derive(Debug, Clone)]
pub struct CustomElementInfo {
    /// Whether the `customElement` option expression is an object
    /// literal with a `props` key — suppresses
    /// `custom_element_props_identifier`.
    pub has_props_option: bool,
}

/// The state threaded through every rule during a walk.
pub struct LintContext<'src> {
    pub source: &'src str,
    pub positions: PositionMap<'src>,

    /// Sink for accumulated warnings, in emit order.
    warnings: Vec<Warning>,

    /// A compile error has been raised. The compiler throws on its
    /// first error, so `svelte-check` reports that one diagnostic and
    /// no warnings for the file; later emissions are dropped.
    pub(crate) errored: bool,

    /// The message of the JavaScript exception the compiler crashed
    /// with, when it crashed rather than raising a compile error.
    exception: Option<String>,

    /// `<!-- svelte-ignore ... -->` frames. Pushed on entering a node
    /// with leading ignore comments, popped on exit.
    ignore_stack: Vec<HashSet<SmolStr>>,

    /// True when parsing/analyzing in runes mode. Controls which rules
    /// fire (e.g. `event_directive_deprecated` only in runes mode).
    pub runes: bool,

    /// The explicit `compilerOptions.runes` value, when the caller
    /// passed one. Some compiler rules only apply when runes mode was
    /// not forced off.
    pub runes_option: Option<bool>,
    /// The compiler's `maybe_runes`: not in runes mode, but runes were
    /// not turned off and the component has no legacy-only syntax
    /// (`$$props`, `$$restProps`, `export let`, a `$:` statement), so it
    /// may be a runes component that uses none itself.
    pub maybe_runes: bool,

    /// Scope tree over the instance + module scripts. Built once at
    /// the start of [`crate::walk::walk`]; rules query it by name to
    /// decide "does this identifier resolve to a local binding?" and
    /// "has it been reassigned?". `None` for the brief window before
    /// `walk()` builds it.
    pub scope_tree: Option<crate::scope::ScopeTree>,

    /// Populated from `<svelte:options customElement={…}>` when the
    /// attribute is present. Gates `custom_element_props_identifier`.
    pub custom_element_info: Option<CustomElementInfo>,

    /// Version-gated rule flags. Resolved once per batch from the
    /// user's detected `node_modules/svelte` version (see
    /// [`crate::CompatFeatures::from_version`]). Defaults to the
    /// modern superset, which matches upstream main and the
    /// `upstream_validator` fixture suite.
    pub compat: crate::compat::CompatFeatures,

    /// The file being linted, as the compiler's `filename` option;
    /// `None` when the caller has no file name (the compiler's
    /// `(unknown)`).
    pub filename: Option<std::path::PathBuf>,

    /// Template-expression rule events not yet emitted, in source
    /// order (see `ScopeTree::template_rule_events`). The template walk
    /// drains them as it passes their positions.
    pub(crate) pending_template_events:
        std::collections::VecDeque<crate::rules::script_ast_rules::ScriptRuleEvent>,

    /// The template nodes enclosing the node being visited, outermost
    /// first — the node-kind view of the compiler's `context.path`
    /// that its placement and slot validations walk.
    pub(crate) template_path: Vec<crate::walk::PathFrame>,

    /// The `experimental.async` compiler option from the project's
    /// Svelte config.
    pub experimental_async: bool,

    /// The `experimental.customRenderer` compiler option from the
    /// project's Svelte config.
    pub custom_renderer_option: crate::CustomRendererOption,

    /// The `customElement: true` compiler option from the project's
    /// Svelte config.
    pub custom_element_option: bool,

    /// The component renders with a custom renderer module: the
    /// compiler skips its DOM-only checks and rejects what needs a DOM.
    pub custom_renderer: bool,

    /// The first `on:` directive on an element and whether any element
    /// carries an `on*` event attribute — mixing both is an error the
    /// compiler raises once the walks are done.
    pub(crate) event_directive: Option<(SmolStr, Range)>,
    pub(crate) uses_event_attributes: bool,

    /// Whether the template has a `{@render}` tag, and the `<slot>`
    /// standing for the first slot name seen (the latest `<slot>` of
    /// that name, as the compiler's name-keyed map keeps it) — the
    /// inputs of the `slot_snippet_conflict` check.
    pub(crate) uses_render_tags: bool,

    /// See [`crate::LintOptions::ts_scripts_transpiled`].
    pub(crate) ts_scripts_transpiled: bool,
    /// See [`crate::LintOptions::preprocess_configured`].
    pub(crate) preprocess_configured: bool,
    /// See [`crate::LintOptions::styles_preprocessed`].
    pub(crate) styles_preprocessed: bool,
    /// The component's diagnostics depend on the real output of the
    /// language server's fallback TypeScript transpile (see
    /// `crate::transpile_sensitive`).
    pub(crate) needs_real_transpile: bool,
    /// tsgo cannot print the transpile faithfully for this component
    /// (see `crate::transpile_sensitive::printed_differently_by_tsgo`).
    pub(crate) real_transpile_unavailable: bool,
    /// Where the compiler's bidi regex starts (see
    /// [`crate::LintOptions::bidi_last_index`]).
    pub(crate) bidi_last_index: u32,
    /// See [`crate::LintOptions::template_parse_accepted`].
    pub(crate) template_parse_accepted: bool,
    /// What compiling the component does to that regex.
    pub(crate) bidi_trace: crate::rules::bidi_state::BidiTrace,
    pub(crate) first_slot: Option<(SmolStr, Range)>,
    /// The error reading the config's `customElement` / `css` option
    /// throws during the analysis (see
    /// [`crate::CompileOptionsCheck::late_error`]).
    pub(crate) compile_options_late_error: Option<(crate::LateOption, Code, String)>,
}

impl<'src> LintContext<'src> {
    pub fn new(source: &'src str) -> Self {
        Self::with_positions(source, PositionMap::new(source))
    }

    /// Like [`new`], but reuses a [`PositionMap`] the caller already
    /// built for `source` (e.g. the fused native pass builds one map
    /// per file and shares it across the const-placement check and the
    /// lint walk). Saves a redundant full-source line-index scan.
    pub fn with_positions(source: &'src str, positions: PositionMap<'src>) -> Self {
        Self {
            source,
            positions,
            warnings: Vec::new(),
            ignore_stack: Vec::new(),
            runes: false,
            runes_option: None,
            maybe_runes: false,
            errored: false,
            exception: None,
            scope_tree: None,
            custom_element_info: None,
            compat: crate::compat::CompatFeatures::MODERN,
            filename: None,
            pending_template_events: std::collections::VecDeque::new(),
            template_path: Vec::new(),
            experimental_async: false,
            custom_renderer_option: crate::CustomRendererOption::Off,
            custom_element_option: false,
            custom_renderer: false,
            event_directive: None,
            uses_event_attributes: false,
            uses_render_tags: false,
            ts_scripts_transpiled: false,
            preprocess_configured: false,
            styles_preprocessed: false,
            needs_real_transpile: false,
            real_transpile_unavailable: false,
            bidi_last_index: 0,
            template_parse_accepted: false,
            bidi_trace: crate::rules::bidi_state::BidiTrace::Untouched,
            first_slot: None,
            compile_options_late_error: None,
        }
    }

    /// Push an ignore frame. Each frame is the superset of the
    /// enclosing frame plus any new codes mentioned here — mirrors
    /// upstream `push_ignore`.
    pub fn push_ignore<I: IntoIterator<Item = SmolStr>>(&mut self, codes: I) {
        let mut next: HashSet<SmolStr> = self.ignore_stack.last().cloned().unwrap_or_default();
        next.extend(codes);
        self.ignore_stack.push(next);
    }

    pub fn pop_ignore(&mut self) {
        self.ignore_stack.pop();
    }

    /// Is `code` currently suppressed by the ignore stack?
    pub fn is_ignored(&self, code: Code) -> bool {
        self.ignore_stack
            .last()
            .is_some_and(|top| top.contains(code.as_str()))
    }

    /// Emit a warning at a range. Short-circuits if the code is
    /// currently under an ignore frame.
    pub fn emit(&mut self, code: Code, message: String, range: Range) {
        if self.errored || self.is_ignored(code) {
            return;
        }
        let start = self.positions.position_of(range.start);
        let end = self.positions.position_of(range.end);
        // svelte/compiler reports 1-based line + 0-based column on
        // the Warning object but `svelte-check` itself then adds 1 to
        // column when routing to its CheckDiagnostic envelope
        // (crates/cli/src/main.rs:942 already does that). For
        // byte-parity with the bridge we match the bridge's output
        // form: 1-based line, 0-based column. CLI handles +1 column
        // at the boundary.
        self.warnings.push(Warning {
            code,
            is_error: false,
            message,
            range,
            start_line: start.line + 1,
            start_column: start.character,
            end_line: end.line + 1,
            end_column: end.character,
        });
    }

    /// Emit a compiler error at a range. Upstream raises these from
    /// the analysis phase; `svelte-ignore` comments never suppress
    /// them, so the ignore stack is not consulted.
    pub fn emit_error(&mut self, code: Code, message: String, range: Range) {
        if self.errored {
            return;
        }
        self.errored = true;
        self.warnings.clear();
        let start = self.positions.position_of(range.start);
        let end = self.positions.position_of(range.end);
        self.warnings.push(Warning {
            code,
            is_error: true,
            message,
            range,
            start_line: start.line + 1,
            start_column: start.character,
            end_line: end.line + 1,
            end_column: end.character,
        });
    }

    /// The compile failed with an error that is not shown: nothing
    /// the compiler would have reported after it comes out. An error
    /// raised first stands.
    pub(crate) fn fail_silently(&mut self) {
        if self.errored {
            return;
        }
        self.errored = true;
        self.warnings.clear();
    }

    /// The compiler crashed on the component with a JavaScript exception
    /// whose message is `message`: nothing it would have reported
    /// survives, and nothing more is reported. An error the compiler
    /// raised first stands; it would have thrown before reaching the
    /// crash.
    pub(crate) fn abort(&mut self, message: &str) {
        if self.errored {
            return;
        }
        self.errored = true;
        self.warnings.clear();
        self.exception = Some(message.to_string());
    }

    /// The exception the compiler crashed with, if it did.
    pub fn take_exception(&mut self) -> Option<String> {
        self.exception.take()
    }

    /// Keep only the warnings `keep` accepts.
    pub(crate) fn retain_warnings(&mut self, keep: impl FnMut(&Warning) -> bool) {
        self.warnings.retain(keep);
    }

    pub fn take_warnings(self) -> Vec<Warning> {
        // Emit order: preserved as-is. Upstream's warnings array is
        // built in walker visit order (per-attribute checks fire
        // before element-level checks on the same element), and
        // fixtures compare deep-equal including order.
        self.warnings
    }
}
