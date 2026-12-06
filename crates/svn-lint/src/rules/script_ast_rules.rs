//! JS/TS AST rules that fire inside `<script>` blocks.
//!
//! There is no traversal here: the scope builder's `ScriptWalker`
//! (`crate::scope`) is the ONE walk over each script body, and it
//! drives these rules through the [`ScriptRuleHooks`] callbacks at
//! the node kinds the rules care about. The hooks don't emit
//! directly — the scope build runs before the `LintContext` is ready
//! for warnings (and may run twice when the provisional runes answer
//! flips, discarding the first tree) — so each hook buffers a
//! [`ScriptRuleEvent`] on the tree builder. [`flush`] replays the
//! buffer after the `<svelte:options>` attribute warnings, in walk
//! order (module script first, then instance) and with the walk-time
//! binding warnings among them — the position and order these warnings
//! surface in upstream's analyze pipeline.
//!
//! Upstream equivalents:
//! - `perf_avoid_inline_class` → `visitors/NewExpression.js:11`
//! - `perf_avoid_nested_class` → `visitors/ClassDeclaration.js:21`
//! - `reactive_declaration_invalid_placement` → `visitors/LabeledStatement.js:90`
//! - `bidirectional_control_characters` → the Literal / TemplateLiteral visitors
//! - `legacy_component_creation` → `visitors/ExpressionStatement.js`

use oxc_ast::ast::{Expression, LabeledStatement, NewExpression, TemplateLiteral};
use smol_str::SmolStr;
use svn_core::Range;

use crate::codes::Code;
use crate::context::LintContext;
use crate::messages;
use crate::scope::{BindingKind, DeclarationKind, ScopeId};

/// One buffered rule outcome from the shared script walk.
#[derive(Clone)]
pub(crate) enum ScriptRuleEvent {
    /// A warning fully decided at walk time.
    Warning {
        code: Code,
        message: String,
        range: Range,
    },
    /// `new Callee({ target: … })` — the syntactic half of
    /// `legacy_component_creation`, matched at walk time. Whether it
    /// fires depends on `callee` resolving to a default import from a
    /// `.svelte` source, which needs the FINISHED scope tree — so the
    /// resolution happens in [`flush`].
    LegacyCreationCandidate { callee: SmolStr, range: Range },
    /// A compile error decided at walk time. The compiler throws it,
    /// so it replaces every warning and later errors.
    Error {
        code: Code,
        message: String,
        range: Range,
    },
    /// An `await` that suspends rendering (`AwaitExpression.js`). It
    /// is an error unless the `experimental.async` option is on and
    /// the file is in runes mode — both known only at flush time.
    SuspendingAwait { range: Range },
    /// A compile error whose condition also depends on what a name
    /// resolves to. The compiler asks its scopes once every binding
    /// (including the synthesized store subscriptions) exists, so the
    /// question waits for the finished tree at flush time.
    GatedError {
        gate: ErrorGate,
        code: Code,
        message: String,
        range: Range,
    },
}

/// The binding-dependent half of a [`ScriptRuleEvent::GatedError`].
#[derive(Clone)]
pub(crate) enum ErrorGate {
    /// A rune call or reference: the compiler only treats `name` as the
    /// rune when no binding of that name is visible from `scope`.
    Unshadowed { name: SmolStr, scope: ScopeId },
    /// `$host()` outside a custom-element instance script: unshadowed,
    /// and an error in the module script or when the component is not
    /// compiled as a custom element.
    Host { scope: ScopeId, module: bool },
    /// Legacy-mode rune use: an error when `name` resolves to a binding
    /// other than a store subscription. An unresolved rune name never
    /// fires: outside runes mode the compiler turns it into a store
    /// subscription.
    NotStoreSub { name: SmolStr, scope: ScopeId },
    /// `object.$$name`: an error when `object` is a `$props()` rest
    /// binding.
    RestProp { object: SmolStr, scope: ScopeId },
    /// An exported name that is derived state.
    DerivedExport { name: SmolStr, scope: ScopeId },
    /// An exported name that is state the component reassigns.
    ReassignedStateExport { name: SmolStr, scope: ScopeId },
    /// A variable of the instance script's top level: an error when
    /// one of the names it declares is an import, which the compiler
    /// keeps in the module's scope whichever script imports it.
    ModuleImport { names: Vec<SmolStr> },
}

impl ErrorGate {
    fn fires(&self, ctx: &LintContext<'_>) -> bool {
        let Some(tree) = &ctx.scope_tree else {
            return false;
        };
        match self {
            Self::Unshadowed { name, scope } => tree.resolve(*scope, name).is_none(),
            Self::Host { scope, module } => {
                tree.resolve(*scope, "$host").is_none()
                    && (*module || ctx.custom_element_info.is_none())
            }
            Self::NotStoreSub { name, scope } => tree
                .resolve(*scope, name)
                .is_some_and(|b| tree.binding(b).kind != BindingKind::StoreSub),
            Self::DerivedExport { name, scope } => tree
                .resolve(*scope, name)
                .is_some_and(|b| tree.binding(b).kind == BindingKind::Derived),
            Self::ReassignedStateExport { name, scope } => {
                tree.resolve(*scope, name).is_some_and(|b| {
                    let b = tree.binding(b);
                    matches!(b.kind, BindingKind::State | BindingKind::RawState) && b.reassigned
                })
            }
            Self::ModuleImport { names } => names.iter().any(|name| {
                tree.scope(tree.module_root)
                    .declarations
                    .get(name)
                    .is_some_and(|b| tree.binding(*b).declaration_kind == DeclarationKind::Import)
            }),
            Self::RestProp { object, scope } => tree.resolve(*scope, object).is_some_and(|b| {
                let b = tree.binding(b);
                b.kind == BindingKind::RestProp && b.declaration_kind != DeclarationKind::Synthetic
            }),
        }
    }
}

impl ScriptRuleEvent {
    /// The source range the event reports.
    pub(crate) fn range(&self) -> Range {
        match self {
            Self::Warning { range, .. }
            | Self::LegacyCreationCandidate { range, .. }
            | Self::Error { range, .. }
            | Self::SuspendingAwait { range }
            | Self::GatedError { range, .. } => *range,
        }
    }
}

/// Per-script-walk configuration for the rule hooks. Carried as
/// `Option<ScriptRuleHooks>` by the scope builder's `ScriptWalker`:
/// `Some` for the module / instance script walks and for the template
/// expression walks (whose events are kept apart and replayed in
/// template order).
///
/// The walker's `function_depth` convention matches upstream's
/// analyze-phase convention byte-for-byte — the module root scope has
/// depth 0 and the instance root depth 1 (the implicit component
/// function) — so hooks read the walker's counter directly. The
/// walker's `rune_bump` (a `$derived(…)`-argument elevation applied
/// only to recorded references) is deliberately NOT included:
/// upstream's perf visitors consult `scope.function_depth`, which the
/// rune bump never touches.
#[derive(Clone, Copy)]
pub(crate) struct ScriptRuleHooks {
    /// The file's runes mode. The retained scope tree is always the
    /// one built under the FINAL runes answer (a flip triggers a
    /// rebuild that discards the first buffer), so this matches
    /// `ctx.runes` at flush time.
    pub runes: bool,
    /// Instance script vs module script.
    pub is_instance: bool,
    /// A preprocessor turns the script into JavaScript before the
    /// compiler runs, and svelte-check maps the compiler's positions
    /// back through the transpiler's source map.
    pub transpiled: bool,
}

/// Does any active ignore frame mention `code`? Upstream's per-node
/// stack union — an ignore above a statement suppresses warnings
/// anchored anywhere in the subtree.
fn is_ignored(frames: &[Vec<SmolStr>], code: Code) -> bool {
    frames
        .iter()
        .any(|frame| frame.iter().any(|c| c.as_str() == code.as_str()))
}

/// Matches upstream's `regex_bidirectional_control_characters`.
fn has_bidi_char(code_points: impl IntoIterator<Item = u32>) -> bool {
    code_points
        .into_iter()
        .any(|c| matches!(c, 0x202A..=0x202E | 0x2066..=0x2069))
}

impl ScriptRuleHooks {
    /// Class-declaration statement (named or exported).
    ///
    /// `perf_avoid_nested_class`, in either mode. Upstream
    /// (`visitors/ClassDeclaration.js:21`):
    ///   allowed_depth = ast_type === 'module' ? 0 : 1;
    ///   if (scope.function_depth > allowed_depth) w.perf_avoid_nested_class(node);
    /// Exported class declarations are syntactically top-level, so
    /// they sit exactly at the allowed depth and can never trip the
    /// check — running it uniformly for every class-declaration
    /// statement is safe.
    pub fn class_declaration(
        &self,
        events: &mut Vec<ScriptRuleEvent>,
        frames: &[Vec<SmolStr>],
        function_depth: u32,
        range: Range,
    ) {
        let allowed = if self.is_instance { 1 } else { 0 };
        if function_depth > allowed && !is_ignored(frames, Code::perf_avoid_nested_class) {
            events.push(ScriptRuleEvent::Warning {
                code: Code::perf_avoid_nested_class,
                message: messages::perf_avoid_nested_class(),
                range,
            });
        }
    }

    /// `perf_avoid_inline_class`: `new (class {…})` at any
    /// function_depth > 0. Upstream (`visitors/NewExpression.js:11`)
    /// fires only when `callee` is a ClassExpression.
    pub fn new_expression(
        &self,
        events: &mut Vec<ScriptRuleEvent>,
        frames: &[Vec<SmolStr>],
        function_depth: u32,
        ne: &NewExpression<'_>,
        range: Range,
    ) {
        // acorn keeps no node for parentheses: `new (class {})` has the
        // class itself as its callee.
        if function_depth > 0
            && matches!(ne.callee.without_parentheses(), Expression::ClassExpression(_))
            && !is_ignored(frames, Code::perf_avoid_inline_class)
        {
            events.push(ScriptRuleEvent::Warning {
                code: Code::perf_avoid_inline_class,
                message: messages::perf_avoid_inline_class(),
                range,
            });
        }
    }

    /// `reactive_declaration_invalid_placement`: a `$:` label that's
    /// not a DIRECT child of the INSTANCE script's Program. Upstream
    /// compares the label's parent against Program
    /// (`LabeledStatement.js:90`), so a bare block or if body at
    /// depth 0 still fires (verified against the compiler). Fires
    /// outside runes mode only — the error path inside runes handles
    /// the label instead.
    pub fn labeled_statement(
        &self,
        events: &mut Vec<ScriptRuleEvent>,
        frames: &[Vec<SmolStr>],
        at_program_top: bool,
        lbl: &LabeledStatement<'_>,
        range: Range,
    ) {
        if lbl.label.name != "$" {
            return;
        }
        let is_reactive_statement = self.is_instance && at_program_top;
        if self.runes && is_reactive_statement {
            events.push(ScriptRuleEvent::Error {
                code: Code::legacy_reactive_statement_invalid,
                message: messages::legacy_reactive_statement_invalid(),
                range,
            });
        }
        if !self.runes
            && !is_reactive_statement
            && !is_ignored(frames, Code::reactive_declaration_invalid_placement)
        {
            events.push(ScriptRuleEvent::Warning {
                code: Code::reactive_declaration_invalid_placement,
                message: messages::reactive_declaration_invalid_placement(),
                range,
            });
        }
    }

    /// `bidirectional_control_characters` on a string literal. `warned`
    /// is the set of literal starts the compiler's stateful search
    /// reports (`bidi_state`); `None` when the file holds no bidi
    /// character.
    pub fn string_literal(
        &self,
        events: &mut Vec<ScriptRuleEvent>,
        frames: &[Vec<SmolStr>],
        warned: Option<&std::collections::HashSet<u32>>,
        value: impl IntoIterator<Item = u32>,
        range: Range,
    ) {
        let warns = match warned {
            Some(set) => set.contains(&range.start),
            None => has_bidi_char(value),
        };
        if warns && !is_ignored(frames, Code::bidirectional_control_characters) {
            events.push(ScriptRuleEvent::Warning {
                code: Code::bidirectional_control_characters,
                message: messages::bidirectional_control_characters(),
                range,
            });
        }
    }

    /// `bidirectional_control_characters` on a template literal's
    /// quasis. The compiler visits the substitutions first, so the
    /// caller walks them before calling this. `warned` as in
    /// [`Self::string_literal`].
    pub fn template_literal(
        &self,
        events: &mut Vec<ScriptRuleEvent>,
        frames: &[Vec<SmolStr>],
        warned: Option<&std::collections::HashSet<u32>>,
        tl: &TemplateLiteral<'_>,
        base_offset: u32,
    ) {
        for q in &tl.quasis {
            let warns = match warned {
                Some(set) => set.contains(&(q.span.start + base_offset)),
                None => has_bidi_char(
                    q.value
                        .cooked
                        .iter()
                        .flat_map(|s| s.chars().map(|c| c.to_u32())),
                ),
            };
            if warns && !is_ignored(frames, Code::bidirectional_control_characters) {
                // TypeScript's output maps a template chunk from the
                // delimiter before it (the backtick or the `}` closing
                // the previous substitution), so a transpiled script's
                // position lands there.
                let start = q.span.start + base_offset - u32::from(self.transpiled);
                events.push(ScriptRuleEvent::Warning {
                    code: Code::bidirectional_control_characters,
                    message: messages::bidirectional_control_characters(),
                    range: Range::new(start, q.span.end + base_offset),
                });
            }
        }
    }

    /// Upstream `visitors/ExpressionStatement.js` — the Svelte 4
    /// class-instantiation pattern `new ComponentName({ target: … })`
    /// that no longer works in Svelte 5. Fires from expression
    /// STATEMENTS only, so `throw new App({target})` and
    /// `const app = new App({target})` do not warn (verified against
    /// the compiler). The callee-resolution half runs at flush time.
    pub fn expression_statement(
        &self,
        events: &mut Vec<ScriptRuleEvent>,
        frames: &[Vec<SmolStr>],
        expr: &Expression<'_>,
        base_offset: u32,
    ) {
        let Some((callee, span)) = legacy_creation_candidate(expr) else {
            return;
        };
        if is_ignored(frames, Code::legacy_component_creation) {
            return;
        }
        events.push(ScriptRuleEvent::LegacyCreationCandidate {
            callee: SmolStr::from(callee),
            range: Range::new(span.start + base_offset, span.end + base_offset),
        });
    }
}

/// The syntactic half of `legacy_component_creation`: a `new` on a
/// bare identifier with exactly one argument — an ObjectExpression
/// carrying a `target` property. `new Foo()` and `new Foo({})`
/// deliberately skip.
fn legacy_creation_candidate<'a>(expr: &'a Expression<'_>) -> Option<(&'a str, oxc_span::Span)> {
    let Expression::NewExpression(ne) = expr else {
        return None;
    };
    let Expression::Identifier(callee) = &ne.callee else {
        return None;
    };
    if ne.arguments.len() != 1 {
        return None;
    }
    let arg = ne.arguments[0].as_expression()?;
    let Expression::ObjectExpression(obj) = arg else {
        return None;
    };
    let has_target = obj.properties.iter().any(|p| {
        let key = match p {
            oxc_ast::ast::ObjectPropertyKind::ObjectProperty(op) => &op.key,
            oxc_ast::ast::ObjectPropertyKind::MethodProperty(m) => &m.key,
            oxc_ast::ast::ObjectPropertyKind::SpreadProperty(_) => return false,
        };
        matches!(key, oxc_ast::ast::PropertyKey::StaticIdentifier(k) if k.name.as_str() == "target")
    });
    has_target.then(|| (callee.name.as_str(), ne.span))
}

/// Replay the buffered events in walk order, with the walk-time
/// binding warnings (`walk_time`) among them where the same walks
/// raise them. Runs after the `<svelte:options>` attribute warnings
/// (see the module doc), with the finished scope tree
/// available on `ctx` for the `legacy_component_creation` callee
/// resolution: the callee must be a default import from a `.svelte`
/// source.
pub(crate) fn flush(
    events: Vec<ScriptRuleEvent>,
    walk_time: Vec<crate::rules::binding_rules::WalkTimeWarning>,
    ctx: &mut LintContext<'_>,
) {
    // A walk-time warning recorded after `order` events goes between
    // event `order - 1` and event `order`.
    let mut walk_time = walk_time.into_iter().peekable();
    for (index, event) in events.into_iter().enumerate() {
        while let Some((_, range, code, message)) =
            walk_time.next_if(|(order, ..)| *order as usize <= index)
        {
            ctx.emit(code, message, range);
        }
        emit_event(event, ctx);
    }
    for (_, range, code, message) in walk_time {
        ctx.emit(code, message, range);
    }
}

/// Emit the pending template-expression events that start before
/// `until`. The template walk calls this as it passes each node's
/// expressions, so the warnings interleave with the element and block
/// warnings the way the compiler's single template walk produces them,
/// under the ignore frames active at that point.
pub(crate) fn flush_template_events_before(until: u32, ctx: &mut LintContext<'_>) {
    while ctx
        .pending_template_events
        .front()
        .is_some_and(|e| e.range().start < until)
    {
        if let Some(event) = ctx.pending_template_events.pop_front() {
            emit_event(event, ctx);
        }
    }
}

fn emit_event(event: ScriptRuleEvent, ctx: &mut LintContext<'_>) {
    match event {
        ScriptRuleEvent::Error {
            code,
            message,
            range,
        } => ctx.emit_error(code, message, range),
        ScriptRuleEvent::GatedError {
            gate,
            code,
            message,
            range,
        } => {
            if gate.fires(ctx) {
                ctx.emit_error(code, message, range);
            }
        }
        ScriptRuleEvent::SuspendingAwait { range } => {
            if !ctx.experimental_async {
                ctx.emit_error(
                    Code::experimental_async,
                    messages::experimental_async(),
                    range,
                );
            } else if !ctx.runes {
                ctx.emit_error(
                    Code::legacy_await_invalid,
                    messages::legacy_await_invalid(),
                    range,
                );
            }
        }
        ScriptRuleEvent::Warning {
            code,
            message,
            range,
        } => ctx.emit(code, message, range),
        ScriptRuleEvent::LegacyCreationCandidate { callee, range } => {
            let Some(tree) = &ctx.scope_tree else {
                return;
            };
            let Some(bid) = tree.resolve_from_template(&callee) else {
                return;
            };
            let is_svelte_default_import = matches!(
                &tree.binding(bid).initial,
                crate::scope::InitialKind::Import { source, is_default: true }
                    if source.ends_with(".svelte")
            );
            if is_svelte_default_import {
                ctx.emit(
                    Code::legacy_component_creation,
                    messages::legacy_component_creation(),
                    range,
                );
            }
        }
    }
}
