//! Component-call emission and the prop-writer / snippet-arrow helpers
//! it shares with adjacent emitters (e.g. `nodes::blocks`).
//!
//! Each `<Comp …>` becomes a scoped `{ const $$_C = …; new $$_C({…}); }`
//! block. The wrapper + local + `new` form lets generic components'
//! `<T>` resolve at the `new` site against concrete prop values; the
//! intermediate local is load-bearing (see CLAUDE.md and design/phase_a/).

use std::collections::HashMap;
use std::fmt::Write;

use svn_parser::{Node, SnippetBlock};

use crate::TokenMapEntry;
use crate::emit_buffer::EmitBuffer;
use crate::emit_template_body;
use crate::nodes::let_directive::{
    collect_let_destructures, emit_let_slot_destructure, fragment_has_slot_let_consumer,
    walk_child_with_slot_let,
};
use crate::util::{is_css_custom_prop_name, is_simple_js_identifier};

/// Emit a `<Component ...>` node as a call to the component's typed
/// default export:
///
/// ```ts
///     ComponentRoot(__svn_any(), {
///         prop1: "lit",
///         prop2: (expr),
///         prop3,
///         prop4: true,
///         snippetName: (params) => {
///             <snippet body>
///             return __svn_snippet_return();
///         },
///     });
/// ```
///
/// The callable shape is what makes TypeScript's contextual typing
/// work here. The component's `.svelte.ts` overlay exports a
/// `declare function __svn_component_default(anchor, props: Props)`;
/// each prop slot's declared type flows into the consumer's expression
/// at this call site.
///
/// Directive-attached props (`bind:value`, `on:click`, `use:action`,
/// `class:active`, etc.) and spreads are skipped at analyze time.
/// `__svn_any()` returns a fresh `any`; the first argument slot
/// simulates Svelte's mount-anchor parameter without constraining
/// inference.
///
/// Non-snippet children (text, elements, nested components, blocks) are
/// walked AFTER the call-site scaffolding in the component's own scope.
/// Direct-child `{#snippet name(params)}` blocks ARE consumed as props
/// on the object literal — not walked a second time — so their param
/// destructures pick up contextual types from the parent's Snippet prop
/// shape instead of reading as implicit-any.
pub(crate) fn emit_component_node(
    buf: &mut EmitBuffer,
    source: &str,
    c: &svn_parser::Component,
    depth: usize,
    insts: &HashMap<u32, &svn_analyze::ComponentInstantiation>,
    action_counter: &mut usize,
) {
    let snippet_children: Vec<&SnippetBlock> = c
        .children
        .nodes
        .iter()
        .filter_map(|n| match n {
            Node::SnippetBlock(b) => Some(b.as_ref()),
            _ => None,
        })
        .collect();

    let inst = insts.get(&c.range.start);
    // SVELTE-4-COMPAT: `<Comp let:foo>` consumer-side bindings.
    //
    // `let:` directives on a component WITHOUT `slot="X"` consume the
    // component's own default slot — destructured against
    // `inst.$$slot_def.default` inside its inner block. Mirrors
    // upstream svelte2tsx's InlineComponent.ts:184-207 destructure shape.
    //
    // `let:` directives on a component WITH `slot="X"` are slot-CONSUMER
    // bindings: they pull from the PARENT component's `$$slot_def["X"]`
    // and the destructure must wrap this child at the parent's child-
    // walk depth (handled in the parent's loop via
    // `try_emit_slot_let_consumer_open`). Skipping here prevents a
    // double destructure / wrong access path.
    //
    // Only a component that fills a slot of its parent component reads
    // its `slot=` that way; anywhere else `slot` is a prop and `let:`
    // reads the component's own default slot, as in svelte2tsx.
    let has_slot_attr = inst.is_some_and(|i| i.fills_parent_slot)
        && svn_analyze::literal_attr_value(&c.attributes, "slot", source).is_some();
    let let_destructures = if has_slot_attr {
        Vec::new()
    } else {
        collect_let_destructures(source, &c.attributes)
    };
    let has_let_bindings = !let_destructures.is_empty();
    // Pre-scan children for the `<Inner slot="X" let:foo>` shape — when
    // present, the parent (this component) needs its instance hoisted
    // to a local so the consumer wrapper can reference
    // `parent.$$slot_def["X"]`.
    let any_child_consumes_slot_let = fragment_has_slot_let_consumer(source, &c.children);

    // Only emit the call when analyze collected an instantiation for
    // this node. Components disqualified at analyze time fall back to
    // a plain template-body walk so snippet hoists still emit there.
    //
    // The call leaves its `{ … }` block OPEN. Children walk INSIDE the
    // block — `{@const X = …}` declarations therefore live in the
    // component's block scope, so sibling components each have their
    // own X without colliding (TS2451 redeclare). Caller closes via
    // `emit_component_call_close` after the walk.
    let opened_call_block = inst.is_some();
    let child_depth = if opened_call_block { depth + 1 } else { depth };
    if let Some(inst) = inst {
        emit_component_call(
            buf,
            source,
            inst,
            depth,
            &snippet_children,
            insts,
            action_counter,
            has_let_bindings || any_child_consumes_slot_let,
        );
    }

    // Slot-let destructure goes in an INNER block so the user-source
    // names declared via `let:foo` shadow only inside the children
    // walk. The component-call's `new __svn_C({props: {foo: foo}})`
    // references at the OUTER block resolve to module-scope `foo`
    // (avoids TDZ on consumers like layerchart Chart.svelte's
    // `<LayerCake yScale={yScale} let:yScale>` where the let-name
    // shadows a module-scope export of the same name).
    let inner_block_for_let = has_let_bindings;
    let final_child_depth = if inner_block_for_let {
        let inner_open_indent = "    ".repeat(child_depth);
        let _ = writeln!(buf, "{inner_open_indent}{{");
        let dest_depth = child_depth + 1;
        if let Some(inst) = inst {
            emit_let_slot_destructure(
                buf,
                source,
                inst,
                &let_destructures,
                "default",
                None,
                dest_depth,
            );
        }
        dest_depth
    } else {
        child_depth
    };

    if inst.is_none() || snippet_children.is_empty() {
        for node in &c.children.nodes {
            walk_child_with_slot_let(
                buf,
                source,
                node,
                final_child_depth,
                insts,
                action_counter,
                inst.copied(),
            );
        }
        if inner_block_for_let {
            let inner_close_indent = "    ".repeat(child_depth);
            let _ = writeln!(buf, "{inner_close_indent}}}");
        }
        if let Some(inst) = inst {
            emit_closing_tag_name(buf, source, c, inst, depth);
            emit_component_call_close(buf, depth);
        }
        return;
    }
    // Snippet children consumed as props above — walk the rest.
    for node in &c.children.nodes {
        if matches!(node, Node::SnippetBlock(_)) {
            continue;
        }
        walk_child_with_slot_let(
            buf,
            source,
            node,
            final_child_depth,
            insts,
            action_counter,
            inst.copied(),
        );
    }
    if inner_block_for_let {
        let inner_close_indent = "    ".repeat(child_depth);
        let _ = writeln!(buf, "{inner_close_indent}}}");
    }
    if let Some(inst) = inst {
        emit_closing_tag_name(buf, source, c, inst, depth);
        emit_component_call_close(buf, depth);
    }
}

/// Write the component's name once more, as a statement mapped to the
/// name in its closing tag. svelte2tsx does (`</Component>` becomes
/// `Component}`), so a name that does not resolve is reported at the
/// closing tag as well as at the opening one.
///
/// As there: nothing for a self-closed tag (a `/` before the final `>`),
/// and the closing tag is the last `</Name` inside the component, which
/// a component left unclosed does not have.
fn emit_closing_tag_name(
    buf: &mut EmitBuffer,
    source: &str,
    c: &svn_parser::Component,
    inst: &svn_analyze::ComponentInstantiation,
    depth: usize,
) {
    let svn_analyze::ComponentCtor::Ensured { root, .. } = &inst.ctor else {
        return;
    };
    let (start, end) = (c.range.start as usize, c.range.end as usize);
    let Some(text) = source.get(start..end) else {
        return;
    };
    if text.as_bytes().get(text.len().wrapping_sub(2)) == Some(&b'/') {
        return;
    }
    let Some(at) = text.rfind(&format!("</{}", c.name)) else {
        return;
    };
    let name_start = (start + at + 2) as u32;
    let name = svn_core::Range::new(name_start, name_start + c.name.len() as u32);
    let inner = "    ".repeat(depth + 1);
    buf.push_str(&inner);
    buf.append_with_source(root.as_str(), name);
    buf.push_str(";\n");
}

/// Emit the call-site scaffolding for one component instantiation as
///
/// ```text
/// { const $$_CN = __svn_ensure_component(Comp);
///   new $$_CN({ target: __svn_any(), props: { ... } }); }
/// ```
///
/// — the wrapper + local + `new` form chosen so a single emission
/// handles both our overlay-declared class defaults and third-party
/// `extends SvelteComponent` classes (and bare `Component<Props>`
/// values from user-typed contexts). The intermediate local is what
/// makes generic components' `<T>` resolve at the `new` site — TS
/// binds the construct signature's generics against the concrete prop
/// values there, not at the `__svn_ensure_component` site.
///
/// Each instantiation gets its own block scope `{ ... }` so the
/// synthesized `$$_CN` local is siloed from sibling instantiations —
/// avoids shadowing / redeclaration when the same parent fragment
/// contains multiple components.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_component_call(
    buf: &mut EmitBuffer,
    source: &str,
    inst: &svn_analyze::ComponentInstantiation,
    depth: usize,
    snippet_children: &[&SnippetBlock],
    insts: &HashMap<u32, &svn_analyze::ComponentInstantiation>,
    action_counter: &mut usize,
    needs_inst_for_let: bool,
) {
    let indent = "    ".repeat(depth);
    let inner = "    ".repeat(depth + 1);
    // Per-call-site synthesized locals. Hoisted into a named local
    // when a post-construction emit needs it (`$inst.$on(...)`,
    // `bind:this`, slot-let consumer destructure).
    let (local, inst_local) = instance_names(inst);
    // Hoist when ANY post-construction emit needs the instance:
    // `$inst.$on(...)`, `bind:this`, slot-let consumer destructure,
    // OR snippet props, which drive a `const { NAME } =
    // __svn_inst.$$prop_def;` destructure so `{@render NAME(...)}`
    // inside the component resolves to the component's own prop
    // (upstream's `snippetPropVariables`, InlineComponent.ts).
    let hoist_instance = !inst.on_events.is_empty()
        || inst.bind_this_target.is_some()
        || inst.bind_this_setter.is_some()
        || needs_inst_for_let
        || !snippet_children.is_empty()
        || !inst.bind_directives.is_empty();
    let ctor_lhs = if hoist_instance {
        format!("const {inst_local} = ")
    } else {
        String::new()
    };

    // svelte2tsx writes everything up to the first snippet's body over
    // the start tag as one line, so a `@ts-ignore` or
    // `@ts-expect-error` comment on the line above the tag covers the
    // component's name and all of its props.
    let block_start = buf.len();
    let _ = writeln!(buf, "{indent}{{");
    // The component value goes in with its source range, so TS2304
    // ("Cannot find name 'Component'") maps back to the user's
    // `<Component>` tag (or `this={…}` expression) instead of being
    // dropped as synthesised code.
    //
    // Dotted names (`<Foo.Bar>`) also need source mapping. Without
    // it, tsgo's TS2304 ("Cannot find name 'Foo'") fires at the `Foo`
    // byte inside the synthesized `__svn_ensure_component(Foo.Bar)`
    // call, but with no TokenMapEntry the diagnostic mapper returns
    // None and drops the diagnostic — so an unimported `<Foo.Bar>`
    // silently passes with zero errors and crashes at runtime.
    // Mapping the whole `Foo.Bar` span back to source is coarser than
    // ideal (a diagnostic on `.Bar` lands on the whole span) but
    // matches the simple-identifier path's behavior and is enough to
    // surface TS2304 on the root identifier.
    // `<svelte:self>` has no component value to ensure: svelte2tsx
    // constructs it untyped (`createComponentAny`), see `write_props_open`.
    if let svn_analyze::ComponentCtor::Ensured { root, range } = &inst.ctor {
        let _ = write!(buf, "{inner}const {local} = __svn_ensure_component(");
        buf.append_with_source(root.as_str(), *range);
        buf.push_str(");\n");
    }

    // Implicit-children synthesis: when the user has non-snippet body
    // content, the props literal starts with `children: () =>
    // __svn_snippet_return()`, so components declaring a required
    // `children: Snippet` accept `<Comp>body</Comp>`. Upstream adds
    // this prop when it enters the component, before any attribute or
    // snippet prop, and adds it even when the user also passes
    // `children` — an explicit `children` attribute or `{#snippet
    // children}` is then a duplicate key (TS1117) at the user's name.
    // Only a Svelte 5 install gets it (`handleImplicitChildren` runs
    // under `svelte5Plus`): Svelte 4 components have no `children` prop.
    let emit_implicit_children = inst.has_implicit_children && crate::util::svelte5_plus();

    if snippet_children.is_empty() && inst.props.is_empty() && !emit_implicit_children {
        let _ = write!(buf, "{inner}{ctor_lhs}");
        let call_start = buf.len() as u32;
        write_props_open(buf, inst, &local);
        write_props_close(buf, inst);
        push_component_call_token_map(buf, call_start, inst.node_start);
        buf.push_str(";\n");
        buf.join_lines_from(block_start, false);
        emit_component_bind_widen_trailers(buf, inst, &inner);
        emit_bind_this_assignment(buf, source, inst, &inst_local, &inner);
        emit_component_element_directives(buf, source, inst, &inner);
        emit_on_event_calls(buf, source, inst, &inst_local, &inner);
        emit_component_bindings_post_check(buf, inst, &inst_local, &inner);
        return;
    }

    if snippet_children.is_empty() {
        let _ = write!(buf, "{inner}{ctor_lhs}");
        let call_start = buf.len() as u32;
        write_props_open(buf, inst, &local);
        // A property that wrote its own separator is followed directly
        // by the next one, as svelte2tsx writes them: the end of an
        // error on that separator maps to where the next one starts.
        let mut separated = true;
        if emit_implicit_children {
            write_implicit_children_key(buf, inst);
            buf.push_str(" () => __svn_snippet_return()");
            separated = false;
        }
        for p in &inst.props {
            if !separated {
                let _ = write!(buf, ", ");
            }
            separated = write_prop_shape(buf, source, inst, p);
        }
        write_props_close(buf, inst);
        push_component_call_token_map(buf, call_start, inst.node_start);
        buf.push_str(";\n");
        buf.join_lines_from(block_start, false);
        emit_component_bind_widen_trailers(buf, inst, &inner);
        emit_bind_this_assignment(buf, source, inst, &inst_local, &inner);
        emit_component_element_directives(buf, source, inst, &inner);
        emit_on_event_calls(buf, source, inst, &inst_local, &inner);
        emit_component_bindings_post_check(buf, inst, &inst_local, &inner);
        return;
    }

    // Multi-line form with snippets-as-arrow-props.
    let _ = write!(buf, "{inner}{ctor_lhs}");
    let call_start = buf.len() as u32;
    let self_any = matches!(inst.ctor, svn_analyze::ComponentCtor::SelfAny);
    let opts_inner = "    ".repeat(depth + 2);
    let props_inner = if self_any {
        opts_inner.clone()
    } else {
        "    ".repeat(depth + 3)
    };
    if self_any {
        write_create_component_any(buf, inst);
        buf.push_str("({\n");
    } else {
        write_new_ctor(buf, inst, &local);
        let _ = writeln!(buf, "({{");
        let _ = writeln!(buf, "{opts_inner}target: __svn_any(),");
        buf.push_str(&opts_inner);
        write_props_key(buf, inst);
        buf.push_str(" {\n");
    }
    if emit_implicit_children {
        buf.push_str(&props_inner);
        write_implicit_children_key(buf, inst);
        let _ = writeln!(buf, " () => __svn_snippet_return(),");
    }
    // As in the one-line form, a property that wrote its own separator
    // is followed directly by the next one, on the same line.
    let mut separated = false;
    for p in &inst.props {
        if !separated {
            buf.push_str(&props_inner);
        }
        separated = write_prop_shape(buf, source, inst, p);
        if !separated {
            let _ = writeln!(buf, ",");
        }
    }
    buf.join_lines_from(block_start, true);
    for s in snippet_children {
        if !separated {
            buf.push_str(&props_inner);
        }
        separated = false;
        write_snippet_arrow_prop(buf, source, s, depth + 3, insts, action_counter);
        let _ = writeln!(buf, ",");
    }
    if separated {
        buf.push('\n');
    }
    if !self_any {
        let _ = writeln!(buf, "{opts_inner}}},");
    }
    let _ = write!(buf, "{inner}}})");
    push_component_call_token_map(buf, call_start, inst.node_start);
    buf.push_str(";\n");
    emit_component_bind_widen_trailers(buf, inst, &inner);
    emit_bind_this_assignment(buf, source, inst, &inst_local, &inner);
    emit_component_element_directives(buf, source, inst, &inner);
    emit_on_event_calls(buf, source, inst, &inst_local, &inner);
    emit_component_bindings_post_check(buf, inst, &inst_local, &inner);
    emit_snippet_prop_destructure(buf, snippet_children, &inst_local, &inner);
}

/// Write the implicit `children` key, mapped to the source character
/// upstream's rewrite leaves in front of it (an excess-`children`
/// diagnostic lands there).
fn write_implicit_children_key(buf: &mut EmitBuffer, inst: &svn_analyze::ComponentInstantiation) {
    match inst.implicit_children_anchor {
        // The `:` shares the anchor, so a range ending right after the
        // key collapses onto it, as upstream's does.
        Some(anchor) => buf.append_with_source("children:", anchor),
        None => buf.push_str("children:"),
    }
}

/// Emit `const { name1, name2 } = __svn_inst_NN.$$prop_def;` after the
/// `new __svn_C_NN({...})` line so subsequent `{@render NAME(...)}`
/// calls in the same block resolve `NAME` to the typed prop. Without
/// this, the snippet declaration lives only as a value INSIDE the props
/// literal and isn't a local — `{@render foo()}` outside would fire
/// TS2304 "Cannot find name 'foo'".
///
/// Mirrors upstream svelte2tsx's
/// `snippetPropVariablesDeclaration` at
/// `htmlxtojsx_v2/nodes/InlineComponent.ts:209-214`.
fn emit_snippet_prop_destructure(
    buf: &mut EmitBuffer,
    snippet_children: &[&SnippetBlock],
    inst_local: &str,
    inner: &str,
) {
    if snippet_children.is_empty() {
        return;
    }
    // Every snippet prop, `children` included: the destructure sits in
    // the component's own block, so it shadows (not redeclares) an
    // outer `children` from `$props()`, and a `{@render children()}`
    // inside the component reads the component's declared prop type.
    let names: Vec<&str> = snippet_children.iter().map(|s| s.name.as_str()).collect();
    let _ = write!(buf, "{inner}/*svn:ignore_start*/const {{ ");
    for (i, n) in names.iter().enumerate() {
        if i > 0 {
            buf.push_str(", ");
        }
        buf.push_str(n);
    }
    let _ = writeln!(buf, " }} = {inst_local}.$$prop_def;/*svn:ignore_end*/");
    // Belt-and-suspenders against TS6133 ("declared but never used"):
    // the ignore-region filter drops most false positives but tsgo
    // sometimes reverse-maps the unused-decl diagnostic to a source
    // position outside the synth scaffolding. Emitting `void NAME;`
    // marks each destructured name as used, so 6133 never fires
    // regardless of where the diagnostic anchor lands.
    for n in &names {
        let _ = writeln!(
            buf,
            "{inner}/*svn:ignore_start*/void {n};/*svn:ignore_end*/"
        );
    }
}

/// Emit the trailing `}` that closes a component-call block opened by
/// `emit_component_call`. Called by the template walker AFTER walking
/// the component's children, so user-side `{@const}` / `let:`-bound
/// names live inside the component-call's block scope — sibling
/// components each get a fresh scope.
pub(crate) fn emit_component_call_close(buf: &mut EmitBuffer, depth: usize) {
    let indent = "    ".repeat(depth);
    let _ = writeln!(buf, "{indent}}}");
}

/// Emit `void (() => { TARGET = __svn_any(null); });` after the
/// component's `new` expression for each simple-identifier
/// `bind:NAME={TARGET}` on this instantiation. TS flow analysis sees
/// the assignment inside the uncalled arrow and widens TARGET's
/// inferred type to `any` — models the Svelte runtime's async prop
/// writeback that TS can't see statically.
fn emit_component_bind_widen_trailers(
    buf: &mut EmitBuffer,
    inst: &svn_analyze::ComponentInstantiation,
    inner: &str,
) {
    for target in &inst.component_bind_widen_targets {
        // Wrap in ignore-region markers so any diagnostic firing
        // inside this purely-synthetic trailer is filtered out at
        // mapping time. Mirrors upstream svelte2tsx's
        // `/*Ωignore_startΩ*/ () => target = __sveltets_2_any(null);
        // /*Ωignore_endΩ*/` shape.
        let _ = writeln!(
            buf,
            "{inner}/*svn:ignore_start*/void (() => {{ {target} = __svn_any(null); }});/*svn:ignore_end*/"
        );
    }
}

/// Emit the D-ii post-instance bindings check: one
/// `__svn_inst_N.$$bindings = 'NAME';` per `bind:NAME` directive on
/// the component. The instance's `$$bindings?: B` field carries the
/// literal-string union `B` of `$bindable()` props (runes mode) or
/// `string` (Svelte-4 mode), so assigning a non-bindable NAME fires
/// TS2322 — upstream LS's `moveBindingErrorMessage` post-filter then
/// rewrites the message into the user-visible "Cannot use 'bind:'
/// with this property" form. Mirrors upstream svelte2tsx
/// `htmlxtojsx_v2/nodes/Binding.ts:192-195`'s
/// `appendToStartEnd([\`${element.name}.$$bindings = '${attr.name}';\`])`.
///
/// Each emitted `'NAME'` literal carries a TokenMapEntry covering
/// the source `bind:NAME` directive span — when TS2322 fires on the
/// literal in the overlay, the diagnostic reverse-maps to the
/// directive's source position (matching upstream LS's diagnostic
/// range for the bindings fixture's expected entries at lines
/// 26:7, 27:7, 30:14, 31:14).
fn emit_component_bindings_post_check(
    buf: &mut EmitBuffer,
    inst: &svn_analyze::ComponentInstantiation,
    inst_local: &str,
    inner: &str,
) {
    for d in &inst.bind_directives {
        buf.push_str(inner);
        // tsgo anchors TS2322 at the LHS reference (`inst.$$bindings`),
        // not the RHS literal. Map the entire `inst_local.$$bindings`
        // span to the `bind:NAME` source range so the reverse-map
        // surfaces the diagnostic at the directive's source position.
        let lhs = format!("{inst_local}.$$bindings");
        buf.append_with_source(&lhs, d.range);
        // Upstream reports this error over the whole directive; the
        // text right after the reference resolves to its end.
        buf.append_with_source(" = ", svn_core::Range::new(d.range.end, d.range.end + 1));
        let literal = format!("'{}'", d.name.as_str());
        buf.append_with_source(&literal, d.range);
        buf.push_str(";\n");
    }
}

/// Push a TokenMapEntry for a `new __svn_C_<hex>(...)` component call.
/// Source range is the 1-byte span at `node_start+1` — the first char
/// of the component name after `<`.
/// Map the whole `new C({ … })` call onto the first byte of the
/// component's tag name, where upstream anchors a diagnostic on the
/// call's props object (a missing required prop, an excess one).
/// Write `new $$_CN`, mapping the constructor reference to the
/// instantiation's constructor anchor. A component value that is not
/// constructible (TS2351) is reported there, as upstream reports it.
fn write_new_ctor(buf: &mut EmitBuffer, inst: &svn_analyze::ComponentInstantiation, local: &str) {
    buf.push_str("new ");
    buf.append_with_source(local, inst.ctor_anchor);
}

/// svelte2tsx's `<svelte:self>` constructor, mapped where the `new`
/// reference of a regular component maps.
fn write_create_component_any(buf: &mut EmitBuffer, inst: &svn_analyze::ComponentInstantiation) {
    buf.append_with_source("__svn_create_component_any", inst.ctor_anchor);
}

/// Open the construction up to the props object's `{`:
/// `new $$_C({ target: __svn_any(), props: {` for a component value,
/// `__svn_create_component_any({` for `<svelte:self>` (svelte2tsx's
/// `__sveltets_2_createComponentAny({…})` takes the props directly).
fn write_props_open(buf: &mut EmitBuffer, inst: &svn_analyze::ComponentInstantiation, local: &str) {
    match inst.ctor {
        svn_analyze::ComponentCtor::Ensured { .. } => {
            write_new_ctor(buf, inst, local);
            buf.push_str("({ target: __svn_any(), ");
            write_props_key(buf, inst);
            buf.push_str(" {");
        }
        svn_analyze::ComponentCtor::SelfAny => {
            write_create_component_any(buf, inst);
            buf.push_str("({");
        }
    }
}

/// Close what [`write_props_open`] opened.
fn write_props_close(buf: &mut EmitBuffer, inst: &svn_analyze::ComponentInstantiation) {
    match inst.ctor {
        svn_analyze::ComponentCtor::Ensured { .. } => buf.push_str("} })"),
        svn_analyze::ComponentCtor::SelfAny => buf.push_str("})"),
    }
}

fn push_component_call_token_map(buf: &mut EmitBuffer, call_start: u32, node_start: u32) {
    let call_end = buf.len() as u32;
    let source_start = node_start.saturating_add(1);
    let source_end = source_start.saturating_add(1);
    buf.push_token_map(TokenMapEntry {
        overlay_byte_start: call_start,
        overlay_byte_end: call_end,
        source_byte_start: source_start,
        source_byte_end: source_end,
        sourcemap_only: false,
    });
}

/// Emit one `$inst.$on("event", (handler))` line per `on:event`
/// directive on this component. Mirrors upstream svelte2tsx's shape.
/// Handler expression type-checks against the component's declared
/// `Events` record via `SvelteComponent<Props, Events, Slots>.$on`'s
/// signature.
fn emit_on_event_calls(
    buf: &mut EmitBuffer,
    source: &str,
    inst: &svn_analyze::ComponentInstantiation,
    inst_local: &str,
    inner: &str,
) {
    for ev in &inst.on_events {
        let name = &ev.event_name;
        // Push a TokenMapEntry on the synthesised `"NAME"` string
        // literal so a TS2345 firing on the name (e.g. when a bubbled
        // event name isn't declared in the child's Events surface)
        // maps back to the source `on:NAME` position. Without this
        // the diagnostic falls inside the `(async () => {…})` synth
        // scaffolding and gets filtered by `map_diagnostic`.
        buf.push_str(inner);
        crate::nodes::comment::write_leading_comments(buf, source, &ev.comments);
        let _ = write!(buf, "{inst_local}.$on(");
        // svelte2tsx inserts the opening quote, copies the name, and
        // writes the closing quote over the character after it, so a
        // diagnostic on the literal runs from the name's start to that
        // character.
        buf.append_with_source(
            "\"",
            svn_core::Range::new(ev.name_range.start, ev.name_range.start + 1),
        );
        buf.append_with_source(
            &format!("{name}\""),
            svn_core::Range::new(ev.name_range.start, ev.name_range.end + 1),
        );
        // Bare `<Child on:event>` (no value)
        // is event-bubble shorthand. Walker stores those with an
        // empty handler_range; emit them as
        // `$inst.$on("event", () => {})` so the event NAME is still
        // type-checked against the child's declared Events surface.
        // Mirrors upstream `EventHandler.ts:147`.
        if ev.handler_range.start >= ev.handler_range.end {
            buf.push_str(", () => {});");
            crate::nodes::comment::write_trailing_comments(buf, source, &ev.comments);
            buf.push('\n');
            continue;
        }
        // `handler_range` is a parser-produced span over `source`, so
        // direct slicing is in-bounds. There's no sensible partial
        // fallback here — a missing range would emit `$on("event", ())`
        // and break the overlay syntax.
        let expr = &source[ev.handler_range.start as usize..ev.handler_range.end as usize];
        buf.push_str(", (");
        buf.append_with_source(expr, ev.handler_range);
        buf.push_str("));");
        crate::nodes::comment::write_trailing_comments(buf, source, &ev.comments);
        buf.push('\n');
    }
}

/// Write the `class:` / `style:` / transition / `animate:` directives on
/// a component after its constructor call. svelte2tsx handles them as
/// it does on an element, but a component has no element tag or typings
/// namespace, so a transition or animation receives
/// `undefined.mapElementTag('undefined')` (TS18050). That text follows
/// the directive name, and resolves to the character after it (or the
/// name's last character when the name ends the start tag).
fn emit_component_element_directives(
    buf: &mut EmitBuffer,
    source: &str,
    inst: &svn_analyze::ComponentInstantiation,
    inner: &str,
) {
    use svn_parser::DirectiveKind;
    for d in &inst.element_directives {
        let name_start = d.range.start + d.kind.prefix_len_with_colon();
        let name_end = name_start + d.name.len() as u32;
        let name_range = svn_core::Range::new(name_start, name_end);
        let expression = match &d.value {
            Some(svn_parser::DirectiveValue::Expression {
                expression_range, ..
            }) => source
                .get(expression_range.start as usize..expression_range.end as usize)
                .filter(|t| !t.trim().is_empty())
                .map(|t| (t, *expression_range)),
            _ => None,
        };
        match d.kind {
            DirectiveKind::Class => {
                buf.push_str(inner);
                match expression {
                    Some((text, range)) => buf.append_with_source(text, range),
                    None => buf.append_with_source(d.name.as_str(), name_range),
                }
                buf.push_str(";\n");
            }
            DirectiveKind::Style => {
                crate::nodes::style_directive::emit_style_directive(buf, source, d, inner);
            }
            DirectiveKind::Transition
            | DirectiveKind::In
            | DirectiveKind::Out
            | DirectiveKind::Animate => {
                let anchor = if name_end + 1 < inst.start_tag_end {
                    svn_core::Range::new(name_end, name_end + 1)
                } else {
                    svn_core::Range::new(name_end.saturating_sub(1), name_end)
                };
                let (wrapper, tail) = if d.kind == DirectiveKind::Animate {
                    (
                        "__svn_ensure_animation(",
                        "(undefined.mapElementTag('undefined'),__svn_AnimationMove",
                    )
                } else {
                    (
                        "__svn_ensure_transition(",
                        "(undefined.mapElementTag('undefined')",
                    )
                };
                buf.push_str(inner);
                buf.push_str(wrapper);
                buf.append_with_source(d.name.as_str(), name_range);
                if crate::util::content_mapper_mode() {
                    // svelte2tsx's span-map shape: the element argument
                    // maps to the directive name, and a transition gets
                    // the arguments Svelte passes.
                    buf.push('(');
                    buf.append_with_source("undefined.mapElementTag('undefined')", name_range);
                    if d.kind == DirectiveKind::Animate {
                        buf.push_str(",__svn_AnimationMove");
                    }
                    if let Some((text, range)) = expression {
                        buf.push_str(",(");
                        buf.append_with_source(text, range);
                        buf.push(')');
                    }
                    if d.kind != DirectiveKind::Animate {
                        crate::nodes::transition::push_transition_rest(
                            buf,
                            d.name.as_str(),
                            name_range,
                        );
                    }
                    buf.push_str("));\n");
                    continue;
                }
                buf.append_with_source(tail, anchor);
                if let Some((text, range)) = expression {
                    buf.append_with_source(",(", anchor);
                    buf.append_with_source(text, range);
                    buf.push(')');
                }
                buf.append_with_source(")", anchor);
                buf.push_str(");\n");
            }
            _ => {}
        }
    }
}

/// Emit a `<EXPR> = $inst;` assignment for `bind:this={EXPR}` on a
/// component. EXPR is the verbatim user-source range — covers both
/// simple-identifier (`bind:this={refs}`) and member-expression
/// (`bind:this={refs.instance}`) forms.
fn emit_bind_this_assignment(
    buf: &mut EmitBuffer,
    source: &str,
    inst: &svn_analyze::ComponentInstantiation,
    inst_local: &str,
    inner: &str,
) {
    if let Some(range) = &inst.bind_this_target {
        let Some(expr) = source.get(range.start as usize..range.end as usize) else {
            return;
        };
        if expr.trim().is_empty() {
            return;
        }
        // A target written with a cast (`bind:this={el as T}`) is
        // assigned as `el = instance as T`, as svelte2tsx writes it:
        // the cast is not something to assign to.
        let target = crate::nodes::binding::BindTarget::new(expr, Some(*range));
        buf.push_str(inner);
        target.write_head(buf);
        buf.push_str(" = ");
        buf.push_str(inst_local);
        target.write_tail(buf);
        buf.push_str(";\n");
    }
    if let Some(range) = &inst.bind_this_setter
        && let Some(setter) = source.get(range.start as usize..range.end as usize)
    {
        buf.push_str(inner);
        buf.push('(');
        buf.append_with_source(setter, *range);
        // Upstream writes this over the character after the setter, so
        // the call maps there.
        buf.append_with_source(
            &format!(")({inst_local})"),
            svn_core::Range::new(range.end, range.end + 1),
        );
        buf.push_str(";\n");
    }
}

/// Write a single property of a component-prop-check object literal,
/// dispatching on the analyze-side `PropShape` variant. Returns whether
/// it also wrote the `,` that separates it from the next property,
/// which it does for a comma sequence value: svelte2tsx writes that
/// separator over the character after the sequence, where TypeScript
/// reports the `':' expected` the bare sequence leaves open (see
/// [`crate::nodes::attribute::write_value`]).
fn write_prop_shape(
    buf: &mut EmitBuffer,
    source: &str,
    inst: &svn_analyze::ComponentInstantiation,
    p: &svn_analyze::PropShape,
) -> bool {
    let attr_range = p.attr_range();
    let comments = inst
        .prop_comments
        .iter()
        .find(|(range, _)| *range == attr_range)
        .map(|(_, thread)| thread);
    // A shorthand prop is written from its name alone, so svelte2tsx
    // drops the comments leading it and keeps only the trailing ones.
    if let Some(thread) = comments
        && !matches!(p, svn_analyze::PropShape::Shorthand { .. })
    {
        crate::nodes::comment::write_leading_comments(buf, source, thread);
    }
    let after_sequence = write_prop_shape_value(buf, source, p);
    if let Some(thread) = comments {
        crate::nodes::comment::write_trailing_comments(buf, source, thread);
        return false;
    }
    match after_sequence {
        Some(at) => {
            crate::nodes::attribute::write_value_suffix(buf, ",", Some(at));
            true
        }
        None => false,
    }
}

/// Writes a property's key and value. Returns what
/// [`crate::nodes::attribute::write_value`] returns for its value.
fn write_prop_shape_value(
    buf: &mut EmitBuffer,
    source: &str,
    p: &svn_analyze::PropShape,
) -> Option<u32> {
    let attr_range = p.attr_range();
    match p {
        svn_analyze::PropShape::Literal { name, value, .. } => {
            // CSS custom-property prop (`--foo-bar="#fff"`) — Svelte 5
            // applies these as CSS variables on the component's
            // wrapper element, not as Props. Mirrors upstream's
            // `__sveltets_2_cssProp(...)` treatment.
            if is_css_custom_prop_name(name) {
                buf.push_str("...__svn_css_prop({");
                write_quoted_prop_key_with_source(buf, name, attr_range);
                buf.push_str(" ");
                write_js_string_literal_to(buf, value);
                buf.push_str("})");
                return None;
            }
            write_quoted_prop_key_with_source(buf, name, attr_range);
            buf.push_str(" ");
            write_js_string_literal_to(buf, value);
        }
        svn_analyze::PropShape::Expression {
            name, expr_range, ..
        } => {
            let expr = source
                .get(expr_range.start as usize..expr_range.end as usize)
                .unwrap_or("");
            if is_css_custom_prop_name(name) {
                buf.push_str("...__svn_css_prop({");
                write_quoted_prop_key_with_source(buf, name, attr_range);
                buf.push_str(" (");
                buf.append_with_source(expr, *expr_range);
                buf.push_str(")})");
                return None;
            }
            write_quoted_prop_key_with_source(buf, name, attr_range);
            buf.push_str(" ");
            return crate::nodes::attribute::write_value(buf, expr, expr_range.start);
        }
        svn_analyze::PropShape::Shorthand { name, .. } => {
            // `{foo}` shorthand is only valid when the key is also a
            // valid JS identifier — otherwise expand to `"foo": foo`.
            if is_simple_js_identifier(name) {
                buf.append_with_source(name, attr_range);
            } else {
                write_quoted_prop_key_with_source(buf, name, attr_range);
                let _ = write!(buf, " {name}");
            }
        }
        svn_analyze::PropShape::BoolShorthand { name, .. } => {
            // `<Comp --foo>` (boolean shorthand
            // on a CSS custom-property attr) wraps the same way as
            // `--foo="value"` and `--foo={expr}`. Without the wrap
            // the prop hits excess-prop on the component's Props
            // type.
            //
            // The wrapped value is
            // `true`, NOT `""`. Upstream `Attribute.ts:164-168`
            // emits `'true'` for boolean shorthand on regular attrs
            // and only special-cases `popover=""`. We were emitting
            // `""` for every CSS-prop boolean shorthand, which
            // diverged.
            if is_css_custom_prop_name(name) {
                buf.push_str("...__svn_css_prop({");
                write_quoted_prop_key_with_source(buf, name, attr_range);
                buf.push_str(" true})");
                return None;
            }
            write_quoted_prop_key_with_source(buf, name, attr_range);
            buf.push_str(" true");
        }
        svn_analyze::PropShape::Spread { expr_range, .. } => {
            let expr = source
                .get(expr_range.start as usize..expr_range.end as usize)
                .unwrap_or("");
            crate::nodes::spread::write_spread_dots(buf, attr_range);
            buf.push('(');
            buf.append_with_source(expr, *expr_range);
            buf.push_str(")");
        }
        svn_analyze::PropShape::Attach { expr_range, .. } => {
            let tag = svn_parser::AttachTag {
                expression_range: *expr_range,
                range: attr_range,
            };
            match crate::nodes::attach_tag::expression_range(source, &tag) {
                Some(expr) => crate::nodes::attach_tag::emit_attach_entry(buf, source, expr),
                // `{@attach }` is a parse error the compiler reports; keep
                // the props literal well-formed.
                None => buf.push_str("[Symbol(\"@attach\")]: undefined"),
            }
        }
        svn_analyze::PropShape::GetSetBinding {
            name,
            getter_range,
            setter_range,
            ..
        } => {
            // Both ranges are parser-produced spans over `source`, so
            // direct slicing is in-bounds. There's no sensible partial
            // fallback — a missing getter or setter range would emit a
            // malformed `__svn_get_set_binding(...)` call.
            let getter = &source[getter_range.start as usize..getter_range.end as usize];
            let setter = &source[setter_range.start as usize..setter_range.end as usize];
            write_quoted_prop_key_with_source(buf, name, attr_range);
            // Svelte 5 `bind:name={get, set}` — emit through the
            // `__svn_get_set_binding(get, set)` helper so TS infers
            // `T` from the getter's return, checks the setter's
            // parameter against `T`, and flows the return out to the
            // prop slot.
            buf.push_str(" __svn_get_set_binding(");
            buf.append_with_source(getter, *getter_range);
            buf.push_str(", ");
            buf.append_with_source(setter, *setter_range);
            buf.push_str(")");
        }
        svn_analyze::PropShape::TemplateLiteral { name, parts, .. } => {
            // Multi-part interpolated quoted
            // attr (`name="lit {expr} more"`) emits as a TS
            // template literal so the embedded expressions are
            // type-checked through contextual typing AND the
            // prop's value carries a real `string` type. Mirrors
            // upstream svelte2tsx's `Attribute.ts:233`.
            //
            // Each Text part appends verbatim with backtick /
            // backslash / `${` escape sequences, and each
            // Expression part splices `${EXPR}` from the source
            // range so tsgo diagnostics on the inner expression
            // map back to the user's source position.
            //
            // When the attr name starts with
            // `--`, wrap the whole `key: \`…\`` pair in
            // `...__svn_css_prop({…})` like the Literal and
            // Expression variants do. Without the wrap the
            // CSS-prop attr would hit excess-prop on the component's
            // declared Props.
            let css_prop = is_css_custom_prop_name(name);
            if css_prop {
                buf.push_str("...__svn_css_prop({");
            }
            write_quoted_prop_key_with_source(buf, name, attr_range);
            buf.push_str(" `");
            for part in parts {
                match part {
                    svn_parser::AttrValuePart::Text { range } => {
                        for ch in range.slice(source).chars() {
                            match ch {
                                '`' => buf.push_str("\\`"),
                                '\\' => buf.push_str("\\\\"),
                                '$' => buf.push_str("\\$"),
                                '\n' => buf.push_literal_text("\n"),
                                _ => buf.push(ch),
                            }
                        }
                    }
                    svn_parser::AttrValuePart::Expression {
                        expression_range, ..
                    } => {
                        let Some(expr) = source
                            .get(expression_range.start as usize..expression_range.end as usize)
                        else {
                            buf.push_str("${undefined}");
                            continue;
                        };
                        buf.push_str("${");
                        buf.append_with_source(expr, *expression_range);
                        buf.push('}');
                    }
                }
            }
            buf.push('`');
            if css_prop {
                buf.push_str("})");
            }
        }
    }
    None
}

/// Quoted-key emit for component prop literals — matches upstream
/// svelte2tsx's component-instantiation prop shape, so tsgo's TS2353
/// echoes the key as `'"name"'` rather than `'name'`. Pushes a
/// TokenMapEntry covering the synthesized `"name"` text in the overlay
/// pointing to the user's attribute span so prop-check diagnostics land
/// at the user's source position.
/// Write a prop name as a quoted key and its `:`. svelte2tsx keeps the name's
/// source range and writes the quotes around it (the opening one over
/// the name's first character), so the opening quote maps to the name's
/// start and the closing one to the name's end: a diagnostic on the key
/// spans exactly the name.
fn write_quoted_prop_key_with_source(
    buf: &mut EmitBuffer,
    name: &str,
    attr_range: svn_core::Range,
) {
    let mut quoted = String::with_capacity(name.len() + 2);
    write_js_string_literal_to(&mut quoted, name);
    let start = attr_range.start;
    let end = start + name.len() as u32;
    if quoted.len() != name.len() + 2 || end > attr_range.end || name.is_empty() {
        // An escaped name has no byte-for-byte counterpart.
        buf.append_with_source(&quoted, attr_range);
        buf.push(':');
        return;
    }
    buf.append_with_source("\"", svn_core::Range::new(start, start + 1));
    buf.append_with_source(name, svn_core::Range::new(start, end));
    // The `:` shares the closing quote's source character, so a range
    // ending right after the key ends at the name's end.
    buf.append_with_source("\":", svn_core::Range::new(end, end + 1));
}

/// Write the `props` key of a component's constructor options. svelte2tsx
/// writes it as text following the moved component name, so a diagnostic
/// on the whole props object (a prop it does not accept, an excess
/// `children`) resolves to the name's last character.
///
/// With a span map (the content mapper) svelte2tsx maps the `props` key to
/// the whole tag name instead (`svelte:component` for a dynamic one), so
/// such a diagnostic starts there.
fn write_props_key(buf: &mut EmitBuffer, inst: &svn_analyze::ComponentInstantiation) {
    if crate::util::content_mapper_mode()
        && matches!(inst.ctor, svn_analyze::ComponentCtor::Ensured { .. })
    {
        let name = svn_core::Range::new(inst.node_start + 1, inst.tag_name_end);
        buf.append_with_source("props", name);
        buf.push(':');
        return;
    }
    buf.append_with_source("props:", inst.ctor_anchor);
}

/// Write a `{#snippet name(params)}...{/snippet}` block as an
/// arrow-callback property value on the parent component's call-site
/// props object:
///
/// ```ts
///     name: (params) => { async () => {
///         <snippet body>
///     };
///         return __svn_snippet_return();
///     }
/// ```
///
/// The body sits inside an inner `async () =>` wrapper so an
/// `{#await}` block anywhere under the snippet — which emits its
/// `await` inline, not inside a generated async callback — still has an
/// async context to sit in. Without it the overlay reads as `await`
/// inside a sync arrow and TypeScript fires TS1308. Standalone
/// `{#snippet}` declarations open the same wrapper.
///
/// The parameter text is spliced verbatim from the source — that
/// preserves user-provided type annotations, destructure patterns,
/// and default values. TypeScript's contextual typing reads the parent
/// component's declared `Snippet<[...]>` parameter shape through the
/// call signature's props slot and flows each tuple element into the
/// matching arrow parameter, so destructured snippet params pick up
/// real types instead of implicit-any.
pub(crate) fn write_snippet_arrow_prop(
    buf: &mut EmitBuffer,
    source: &str,
    s: &SnippetBlock,
    depth: usize,
    insts: &HashMap<u32, &svn_analyze::ComponentInstantiation>,
    action_counter: &mut usize,
) {
    let indent = "    ".repeat(depth);
    let body_indent = "    ".repeat(depth + 1);
    let params_text = source
        .get(s.parameters_range.start as usize..s.parameters_range.end as usize)
        .unwrap_or("")
        .trim();
    // The key is the snippet's name as written, so a diagnostic on the
    // key (a duplicate `children`) lands on `{#snippet NAME`.
    match snippet_name_range(source, s) {
        Some(range) if is_simple_js_identifier(&s.name) => buf.append_with_source(&s.name, range),
        _ => write_object_key(buf, &s.name),
    }
    if params_text.is_empty() {
        let _ = writeln!(buf, ": () => {{ async () => {{");
        emit_template_body(buf, source, &s.body, depth + 1, insts, action_counter);
        let _ = writeln!(buf, "{body_indent}}};");
        let _ = writeln!(buf, "{body_indent}return __svn_snippet_return();");
        let _ = write!(buf, "{indent}}}");
        return;
    }
    // The parameter list is the user's text; map it so a diagnostic on
    // a parameter (an implicit `any`) lands on it.
    let raw = source
        .get(s.parameters_range.start as usize..s.parameters_range.end as usize)
        .unwrap_or("");
    let params_start = s.parameters_range.start + (raw.len() - raw.trim_start().len()) as u32;
    buf.push_str(": (");
    buf.append_with_source(
        params_text,
        svn_core::Range::new(params_start, params_start + params_text.len() as u32),
    );
    let _ = writeln!(buf, ") => {{ async () => {{");
    emit_template_body(buf, source, &s.body, depth + 1, insts, action_counter);
    let _ = writeln!(buf, "{body_indent}}};");
    let _ = writeln!(buf, "{body_indent}return __svn_snippet_return();");
    let _ = write!(buf, "{indent}}}");
}

/// Write an object-literal key. Plain JS identifiers are emitted bare;
/// anything with a hyphen, a non-ident character, or a JS reserved
/// word lookalike is double-quoted (always safe).
/// Source range of NAME in `{#snippet NAME…}`: the name follows the
/// `{#snippet` keyword and its whitespace.
fn snippet_name_range(source: &str, s: &SnippetBlock) -> Option<svn_core::Range> {
    const OPENER: &str = "{#snippet";
    let after = s.range.start as usize + OPENER.len();
    let rest = source.get(after..)?;
    let start = after + (rest.len() - rest.trim_start().len());
    let end = start + s.name.len();
    (source.get(start..end)? == s.name.as_str())
        .then(|| svn_core::Range::new(start as u32, end as u32))
}

fn write_object_key(buf: &mut EmitBuffer, name: &str) {
    if is_simple_js_identifier(name) {
        buf.push_str(name);
    } else {
        write_js_string_literal_to(buf, name);
    }
}

/// Write `value` as a JS double-quoted string literal, escaping the
/// usual unsafe characters. Generic over the `fmt::Write` sink so it
/// serves both the `EmitBuffer` overlay stream and a plain `String`
/// pre-format buffer (used by `write_quoted_prop_key_with_source` to
/// hand a single chunk to `EmitBuffer::append_with_source`). Pure ASCII
/// assumption — Svelte attribute values are decoded earlier in the
/// pipeline.
fn write_js_string_literal_to<W: core::fmt::Write>(out: &mut W, value: &str) {
    let _ = out.write_char('"');
    for c in value.chars() {
        let _ = match c {
            '"' => out.write_str("\\\""),
            '\\' => out.write_str("\\\\"),
            '\n' => out.write_str("\\n"),
            '\r' => out.write_str("\\r"),
            '\t' => out.write_str("\\t"),
            c if (c as u32) < 0x20 => write!(out, "\\u{:04x}", c as u32),
            c => out.write_char(c),
        };
    }
    let _ = out.write_char('"');
}

/// The constructor and instance locals of an instantiation. For the
/// content mapper they are svelte2tsx's names: a message naming one
/// reads the same, and instances sharing a name report one problem once.
pub(crate) fn instance_names(inst: &svn_analyze::ComponentInstantiation) -> (String, String) {
    if crate::util::content_mapper_mode() && !inst.svelte2tsx_name.is_empty() {
        let name = &inst.svelte2tsx_name;
        (format!("{name}C"), name.clone())
    } else {
        (
            svn_core::synth_names::component_local(inst.node_start),
            svn_core::synth_names::instance_local(inst.node_start),
        )
    }
}
