//! Rules that loop over the scope tree's bindings post-walk.
//!
//! Unlike per-node rules, these fire at declaration sites based on
//! aggregated reference/reassignment data collected during the
//! scope-tree build. Running after the script-AST walk means
//! `ctx.scope_tree` is fully populated with
//! `binding.references` / `.reassigned` / `.mutated` flags.

use crate::codes::Code;
use crate::context::LintContext;
use crate::messages;
use crate::scope::{
    BindingKind, InitialKind, RefParentKind, Reference, ScopeTree, WriteOrigin, WriteViolation,
    WriteViolationKind, is_rune_name,
};

/// Does `ref.ignored`'s snapshot include the rule's code? Port of
/// upstream's `ignore_map.get(node)?.some(codes => codes.has(code))`.
fn ref_ignores(r: &Reference, code: Code) -> bool {
    match &r.ignored {
        None => false,
        Some(list) => list.iter().any(|c| c == code.as_str()),
    }
}

/// Same check against the snapshot captured at the binding's
/// declaration site — for rules whose warning anchors on the
/// declaration rather than a reference.
fn binding_ignores(b: &crate::scope::Binding, code: Code) -> bool {
    match &b.ignored {
        None => false,
        Some(list) => list.iter().any(|c| c == code.as_str()),
    }
}

/// Pre-options pass: `store_rune_conflict` alone. Upstream fires it
/// from the store-sub synthesis loop, before even the
/// `<svelte:options>` attribute warnings.
pub fn visit_pre_options(ctx: &mut LintContext<'_>) {
    let tree = match ctx.scope_tree.take() {
        Some(t) => t,
        None => return,
    };
    global_reference_invalid(&tree, ctx);
    store_rune_conflict(&tree, ctx);
    ctx.scope_tree = Some(tree);
}

/// The compiler errors of the store-subscription loop (upstream
/// `2-analyze/index.js`), which visits each `$`-prefixed name
/// referenced in the component and not otherwise declared, in
/// first-reference order:
///
/// - `$` alone, or a `$$name` that is not one of the reserved
///   ambients, is `global_reference_invalid` outright;
/// - a name the compiler treats as a store subscription (anything but
///   a rune name, unless it is backed by a store or runes are off by
///   option) is `store_invalid_scoped_subscription` when a reference
///   sees its store declared below the top level (a function
///   parameter, an each-block item, …); `global_reference_invalid`
///   when no store of that lowercase name exists (unless runes are
///   off by option); and `store_invalid_subscription` when it is
///   referenced in `<script module>` other than as a rune call.
fn global_reference_invalid(tree: &ScopeTree, ctx: &mut LintContext<'_>) {
    const RESERVED: [&str; 3] = ["$$props", "$$restProps", "$$slots"];
    let runes_off = ctx.runes_option == Some(false);
    let mut firsts: Vec<(u32, &str, svn_core::Range)> = Vec::new();
    for (name, range) in tree
        .unresolved_refs
        .iter()
        .map(|r| (r.name.as_str(), r.range))
        .chain(tree.store_refs.iter().map(|r| (r.name.as_str(), r.range)))
    {
        if !name.starts_with('$') || RESERVED.contains(&name) {
            continue;
        }
        match firsts.iter_mut().find(|(_, n, _)| *n == name) {
            Some(entry) if range.start < entry.0 => *entry = (range.start, name, range),
            Some(_) => {}
            None => firsts.push((range.start, name, range)),
        }
    }
    firsts.sort_by_key(|(start, _, _)| *start);
    for (_, name, first) in firsts {
        if name.len() == 1 || name.as_bytes()[1] == b'$' {
            ctx.emit_error(
                Code::global_reference_invalid,
                messages::global_reference_invalid(name),
                first,
            );
            continue;
        }
        let store_name = &name[1..];
        let subscribed = tree
            .all_bindings()
            .any(|(_, b)| b.kind == BindingKind::StoreSub && b.name == name);
        if !(runes_off || !is_rune_name(name) || subscribed) {
            continue;
        }
        let refs = || tree.store_refs.iter().filter(move |r| r.name == name);
        if let Some(r) = refs()
            .filter(|r| r.nested_store)
            .min_by_key(|r| r.range.start)
        {
            ctx.emit_error(
                Code::store_invalid_scoped_subscription,
                messages::store_invalid_scoped_subscription(),
                r.range,
            );
        }
        if !runes_off
            && tree.resolve(tree.instance_root, store_name).is_none()
            && store_name.starts_with(|c: char| c.is_ascii_lowercase())
        {
            ctx.emit_error(
                Code::global_reference_invalid,
                messages::global_reference_invalid(name),
                first,
            );
        }
        if let Some(module) = tree.module_script_range
            && let Some(r) = refs()
                .filter(|r| {
                    r.range.start > module.start
                        && r.range.end < module.end
                        && !(r.parent_is_call && is_rune_name(name))
                })
                .min_by_key(|r| r.range.start)
        {
            ctx.emit_error(
                Code::store_invalid_subscription,
                messages::store_invalid_subscription(),
                r.range,
            );
        }
    }
}

/// Compiler errors from `validate_assignment` (upstream
/// `2-analyze/visitors/shared/utils.js`), raised where the compiler's
/// walk meets the write: script writes before the template walk,
/// template writes as the template walk reaches them. Emits and drops
/// every pending violation `take` selects.
fn flush_write_violations(ctx: &mut LintContext<'_>, take: impl Fn(&WriteViolation) -> bool) {
    let Some(tree) = ctx.scope_tree.as_mut() else {
        return;
    };
    let (due, kept): (Vec<WriteViolation>, Vec<WriteViolation>) =
        std::mem::take(&mut tree.write_violations)
            .into_iter()
            .partition(|v| take(v));
    tree.write_violations = kept;
    for v in due {
        let (code, message) = match v.kind {
            WriteViolationKind::Constant { import } => {
                let thing = if import { "import" } else { "constant" };
                if v.is_binding {
                    (Code::constant_binding, messages::constant_binding(thing))
                } else {
                    (
                        Code::constant_assignment,
                        messages::constant_assignment(thing),
                    )
                }
            }
            WriteViolationKind::EachItem if ctx.runes => (
                Code::each_item_invalid_assignment,
                messages::each_item_invalid_assignment(),
            ),
            WriteViolationKind::EachItem => continue,
            WriteViolationKind::SnippetParameter => (
                Code::snippet_parameter_assignment,
                messages::snippet_parameter_assignment(),
            ),
        };
        ctx.emit_error(code, message, v.range);
    }
}

/// Raise the template write errors that start before `offset` (or at
/// it, when `inclusive`) — everything the compiler's template walk has
/// passed by the time it reaches that position.
pub fn flush_template_write_violations(ctx: &mut LintContext<'_>, offset: u32, inclusive: bool) {
    flush_write_violations(ctx, |v| {
        v.origin == WriteOrigin::Template
            && (v.range.start < offset || (inclusive && v.range.start == offset))
    });
}

/// The writes the script walks reject (assignments to constants, …).
pub fn visit(ctx: &mut LintContext<'_>) {
    flush_write_violations(ctx, |v| v.origin != WriteOrigin::Template);
}

/// A warning the compiler raises as its script walk reaches a node:
/// its walk order (see `Reference::walk_order`), where, and what.
pub(crate) type WalkTimeWarning = (u32, svn_core::Range, Code, String);

/// The walk-time binding warnings: rules whose upstream counterparts
/// fire DURING the script walks. They come out in walk order — upstream
/// does not group `state_referenced_locally` per binding — to be
/// interleaved with the walks' other events.
pub(crate) fn walk_time_warnings(ctx: &LintContext<'_>) -> Vec<WalkTimeWarning> {
    let Some(tree) = ctx.scope_tree.as_ref() else {
        return Vec::new();
    };
    let mut pending: Vec<WalkTimeWarning> = Vec::new();
    // reactive_declaration_module_script_dependency fires in non-runes
    // mode too (legacy reactivity), so it runs regardless.
    reactive_declaration_module_script_dependency(tree, &mut pending);
    custom_element_props_identifier(tree, ctx, &mut pending);
    if ctx.runes {
        state_referenced_locally(tree, &mut pending);
    }
    pending.sort_by_key(|(order, range, _, _)| (*order, range.start));
    pending
}

/// Post-template pass: upstream runs these as loops over scope
/// declarations AFTER all three walks (module, instance, template),
/// so they emit after template warnings.
pub fn visit_post_template(ctx: &mut LintContext<'_>) {
    let tree = match ctx.scope_tree.take() {
        Some(t) => t,
        None => return,
    };
    if ctx.runes {
        non_reactive_update(&tree, ctx);
    } else {
        export_let_unused(&tree, ctx);
    }
    ctx.scope_tree = Some(tree);
}

/// Upstream: `visitors/Identifier.js:154-160`. For every module-scope
/// binding that's been reassigned (e.g. by an `update()` function),
/// fire at each reference inside an instance-script `$:` reactive
/// statement — the reactivity system doesn't observe module-level
/// writes.
fn reactive_declaration_module_script_dependency(
    tree: &ScopeTree,
    pending: &mut Vec<WalkTimeWarning>,
) {
    for (_, binding) in tree.all_bindings() {
        if binding.scope != tree.module_root || !binding.reassigned {
            continue;
        }
        for r in &binding.references {
            if r.in_reactive_statement
                && !ref_ignores(r, Code::reactive_declaration_module_script_dependency)
            {
                let msg = messages::reactive_declaration_module_script_dependency();
                pending.push((
                    r.walk_order,
                    r.range,
                    Code::reactive_declaration_module_script_dependency,
                    msg,
                ));
            }
        }
    }
}

/// Upstream: `2-analyze/index.js:400-407`. Fires when a `$NAME(...)`
/// call looks like a rune BUT there's a local `NAME` binding — the
/// $-prefix creates a store subscription instead, which shadows the
/// rune. Fires at each call-position reference of the synthesized
/// `$NAME` store-sub binding.
fn store_rune_conflict(tree: &ScopeTree, ctx: &mut LintContext<'_>) {
    for (_, binding) in tree.all_bindings() {
        if binding.kind != BindingKind::StoreSub {
            continue;
        }
        let name = binding.name.as_str();
        if !is_rune_name(name) {
            continue;
        }
        let store_name = &name[1..];
        // Only fire when the backing identifier actually exists — a
        // plain misspelled rune (no `state` declaration anywhere)
        // isn't a conflict, it's an unknown reference.
        let backing_exists = tree.resolve(tree.module_root, store_name).is_some()
            || tree.resolve(tree.instance_root, store_name).is_some();
        if !backing_exists {
            continue;
        }
        for r in &binding.references {
            if !r.parent_is_call {
                continue;
            }
            // Deliberately NOT consulting `r.ignored`: upstream fires
            // this warning from the store-sub synthesis loop, BEFORE
            // the analyze walk populates the ignore map — neither a
            // script `// svelte-ignore` nor a template comment can
            // suppress it (verified against the compiler).
            let msg = messages::store_rune_conflict(store_name);
            ctx.emit(Code::store_rune_conflict, msg, r.range);
        }
    }
}

/// Upstream: `visitors/Identifier.js`. Fires when a runes-mode
/// `$state` / `$state.raw` / `$derived` / `$props` rest-prop binding
/// is read at the same `function_depth` as its declaration — i.e.
/// outside a closure or `$derived(...)` arg. The `$state` subcase
/// only fires when the binding is also reassigned OR its initial
/// argument is a primitive (uses the conservative `should_proxy`
/// analog in `scope.rs::is_primitive_expr`).
///
/// A declaration tag (`{const x = …}`) runs once when its fragment is
/// created, so a read in its initializer, outside any function of its
/// own, of a binding from its own or an enclosing scope fires too, and
/// for more kinds: an `{#each}` item unless the block is keyed by the
/// item itself, a keyed block's index, and a snippet parameter. The
/// hint is `$derived(...)` for a read in a variable's initializer and
/// a closure otherwise.
fn state_referenced_locally(tree: &ScopeTree, pending: &mut Vec<WalkTimeWarning>) {
    for (_, binding) in tree.all_bindings() {
        // `binding.fires_state_referenced_locally` holds the gate for
        // the kinds that fire anywhere (pre-computed in
        // `scope::populate_compat_gated_fields`); these fire only in a
        // declaration tag.
        let fires_in_declaration_tag = match binding.kind {
            BindingKind::Each => !tree.identity_keyed_each_scopes.contains(&binding.scope),
            BindingKind::Template => matches!(binding.initial, InitialKind::EachBlock),
            BindingKind::Snippet => true,
            _ => false,
        };
        if !binding.fires_state_referenced_locally && !fires_in_declaration_tag {
            continue;
        }
        let binding_depth = tree.scope(binding.scope).function_depth;

        for r in &binding.references {
            // Skip writes.
            if matches!(
                r.parent_kind,
                RefParentKind::AssignmentLeft | RefParentKind::UpdateTarget
            ) {
                continue;
            }
            let within = |inits: &[svn_core::Range]| {
                inits
                    .iter()
                    .any(|init| init.start <= r.range.start && r.range.end <= init.end)
            };
            // The depth of the scope a declaration tag's initializer
            // stands in; a read there outside any function of its own
            // is at that depth.
            let declaration_tag_depth = (r.in_template && within(&tree.declaration_tag_inits))
                .then(|| {
                    tree.scope(tree.innermost_template_scope_at(r.range.start))
                        .function_depth
                });
            let is_declaration_tag_read = declaration_tag_depth
                .is_some_and(|depth| r.function_depth_at_use == depth && binding_depth <= depth);
            if !binding.fires_state_referenced_locally && !is_declaration_tag_read {
                continue;
            }
            // The compiler reads a `{@const}` initializer one function
            // deeper than the template around it, which is the depth of
            // the template's outermost scope. So a read there, outside
            // any function of its own, of state a declaration tag
            // declares in that outermost scope is a read in place,
            // however deep in blocks the `{@const}` stands.
            let in_const_tag = r.in_template && within(&tree.const_tag_inits) && {
                let around = tree.scope(tree.innermost_template_scope_at(r.range.start));
                let declared_in = tree.scope(binding.scope);
                // A template scope that no other template scope holds.
                let outermost = declared_in.range.is_some()
                    && declared_in
                        .parent
                        .is_none_or(|parent| tree.scope(parent).range.is_none());
                outermost && r.function_depth_at_use == around.function_depth
            };
            if !in_const_tag && !is_declaration_tag_read {
                if r.function_depth_at_use != binding_depth {
                    continue;
                }
                // State declared in the template (`{let a = $state(0)}`)
                // is read reactively everywhere in the template but in
                // a declaration tag's initializer.
                if r.in_template {
                    continue;
                }
            }
            if ref_ignores(r, Code::state_referenced_locally) {
                continue;
            }
            let type_var = if r.in_declarator_init {
                "`$derived(...)`"
            } else {
                "closure"
            };
            let msg = messages::state_referenced_locally(binding.name.as_str(), type_var);
            pending.push((r.walk_order, r.range, Code::state_referenced_locally, msg));
        }
    }
}

/// Upstream: `2-analyze/index.js:744-778`. For every normal-kind
/// binding that's been reassigned, fire once if at least one of its
/// references lives in the template and is NOT captured by a
/// function closure. The `bind:this={…}` subcase fires only when the
/// bind:this site is nested inside a control-flow block
/// (`{#if}`/`{#each}`/`{#await}`/`{#key}`) — otherwise a ref-capture
/// pattern doesn't need reactivity.
fn non_reactive_update(tree: &ScopeTree, ctx: &mut LintContext<'_>) {
    for (_, binding) in tree.all_bindings() {
        // Only module- and instance-level declarations are checked.
        if binding.scope != tree.module_root && binding.scope != tree.instance_root {
            continue;
        }
        if binding.kind != BindingKind::Normal || !binding.reassigned {
            continue;
        }
        for r in &binding.references {
            if !r.in_template {
                continue;
            }
            if r.in_function_closure {
                continue;
            }
            if r.is_bind_this && !r.in_control_flow {
                continue;
            }
            // Honour `// svelte-ignore non_reactive_update` leading
            // the declaration — the snapshot captured when the
            // binding was declared (upstream: `ignore_map` at the
            // declaration node).
            if binding_ignores(binding, Code::non_reactive_update) {
                break;
            }
            let msg = messages::non_reactive_update(binding.name.as_str());
            ctx.emit(Code::non_reactive_update, msg, binding.range);
            break;
        }
    }
}

/// Upstream: `2-analyze/index.js:800-814`. Non-runes-mode loop —
/// for each prop-style binding in the instance scope, fire if it
/// has no references outside its own declaration (and no store-sub
/// counterpart named `$NAME`). References inside `ExportSpecifier`
/// (the local side of `export { x as y }`) don't count as "usage"
/// since they're just re-exports.
fn export_let_unused(tree: &ScopeTree, ctx: &mut LintContext<'_>) {
    for (_, binding) in tree.all_bindings() {
        if binding.scope != tree.instance_root {
            continue;
        }
        if !matches!(binding.kind, BindingKind::Prop | BindingKind::BindableProp) {
            continue;
        }
        if binding.name.as_str().starts_with("$$") {
            continue;
        }
        // A synthetic store-sub named `$NAME` counts as usage.
        let dollar = format!("${}", binding.name);
        if tree.resolve(tree.instance_root, &dollar).is_some() {
            continue;
        }
        if binding.references.is_empty() {
            if binding_ignores(binding, Code::export_let_unused) {
                continue;
            }
            let msg = messages::export_let_unused(binding.name.as_str());
            ctx.emit(Code::export_let_unused, msg, binding.range);
        }
    }
}

/// Upstream: `VariableDeclarator.js:72-83`. When the file declares
/// `<svelte:options customElement={…}>` AND the option expression
/// doesn't include a `props` key, every `$props()` declaration that
/// uses the Identifier (`let props = $props()`) or rest-element
/// (`let { ...props } = $props()`) form emits a warning. The
/// candidates are collected by the scope walker so this step just
/// filters by the options gate. Scope-walker snapshot of the ignore
/// stack is honoured per-candidate.
fn custom_element_props_identifier(
    tree: &ScopeTree,
    ctx: &LintContext<'_>,
    pending: &mut Vec<WalkTimeWarning>,
) {
    let Some(info) = ctx.custom_element_info.clone() else {
        return;
    };
    if info.has_props_option {
        return;
    }
    for (i, (range, order)) in tree.custom_element_props_candidates.iter().enumerate() {
        if let Some(Some(codes)) = tree.custom_element_props_ignored.get(i)
            && codes
                .iter()
                .any(|c| c == Code::custom_element_props_identifier.as_str())
        {
            continue;
        }
        let msg = messages::custom_element_props_identifier();
        pending.push((*order, *range, Code::custom_element_props_identifier, msg));
    }
}
