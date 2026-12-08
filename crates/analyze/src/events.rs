//! Event-dispatcher analysis — the `createEventDispatcher` side of a
//! component's public surface.
//!
//! Mirrors upstream's split between
//! `svelte2tsx/src/svelte2tsx/nodes/ComponentEvents.ts` (the typed
//! `createEventDispatcher<T>()` source extraction) and the
//! untyped-event-name collection that feeds the `$$Events` synthesis.
//! Kept separate from `props.rs` (which mirrors `ExportedNames.ts`)
//! because Props and Events are independent concerns: a component can
//! have either, both, or neither, and emit consumes them through
//! distinct paths.
//!
//! The functions here detect:
//!
//! - the local name(s) a dispatcher was bound to
//!   (`const dispatch = createEventDispatcher()`), including aliased
//!   imports and the typed vs untyped distinction;
//! - every event name passed to a `dispatch('name')` call, walking all
//!   expression positions (not just bare call statements);
//! - the `<T>` type-argument source slices of typed dispatchers, which
//!   the caller chains into the `$$Events` type.

use oxc_ast::ast::{BindingPattern, Expression, Statement};
use oxc_span::GetSpan;

/// SVELTE-4-COMPAT — typed-events narrowing source.
///
/// Find every assigned `createEventDispatcher<T>()` call (top-level
/// and nested under function/block/if bodies) in `program` and
/// return the source slices of each `T` in declaration order. Caller
/// chains them into a source-order spread (`Omit<T1, keyof T2> & T2 …`)
/// so multi-dispatcher components mirror upstream
/// `ComponentEvents.toDefString()`'s
/// `...__sveltets_2_toEventTypings<T>()` shape.
///
/// Resolves aliased imports (`import { createEventDispatcher as d }`)
/// so `d<T>()` calls also match. Untyped `createEventDispatcher()`
/// calls are silently skipped here — caller picks them up via
/// `find_dispatcher_local_names` + `find_dispatched_event_names`.
///
/// Every typed dispatcher's `<T>` is returned, not only the first, so a
/// component with several dispatchers, or with typed and untyped ones
/// mixed, keeps all of its event signatures.
pub fn find_dispatcher_event_type_sources(
    program: &oxc_ast::ast::Program<'_>,
    source: &str,
) -> Vec<String> {
    let ctor_locals = collect_ctor_locals(program);
    let mut out = Vec::new();
    // Only count dispatchers ASSIGNED to a
    // BindingIdentifier (`const x = createEventDispatcher<T>()`) —
    // matches upstream's `processInstanceScriptContent.ts:271`
    // requirement (the dispatcher must be reachable as a callable
    // identifier for `dispatch('foo', …)` later). Bare expression
    // statements like `createEventDispatcher<{foo: string}>();` get
    // dropped because upstream never reaches them via
    // `setEventDispatcher`. Walk recursively through function/block/
    // if bodies so nested declarations land too.
    let mut handle_var_decl = |decl: &oxc_ast::ast::VariableDeclaration<'_>| {
        for d in &decl.declarations {
            if !matches!(&d.id, BindingPattern::BindingIdentifier(_)) {
                continue;
            }
            let Some(init) = &d.init else { continue };
            if let Some(slice) = dispatcher_type_arg_slice(init, source, &ctor_locals) {
                out.push(slice);
            }
        }
    };
    for stmt in &program.body {
        crate::ast_walk::walk_statement_descend(stmt, &mut |node| match node {
            crate::ast_walk::WalkNode::Statement(Statement::VariableDeclaration(decl)) => {
                handle_var_decl(decl);
            }
            crate::ast_walk::WalkNode::Statement(Statement::ExportDeclaration(ed)) => {
                if let oxc_ast::ast::Declaration::VariableDeclaration(decl) = &ed.declaration {
                    handle_var_decl(decl);
                }
            }
            crate::ast_walk::WalkNode::ForInitVarDecl(decl) => handle_var_decl(decl),
            _ => {}
        });
    }
    out
}

/// Find the typed-dispatcher locals — the subset of
/// `find_dispatcher_local_names` whose `createEventDispatcher`
/// call was given an explicit `<T>` type argument.
///
/// Used by emit to compute the UNTYPED-only dispatcher locals: the
/// difference (`all_locals \ typed_locals`) is then scanned with
/// `find_dispatched_event_names` to pull out untyped-dispatched
/// names without double-counting names already covered by typed
/// dispatcher type args.
pub fn find_typed_dispatcher_local_names(program: &oxc_ast::ast::Program<'_>) -> Vec<String> {
    let ctor_locals = collect_ctor_locals(program);
    let mut out = Vec::new();
    collect_dispatcher_locals_via_walker(program, &ctor_locals, true, &mut out);
    out
}

/// Find local names bound to a `createEventDispatcher(...)` call at
/// top level: `const NAME = createEventDispatcher(...)` (any
/// type-arg form). Resolves `import { createEventDispatcher as
/// alias }` so `alias()` is also recognised. Returns ALL such
/// bindings — multiple dispatchers per file are allowed.
///
/// Used by [`find_dispatched_event_names`] to scope the
/// event-name scan to actual dispatcher calls.
pub fn find_dispatcher_local_names(program: &oxc_ast::ast::Program<'_>) -> Vec<String> {
    let ctor_locals = collect_ctor_locals(program);
    let mut out = Vec::new();
    collect_dispatcher_locals_via_walker(program, &ctor_locals, false, &mut out);
    out
}

/// Find local names bound to an UNTYPED
/// `createEventDispatcher()` call (no `<T>` type argument). Mirrors
/// upstream's per-call-typed-vs-untyped check
/// (`ComponentEvents.ts:256-264`): a call like `dispatch('foo', …)`
/// only contributes 'foo' to the events surface when at least one
/// dispatcher binding with that NAME is untyped.
///
/// Subtracting the typed dispatcher names from all dispatcher names would
/// be wrong: it excludes a top-level untyped dispatcher SHADOWED by a
/// nested typed dispatcher with the same name. This helper lists names
/// that have AT LEAST ONE untyped binding anywhere in the script
/// (regardless of whether other bindings with the same name are typed) —
/// matching upstream's `eventDispatchers.some(d => !d.typing && d.name ===
/// call.name)` check.
pub fn find_untyped_dispatcher_local_names(program: &oxc_ast::ast::Program<'_>) -> Vec<String> {
    let ctor_locals = collect_ctor_locals(program);
    let mut all: Vec<String> = Vec::new();
    collect_dispatcher_locals_via_walker(program, &ctor_locals, false, &mut all);
    let mut typed: Vec<String> = Vec::new();
    collect_dispatcher_locals_via_walker(program, &ctor_locals, true, &mut typed);
    // A name has at least one untyped binding iff its multiset
    // count in `all` exceeds its count in `typed` — same name can
    // appear once typed AND once untyped under shadowing, and the
    // untyped binding still makes the name "reachable" as untyped.
    let mut counts_all: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for n in &all {
        *counts_all.entry(n.clone()).or_default() += 1;
    }
    let mut counts_typed: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for n in &typed {
        *counts_typed.entry(n.clone()).or_default() += 1;
    }
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for n in all {
        let total = counts_all.get(&n).copied().unwrap_or(0);
        let typed_count = counts_typed.get(&n).copied().unwrap_or(0);
        if total > typed_count && seen.insert(n.clone()) {
            out.push(n);
        }
    }
    out
}

/// Walk every VariableDeclaration in `program` (including nested,
/// in for-init slots, inside function bodies, in catch handlers,
/// etc.) and append the names of `BindingIdentifier`s whose init is
/// a `<ctor-local>(...)` dispatcher call. When `typed_only` is true,
/// only declarators whose call has an explicit `<T>` type argument
/// contribute.
///
/// Driven by [`crate::ast_walk::walk_statement_descend`] — every
/// VariableDeclaration in the program reaches the closure once, no
/// matter where the AST hides it (block bodies, loop init slots,
/// switch case bodies, IIFEs, exported wrappers). Adding a new
/// container means adding a single descent arm to `walk_statement_
/// descend`, not 7 walker arms.
fn collect_dispatcher_locals_via_walker(
    program: &oxc_ast::ast::Program<'_>,
    ctor_locals: &std::collections::HashSet<String>,
    typed_only: bool,
    out: &mut Vec<String>,
) {
    let mut handle_var_decl = |decl: &oxc_ast::ast::VariableDeclaration<'_>| {
        for d in &decl.declarations {
            let Some(init) = &d.init else { continue };
            let Expression::CallExpression(call) = init else {
                continue;
            };
            let Expression::Identifier(id) = &call.callee else {
                continue;
            };
            if !ctor_locals.contains(id.name.as_str()) {
                continue;
            }
            if typed_only && call.type_arguments.is_none() {
                continue;
            }
            if let BindingPattern::BindingIdentifier(bid) = &d.id {
                out.push(bid.name.to_string());
            }
        }
    };
    for stmt in &program.body {
        crate::ast_walk::walk_statement_descend(stmt, &mut |node| match node {
            crate::ast_walk::WalkNode::Statement(Statement::VariableDeclaration(decl)) => {
                handle_var_decl(decl);
            }
            crate::ast_walk::WalkNode::Statement(Statement::ExportDeclaration(ed)) => {
                if let oxc_ast::ast::Declaration::VariableDeclaration(decl) = &ed.declaration {
                    handle_var_decl(decl);
                }
            }
            crate::ast_walk::WalkNode::ForInitVarDecl(decl) => handle_var_decl(decl),
            _ => {}
        });
    }
}

/// The local name `createEventDispatcher` is imported under, as
/// upstream's `checkIfImportIsEventDispatcher` decides it: the first
/// `svelte` import declaration that names `createEventDispatcher`
/// (directly or aliased) wins, and within it the first such specifier.
/// Any further alias of the same import is not a dispatcher
/// constructor. Returned as a set (of at most one name) for the
/// callers that test membership.
pub fn collect_ctor_locals(
    program: &oxc_ast::ast::Program<'_>,
) -> std::collections::HashSet<String> {
    let mut ctor_locals = std::collections::HashSet::new();
    for stmt in &program.body {
        let Statement::ImportDeclaration(decl) = stmt else {
            continue;
        };
        if decl.source.value != "svelte" {
            continue;
        }
        let Some(specifiers) = &decl.specifiers else {
            continue;
        };
        let first = specifiers.iter().find_map(|spec| {
            let oxc_ast::ast::ImportDeclarationSpecifier::ImportSpecifier(s) = spec else {
                return None;
            };
            // `imported` is the source-side name; `local` is the
            // value the user calls in this module. For the
            // un-aliased form they're identical.
            let is_ctor = match &s.imported {
                oxc_ast::ast::ModuleExportName::IdentifierName(n) => {
                    n.name == "createEventDispatcher"
                }
                oxc_ast::ast::ModuleExportName::IdentifierReference(r) => {
                    r.name == "createEventDispatcher"
                }
                oxc_ast::ast::ModuleExportName::StringLiteral(l) => {
                    l.value == "createEventDispatcher"
                }
            };
            is_ctor.then(|| s.local.name.to_string())
        });
        if let Some(local) = first {
            ctor_locals.insert(local);
            break;
        }
    }
    ctor_locals
}

/// Scan `program` for `<dispatcher>(<string-literal>, ...)` calls
/// where `<dispatcher>` is one of `dispatcher_locals`. Returns the
/// union of distinct event-name string literals in source order.
///
/// Used by the untyped-dispatcher synth path
/// (`<script strictEvents>` or runes mode without `interface
/// $$Events` and without an explicit `createEventDispatcher<T>()`
/// type arg). Each name flows into a synthesized `type $$Events =
/// { name1: any, name2: any, … }` so the consumer-side `$on('name',
/// cb)` resolves cb to `(e: any) => any` — narrowed from "any
/// string" to the actual dispatched-name set.
pub fn find_dispatched_event_names(program: &oxc_ast::ast::Program<'_>) -> Vec<String> {
    // svelte2tsx looks at every node of the script once, in source
    // order, parents before children. A dispatcher or a `NAME =
    // 'literal'` binding counts from its declaration on, its own
    // initializer included, so a call written before the declaration
    // registers nothing. Every call expression is looked at, wherever it
    // sits: behind `as`, in an optional call, in a class body.
    let mut collector = DispatchedNames {
        ctor_locals: collect_ctor_locals(program),
        literal_vars: std::collections::HashMap::new(),
        dispatcher_locals: std::collections::HashSet::new(),
        seen: std::collections::HashSet::new(),
        out: Vec::new(),
    };
    oxc_ast_visit::Visit::visit_program(&mut collector, program);
    collector.out
}

struct DispatchedNames {
    ctor_locals: std::collections::HashSet<String>,
    literal_vars: std::collections::HashMap<String, String>,
    dispatcher_locals: std::collections::HashSet<String>,
    seen: std::collections::HashSet<String>,
    out: Vec<String>,
}

impl<'a> oxc_ast_visit::Visit<'a> for DispatchedNames {
    fn visit_variable_declarator(&mut self, d: &oxc_ast::ast::VariableDeclarator<'a>) {
        // Any declaration kind counts, `let` and `var` as much as
        // `const`: svelte2tsx does not ask whether the name is
        // reassigned.
        if let BindingPattern::BindingIdentifier(bid) = &d.id {
            match &d.init {
                Some(Expression::StringLiteral(s)) => {
                    if let Some(value) = s.value.as_str() {
                        self.literal_vars
                            .insert(bid.name.to_string(), value.to_string());
                    }
                }
                // Only an untyped `createEventDispatcher()` has its
                // event names read off its calls.
                Some(Expression::CallExpression(call))
                    if call.type_arguments.is_none()
                        && matches!(
                            &call.callee,
                            Expression::Identifier(callee)
                                if self.ctor_locals.contains(callee.name.as_str())
                        ) =>
                {
                    self.dispatcher_locals.insert(bid.name.to_string());
                }
                _ => {}
            }
        }
        oxc_ast_visit::walk::walk_variable_declarator(self, d);
    }

    fn visit_call_expression(&mut self, call: &oxc_ast::ast::CallExpression<'a>) {
        // `<dispatcher>(<name>, …)`: the name is a string literal, or an
        // identifier bound to one earlier in the script.
        if let Expression::Identifier(id) = &call.callee
            && self.dispatcher_locals.contains(id.name.as_str())
            && let Some(first) = call.arguments.first().and_then(|a| a.as_expression())
        {
            let resolved = match first {
                Expression::StringLiteral(s) => s.value.as_str().map(str::to_string),
                Expression::Identifier(id) => self.literal_vars.get(id.name.as_str()).cloned(),
                _ => None,
            };
            if let Some(name) = resolved
                && self.seen.insert(name.clone())
            {
                self.out.push(name);
            }
        }
        oxc_ast_visit::walk::walk_call_expression(self, call);
    }
}

/// AST-based check: does `program` contain at least one call to
/// `createEventDispatcher(...)` (typed or untyped, top-level or
/// nested in an initializer / function body)? Resolves aliased
/// imports (`import { createEventDispatcher as d }`) so `d()` is
/// also counted (#3b slice). Used by the default-export shape
/// decision to choose between the
/// `__sveltets_2_fn_component`-equivalent `Component<P, X, B>`
/// shape (no events) and the iso-component interface (events
/// present).
///
/// Substring detection on raw source text false-positives on
/// comments (`// uses createEventDispatcher`), string literals, and
/// unused imports — none of which actually emit events. The AST
/// walk only fires on real call expressions.
pub fn has_event_dispatcher_call(program: &oxc_ast::ast::Program<'_>) -> bool {
    let ctor_locals = collect_ctor_locals(program);
    let mut found = false;
    for stmt in &program.body {
        crate::ast_walk::walk_statement_descend(stmt, &mut |node| {
            if found {
                return;
            }
            let exprs: Vec<&Expression<'_>> = match node {
                crate::ast_walk::WalkNode::Statement(s) => statement_local_exprs(s),
                crate::ast_walk::WalkNode::ForInitVarDecl(decl) => decl
                    .declarations
                    .iter()
                    .filter_map(|d| d.init.as_ref())
                    .collect(),
            };
            if exprs
                .iter()
                .any(|e| expression_has_dispatcher_call_local(e, &ctor_locals))
            {
                found = true;
            }
        });
        if found {
            return true;
        }
    }
    false
}

/// Surface the expressions that hang directly off `stmt` (init for a
/// VariableDeclaration / ExportNamedDeclaration's wrapped VarDecl,
/// the bare expression of an ExpressionStatement). The walker handles
/// descent into nested function bodies / control-flow children
/// separately, so this stays a non-recursive scan.
fn statement_local_exprs<'a, 'b>(stmt: &'a Statement<'b>) -> Vec<&'a Expression<'b>> {
    match stmt {
        Statement::VariableDeclaration(decl) => decl
            .declarations
            .iter()
            .filter_map(|d| d.init.as_ref())
            .collect(),
        Statement::ExpressionStatement(es) => vec![&es.expression],
        Statement::ExportDeclaration(ed) => match &ed.declaration {
            oxc_ast::ast::Declaration::VariableDeclaration(decl) => decl
                .declarations
                .iter()
                .filter_map(|d| d.init.as_ref())
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Local-only expression scan: does `expr` contain a dispatcher call
/// at THIS expression level (or in a sub-expression that isn't a
/// function/arrow body)? The walker handles descent into nested
/// function bodies separately, so this stays a non-recursive scan
/// across structural expression operators.
fn expression_has_dispatcher_call_local(
    expr: &Expression<'_>,
    ctor_locals: &std::collections::HashSet<String>,
) -> bool {
    match expr {
        Expression::CallExpression(call) => {
            if let Expression::Identifier(id) = &call.callee
                && ctor_locals.contains(id.name.as_str())
            {
                return true;
            }
            if expression_has_dispatcher_call_local(&call.callee, ctor_locals) {
                return true;
            }
            call.arguments.iter().any(|a| {
                a.as_expression()
                    .is_some_and(|e| expression_has_dispatcher_call_local(e, ctor_locals))
            })
        }
        // Stop at function/arrow bodies — `walk_statement_descend`
        // surfaces those statements as separate visits.
        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => false,
        Expression::ParenthesizedExpression(p) => {
            expression_has_dispatcher_call_local(&p.expression, ctor_locals)
        }
        Expression::TSAsExpression(t) => {
            expression_has_dispatcher_call_local(&t.expression, ctor_locals)
        }
        Expression::TSSatisfiesExpression(t) => {
            expression_has_dispatcher_call_local(&t.expression, ctor_locals)
        }
        Expression::TSNonNullExpression(t) => {
            expression_has_dispatcher_call_local(&t.expression, ctor_locals)
        }
        _ => false,
    }
}

/// If `expr` is a `<dispatcher-local><T>(...)` call with an
/// explicit type argument, return `T`'s source text. The
/// `ctor_locals` set is the alias-aware list of names that resolve
/// to `createEventDispatcher` (see [`collect_ctor_locals`]).
fn dispatcher_type_arg_slice(
    expr: &Expression<'_>,
    source: &str,
    ctor_locals: &std::collections::HashSet<String>,
) -> Option<String> {
    let Expression::CallExpression(call) = expr else {
        return None;
    };
    match &call.callee {
        Expression::Identifier(id) if ctor_locals.contains(id.name.as_str()) => {}
        _ => return None,
    }
    let tp = call.type_arguments.as_ref()?;
    let arg = tp.params.first()?;
    let span = arg.span();
    source
        .get(span.start as usize..span.end as usize)
        .map(str::to_string)
}

/// Collect every property-signature name from every inline-type-literal
/// typed dispatcher in this program. Used by emit to detect names shared
/// across multiple typed dispatchers — upstream's `addToEvents` collapses
/// such duplicates to `CustomEvent<any>` via the dispatchedEvents-set
/// override; we route the duplicates through the untyped-names layer,
/// which is applied last and types each name as `CustomEvent<any>`.
///
/// Returns names in walk order, with duplicates retained — caller
/// can dedupe to find the names that appeared >= 2 times.
pub fn collect_inline_typed_dispatcher_member_names(
    program: &oxc_ast::ast::Program<'_>,
) -> Vec<String> {
    let ctor_locals = collect_ctor_locals(program);
    // Mirror upstream's `getIdentifierValue` /
    // `getVariableAtTopLevel` (`ComponentEvents.ts:319`) — computed
    // property keys like `[EVENT]` resolve against top-level
    // `const EVENT = 'literal'` declarations. We collect those
    // bindings once and pass them down so member-name extraction
    // sees the resolved literal.
    let literal_vars = collect_top_level_string_const_literals(program);
    let mut out = Vec::new();
    let mut handle_var_decl = |decl: &oxc_ast::ast::VariableDeclaration<'_>| {
        for d in &decl.declarations {
            if !matches!(&d.id, BindingPattern::BindingIdentifier(_)) {
                continue;
            }
            let Some(init) = &d.init else { continue };
            expression_collect_inline_typed_members(init, &ctor_locals, &literal_vars, &mut out);
        }
    };
    for stmt in &program.body {
        crate::ast_walk::walk_statement_descend(stmt, &mut |node| match node {
            crate::ast_walk::WalkNode::Statement(Statement::VariableDeclaration(decl)) => {
                handle_var_decl(decl);
            }
            crate::ast_walk::WalkNode::Statement(Statement::ExportDeclaration(ed)) => {
                if let oxc_ast::ast::Declaration::VariableDeclaration(decl) = &ed.declaration {
                    handle_var_decl(decl);
                }
            }
            crate::ast_walk::WalkNode::ForInitVarDecl(decl) => handle_var_decl(decl),
            _ => {}
        });
    }
    out
}

/// Walk the program's TOP-LEVEL `const NAME = 'literal'`
/// bindings and return them as a name → value map. Mirrors upstream's
/// `getVariableAtTopLevel` (`ComponentEvents.ts:339`) which only
/// considers bindings at module scope when resolving computed
/// property names. Locals declared inside functions / blocks are
/// intentionally NOT walked — upstream doesn't see them either.
fn collect_top_level_string_const_literals(
    program: &oxc_ast::ast::Program<'_>,
) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    for stmt in &program.body {
        // Accept both bare `let/const/var x = '…'` and `export
        // let/const/var x = '…'`. Upstream's `getVariableAtTopLevel`
        // (`ComponentEvents.ts:339`) walks every top-level
        // VariableDeclaration regardless of kind or `export` wrapping.
        let decl = match stmt {
            Statement::VariableDeclaration(decl) => decl.as_ref(),
            Statement::ExportDeclaration(ed) => match &ed.declaration {
                oxc_ast::ast::Declaration::VariableDeclaration(decl) => decl.as_ref(),
                _ => continue,
            },
            _ => continue,
        };
        for d in &decl.declarations {
            let BindingPattern::BindingIdentifier(bid) = &d.id else {
                continue;
            };
            let Some(Expression::StringLiteral(s)) = &d.init else {
                continue;
            };
            let Some(value) = s.value.as_str() else {
                continue;
            };
            out.insert(bid.name.to_string(), value.to_string());
        }
    }
    out
}

fn expression_collect_inline_typed_members(
    expr: &Expression<'_>,
    ctor_locals: &std::collections::HashSet<String>,
    literal_vars: &std::collections::HashMap<String, String>,
    out: &mut Vec<String>,
) {
    let Expression::CallExpression(call) = expr else {
        return;
    };
    let Expression::Identifier(id) = &call.callee else {
        return;
    };
    if !ctor_locals.contains(id.name.as_str()) {
        return;
    }
    let Some(tp) = call.type_arguments.as_ref() else {
        return;
    };
    let Some(arg) = tp.params.first() else {
        return;
    };
    let oxc_ast::ast::TSType::TSTypeLiteral(lit) = arg else {
        return;
    };
    for member in &lit.members {
        let oxc_ast::ast::TSSignature::TSPropertySignature(prop) = member else {
            continue;
        };
        // Computed `[EVENT]` keys resolve ONLY against a top-level `const
        // EVENT = 'literal'`. Upstream's `getName`
        // (`ComponentEvents.ts:319`) accepts computed names exclusively
        // for the `ComputedPropertyName(Identifier)` case — computed
        // string-literal `['foo']: T` and any other computed form throw.
        // Native can't propagate user-script syntax errors, so the
        // divergence is to NOT count those keys (silent skip instead of
        // throw). Counting a computed string-literal as if it were `'foo':
        // T` would put a phantom name in the duplicate-collapse pass that
        // upstream doesn't see.
        let key_name = if prop.key.is_computed() {
            match &prop.key {
                oxc_ast::ast::PropertyKey::Identifier(id) => {
                    literal_vars.get(id.name.as_str()).cloned()
                }
                _ => None,
            }
        } else {
            match &prop.key {
                oxc_ast::ast::PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
                oxc_ast::ast::PropertyKey::StaticStringLiteral(s) => {
                    s.value.as_str().map(str::to_string)
                }
                _ => None,
            }
        };
        if let Some(name) = key_name {
            out.push(name);
        }
    }
}

/// Does any typed `createEventDispatcher<T>()`
/// in this program have an INLINE type literal (`{foo: …}`) with at
/// least one property signature?
///
/// Mirrors upstream's `events.size > 0` from typed-dispatcher
/// processing (`ComponentEvents.ts:231`), which only counts events
/// when the typed arg's `members` is enumerable — i.e. a
/// `ts.TypeLiteral` node, NOT a `ts.TypeReference` to an alias. The
/// fn-shape gate consults this so a runes component with
/// `createEventDispatcher<MyEventMap>()` (typed but ref-only)
/// stays on the fn-component path; only inline-literal type args
/// make events.hasEvents() upstream and disqualify fn-shape.
pub fn has_inline_typed_dispatcher_members(program: &oxc_ast::ast::Program<'_>) -> bool {
    let ctor_locals = collect_ctor_locals(program);
    let mut found = false;
    let check_var_decl = |decl: &oxc_ast::ast::VariableDeclaration<'_>| -> bool {
        decl.declarations.iter().any(|d| {
            if !matches!(&d.id, BindingPattern::BindingIdentifier(_)) {
                return false;
            }
            let Some(init) = &d.init else { return false };
            expression_has_inline_typed_dispatcher(init, &ctor_locals)
        })
    };
    for stmt in &program.body {
        crate::ast_walk::walk_statement_descend(stmt, &mut |node| {
            if found {
                return;
            }
            match node {
                crate::ast_walk::WalkNode::Statement(Statement::VariableDeclaration(decl)) => {
                    if check_var_decl(decl) {
                        found = true;
                    }
                }
                crate::ast_walk::WalkNode::Statement(Statement::ExportDeclaration(ed)) => {
                    if let oxc_ast::ast::Declaration::VariableDeclaration(decl) = &ed.declaration
                        && check_var_decl(decl)
                    {
                        found = true;
                    }
                }
                crate::ast_walk::WalkNode::ForInitVarDecl(decl) => {
                    if check_var_decl(decl) {
                        found = true;
                    }
                }
                _ => {}
            }
        });
        if found {
            return true;
        }
    }
    false
}

fn expression_has_inline_typed_dispatcher(
    expr: &Expression<'_>,
    ctor_locals: &std::collections::HashSet<String>,
) -> bool {
    let Expression::CallExpression(call) = expr else {
        return false;
    };
    let Expression::Identifier(id) = &call.callee else {
        return false;
    };
    if !ctor_locals.contains(id.name.as_str()) {
        return false;
    }
    let Some(tp) = call.type_arguments.as_ref() else {
        return false;
    };
    let Some(arg) = tp.params.first() else {
        return false;
    };
    matches!(arg, oxc_ast::ast::TSType::TSTypeLiteral(lit) if !lit.members.is_empty())
}

/// Event names the template dispatches through `dispatchers`.
///
/// Upstream's `EventHandler` records the callee of every call in a
/// template expression, and an untyped dispatcher's declaration picks
/// up each recorded call to its name whose first argument is a literal
/// (`on:click={() => dispatch('save')}` dispatches `save`). Names come
/// back in template order, without duplicates.
pub fn find_template_dispatched_event_names(
    fragment: &svn_parser::Fragment,
    source: &str,
    dispatchers: &[String],
) -> Vec<String> {
    if dispatchers.is_empty() {
        return Vec::new();
    }
    let mut collector = TemplateDispatchCollector {
        dispatchers,
        names: Vec::new(),
    };
    let alloc = oxc_allocator::Allocator::default();
    for expr in crate::template_expression_ranges(fragment) {
        let Some(text) = source.get(expr.range.start as usize..expr.range.end as usize) else {
            continue;
        };
        if !dispatchers.iter().any(|d| text.contains(d.as_str())) {
            continue;
        }
        let wrapped = if expr.is_declaration {
            format!("let {text}\n;")
        } else {
            format!("({text}\n);")
        };
        let parsed = svn_parser::parse_script_body(&alloc, &wrapped, svn_parser::ScriptLang::Ts);
        oxc_ast_visit::Visit::visit_program(&mut collector, &parsed.program);
    }
    collector.names
}

struct TemplateDispatchCollector<'d> {
    dispatchers: &'d [String],
    names: Vec<String>,
}

impl<'a> oxc_ast_visit::Visit<'a> for TemplateDispatchCollector<'_> {
    fn visit_call_expression(&mut self, it: &oxc_ast::ast::CallExpression<'a>) {
        if let Expression::Identifier(callee) = &it.callee
            && self.dispatchers.iter().any(|d| d == callee.name.as_str())
            && let Some(name) = it
                .arguments
                .first()
                .and_then(|a| a.as_expression())
                .and_then(literal_event_name)
            && !self.names.contains(&name)
        {
            self.names.push(name);
        }
        oxc_ast_visit::walk::walk_call_expression(self, it);
    }
}

/// The event name a literal first argument stands for, as its runtime
/// value would print (`'save'` → `save`, `1` → `1`, `null` → `null`).
fn literal_event_name(expr: &Expression<'_>) -> Option<String> {
    match expr {
        Expression::StringLiteral(s) => s.value.as_str().map(str::to_string),
        Expression::NumericLiteral(n) => Some(if n.value.fract() == 0.0 && n.value.abs() < 1e21 {
            format!("{}", n.value as i64)
        } else {
            n.value.to_string()
        }),
        Expression::BooleanLiteral(b) => Some(b.value.to_string()),
        Expression::NullLiteral(_) => Some("null".to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxc_allocator::Allocator;
    use svn_parser::{ScriptLang, parse_script_body};

    fn dispatched_names(src: &str) -> Vec<String> {
        let alloc = Allocator::default();
        let parsed = parse_script_body(&alloc, src, ScriptLang::Ts);
        find_dispatched_event_names(&parsed.program)
    }

    #[test]
    fn dispatch_found_in_operator_positions() {
        // `dispatch(…)` in a compound expression (not just a bare call or
        // inside a function body) must still register the event name —
        // upstream visits every CallExpression regardless of position.
        let setup = "import { createEventDispatcher } from 'svelte';\nconst dispatch = createEventDispatcher();\n";
        // top-level `cond && dispatch('e')` (LogicalExpression statement)
        assert_eq!(
            dispatched_names(&format!("{setup}ok && dispatch('submit');")),
            vec!["submit"]
        );
        // ternary
        assert_eq!(
            dispatched_names(&format!("{setup}ok ? dispatch('yes') : dispatch('no');")),
            vec!["yes", "no"]
        );
        // inside a function body, in an operator position
        assert_eq!(
            dispatched_names(&format!(
                "{setup}function h() {{ ok && dispatch('inner'); }}"
            )),
            vec!["inner"]
        );
    }

    /// A concise arrow body (`() => dispatch('x')`) holds an expression
    /// where a braced one holds statements. The walkers reach inside
    /// both, and the every-day way to write a handler is the concise
    /// form — so a descent that only understands blocks would go on
    /// compiling while silently finding no events here.
    #[test]
    fn dispatch_found_in_concise_arrow_bodies() {
        let setup = "import { createEventDispatcher } from 'svelte';\nconst dispatch = createEventDispatcher();\n";
        assert_eq!(
            dispatched_names(&format!("{setup}const go = () => dispatch('go');")),
            vec!["go"]
        );
        // Nested one level down, as a callback argument.
        assert_eq!(
            dispatched_names(&format!(
                "{setup}const all = items.map((i) => dispatch('each'));"
            )),
            vec!["each"]
        );
        // Concise body wrapping a braced one — the inner block still
        // has to be reached through the outer expression.
        assert_eq!(
            dispatched_names(&format!(
                "{setup}const go = () => run(() => {{ dispatch('deep'); }});"
            )),
            vec!["deep"]
        );
    }
}
