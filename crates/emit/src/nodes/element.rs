//! DOM element + `<svelte:*>` element emission (the dispatch layer).
//!
//! Mirrors upstream svelte2tsx's
//! `language-tools/packages/svelte2tsx/src/htmlxtojsx_v2/nodes/Element.ts`.
//!
//! Each `<tag …>` becomes a `svelteHTML.createElement("tag", { …attrs })`
//! call wrapped in a scoped `{ }` block. Per-attribute-type emit lives
//! in sibling modules:
//!
//! - [`crate::nodes::attribute`] — plain / expression / shorthand
//!   attribute entries + the attribute-skip table.
//! - [`crate::nodes::spread`] — `{...EXPR}` spreads.
//! - [`crate::nodes::attach_tag`] — `{@attach EXPR}` attachments
//!   (parser routes these through the spread shape with `is_attach:
//!   true`).
//! - [`crate::nodes::class`] — `class:foo={…}` directive checks.
//! - [`crate::nodes::style_directive`] — `style:foo={…}` directive
//!   checks.
//! - [`crate::nodes::animation`] — `animate:NAME(…)` directive call
//!   typing.
//! - [`crate::nodes::transition`] — `transition:` / `in:` / `out:`
//!   directive call typing.

use std::collections::HashMap;
use std::fmt::Write;

use crate::emit_buffer::EmitBuffer;
use crate::nodes::action::{
    emit_dom_action_decls, emit_dom_action_void_refs, emit_use_directives_inline_legacy,
};
use crate::nodes::animation::emit_animation_directive;
use crate::nodes::attribute::{emit_expression, emit_plain, emit_shorthand, should_skip};
use crate::nodes::binding::emit_element_bind_checks_inline;
use crate::nodes::class::emit_class_directive;
use crate::nodes::let_directive::emit_children_with_let_bindings;
use crate::nodes::spread::emit_spread;
use crate::nodes::style_directive::emit_style_directive;
use crate::nodes::transition::emit_transition_directive;

/// Feature gate for the upstream-shape DOM-element emit pipeline.
/// On by default; opt OUT via `SVN_DOM_ELEMENT_EMIT=0` / `=false` /
/// `=off` if a user reports a regression while the shape is being
/// tuned. Opt-out path retained for a release or two; delete when
/// the directives + svelte:* namespaces phase also lands.
pub(crate) fn dom_element_emit_enabled() -> bool {
    use std::sync::OnceLock;
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        !matches!(
            std::env::var("SVN_DOM_ELEMENT_EMIT")
                .ok()
                .as_deref()
                .map(str::trim)
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("0" | "false" | "no" | "off")
        )
    })
}

/// Drive the full DOM-element emit pipeline for a static-tag element
/// (`<div ...>`, `<button ...>`, `<slot>`, etc.):
///
///   action decls → element open → directive checks → bind checks
///     → action void refs → children walk → element close
///
/// `<slot>` is the Svelte-4 named-slot mechanism — its attrs are
/// slot props passed to the consumer via `let:propName`, NOT HTML
/// attributes. Upstream svelte2tsx emits these via
/// `__sveltets_createSlot("name", {...})` against the synthesized
/// component slot type; we don't model that yet, so skip the
/// createElement emit entirely (which would otherwise fire TS2353
/// for every slot prop against the real HTMLSlotElement attribute
/// shape).
pub(crate) fn emit_element_node(
    buf: &mut EmitBuffer,
    source: &str,
    e: &svn_parser::Element,
    depth: usize,
    insts: &HashMap<u32, &svn_analyze::ComponentInstantiation>,
    action_counter: &mut usize,
) {
    let dom_emit = dom_element_emit_enabled() && e.name.as_str() != "slot";
    let inner_depth = if dom_emit { depth + 1 } else { depth };
    // Emit `<slot>` as
    // `__svn_create_slot("NAME", { ...attrs });` so each slot's name
    // checks against `keyof $$Slots` (TS2345) and its props check
    // against `$$Slots[Name]` (TS2322 / TS2353). Mirrors upstream
    // svelte2tsx's `htmlxtojsx_v2/nodes/Element.ts`
    // (`getStartTransformation`, `case 'slot'`, building
    // `__sveltets_createSlot(...)`); the `name` attribute itself is
    // dropped from the props object by `Attribute.ts`'s
    // `parent.type === 'Slot'` name-skip guard. Emit BEFORE
    // the children walk so slot fallback content type-checks
    // independently. The companion `const __svn_create_slot = …`
    // declaration lives at the top of the template-check fn body
    // (`emit_template_check_fn`) gated on
    // `fragment_contains_slot`.
    if e.name.as_str() == "slot" {
        emit_slot_check(buf, source, e, depth);
    }
    // Action declarations emitted BEFORE createElement so the
    // 3-arg overload can reference them in its second arg.
    let action_indices = if dom_emit {
        emit_dom_action_decls(
            buf,
            source,
            e.name.as_str(),
            &e.attributes,
            inner_depth,
            action_counter,
        )
    } else {
        let first = *action_counter;
        first..first
    };
    if dom_emit {
        emit_dom_element_open(
            buf,
            source,
            e.range.start,
            e.name.as_str(),
            true,
            &e.attributes,
            depth,
            &action_indices,
        );
        emit_dom_directive_checks(buf, source, e.name.as_str(), &e.attributes, inner_depth);
    }
    emit_element_bind_checks_inline(buf, source, e.name.as_str(), &e.attributes, inner_depth);
    if dom_emit {
        emit_dom_action_void_refs(buf, &action_indices, inner_depth);
    } else {
        // Non-dom-emit path retains pre-Phase-2 behavior.
        emit_use_directives_inline_legacy(
            buf,
            source,
            e.name.as_str(),
            &e.attributes,
            inner_depth,
            action_counter,
        );
    }
    emit_children_with_let_bindings(
        buf,
        source,
        &e.attributes,
        &e.children,
        inner_depth,
        insts,
        action_counter,
    );
    if dom_emit {
        emit_dom_element_close(buf, depth);
    }
}

/// Drive the DOM-element emit pipeline for `<svelte:element
/// this={tagExpr}>`. The tag is runtime-dynamic, so the emission
/// falls back to `HTMLElement` for bind:this. Otherwise the same shape
/// as [`emit_element_node`].
pub(crate) fn emit_svelte_element_node(
    buf: &mut EmitBuffer,
    source: &str,
    s: &svn_parser::SvelteElement,
    depth: usize,
    insts: &HashMap<u32, &svn_analyze::ComponentInstantiation>,
    action_counter: &mut usize,
) {
    use svn_parser::SvelteElementKind;
    // `<svelte:component this={X}>` and `<svelte:self>` route through the
    // same component-instantiation emit path as a regular `<Component>`
    // node, so their props, events and bindings are checked. The analyze
    // phase records them in `summary.component_instantiations` and emit
    // walks them through `emit_component_call`:
    // `__svn_ensure_component(<this expr>); new $$_C({…})` for
    // `<svelte:component>`, svelte2tsx's untyped
    // `__svn_create_component_any({…})` for `<svelte:self>`.
    if matches!(
        s.kind,
        SvelteElementKind::SelfRef | SvelteElementKind::Component
    ) && let Some(inst) = insts.get(&s.range.start)
    {
        let snippet_children: Vec<&svn_parser::SnippetBlock> = s
            .children
            .nodes
            .iter()
            .filter_map(|n| match n {
                svn_parser::Node::SnippetBlock(b) => Some(b.as_ref()),
                _ => None,
            })
            .collect();
        // `let:` directives on `<svelte:component>` / `<svelte:self>`
        // consume the synthetic component's default slot — same shape as a
        // regular `<Comp let:foo>`. Dropping the destructure would leave
        // user-declared `let:foo` names as undefined references inside
        // children (or read as module-scope names). Mirror upstream
        // `InlineComponent.ts:166` by routing through the same
        // `collect_let_destructures` + `emit_let_slot_destructure`
        // pipeline regular `<Comp>` uses.
        //
        // Slot-attr case (`<svelte:component slot="X" let:foo>`) is
        // distinct — the `let:` then targets the PARENT's
        // `$$slot_def["X"]` and gets handled at the parent's child
        // walk via `try_emit_slot_let_consumer_open`. Skip the local
        // destructure here so we don't double-emit.
        // SVELTE-4-COMPAT: only when this component fills a slot of its
        // parent component; elsewhere `slot` is a prop.
        let has_slot_attr = inst.fills_parent_slot
            && svn_analyze::literal_attr_value(&s.attributes, "slot", source).is_some();
        let let_destructures = if has_slot_attr {
            Vec::new()
        } else {
            crate::nodes::let_directive::collect_let_destructures(source, &s.attributes)
        };
        let has_let_bindings = !let_destructures.is_empty();
        // Pre-scan children for
        // `<Inner slot="X" let:foo>` consumers — when ANY exists,
        // the parent's component instance must be hoisted to a
        // local so the consumer wrapper can reference
        // `parent.$$slot_def["X"]`. Same shape as
        // `emit_component_node`'s pre-scan; without it the
        // svelte:component / svelte:self path passed `false` for
        // the hoist signal and named-slot child consumers got
        // dropped (their let-names became undeclared inside the
        // child walk).
        let any_child_consumes_slot_let =
            crate::nodes::let_directive::fragment_has_slot_let_consumer(source, &s.children);
        crate::nodes::inline_component::emit_component_call(
            buf,
            source,
            inst,
            depth,
            &snippet_children,
            insts,
            action_counter,
            has_let_bindings || any_child_consumes_slot_let,
        );
        let child_depth = depth + 1;
        let final_child_depth = if has_let_bindings {
            let inner_open_indent = "    ".repeat(child_depth);
            let _ = writeln!(buf, "{inner_open_indent}{{");
            let dest_depth = child_depth + 1;
            crate::nodes::let_directive::emit_let_slot_destructure(
                buf,
                source,
                inst,
                &let_destructures,
                "default",
                None,
                dest_depth,
            );
            dest_depth
        } else {
            child_depth
        };
        // Walk non-snippet children via `walk_child_with_slot_let`
        // (not plain `emit_template_node`) so any
        // `<Inner slot="X" let:foo>` consumer below opens its
        // wrapper destructure against THIS component's
        // `$$slot_def["X"]`. Mirrors `emit_component_node`.
        for child in &s.children.nodes {
            if matches!(child, svn_parser::Node::SnippetBlock(_)) {
                continue;
            }
            crate::nodes::let_directive::walk_child_with_slot_let(
                buf,
                source,
                child,
                final_child_depth,
                insts,
                action_counter,
                Some(inst),
            );
        }
        if has_let_bindings {
            let inner_close_indent = "    ".repeat(child_depth);
            let _ = writeln!(buf, "{inner_close_indent}}}");
        }
        crate::nodes::inline_component::emit_component_call_close(buf, depth);
        return;
    }
    let dom_emit = dom_element_emit_enabled();
    let inner_depth = if dom_emit { depth + 1 } else { depth };
    // The tag a `use:` / `transition:` / `animate:` directive sees as its
    // element, as upstream's `Element` computes it: `<svelte:body>` is
    // the document body, every other special element keeps its own
    // `svelte:*` name, which types the element as `any`.
    let directive_tag = if matches!(s.kind, SvelteElementKind::Body) {
        "body".to_string()
    } else {
        format!("svelte:{}", s.kind.as_str())
    };
    let action_indices = if dom_emit {
        emit_dom_action_decls(
            buf,
            source,
            &directive_tag,
            &s.attributes,
            inner_depth,
            action_counter,
        )
    } else {
        let first = *action_counter;
        first..first
    };
    // `<svelte:boundary>`'s `failed` / `pending` snippets must emit INSIDE
    // the createElement attrs object (`failed: (e) => {…}`) so `(e)` types
    // against svelte/elements' `'svelte:boundary'.failed` snippet-prop
    // signature. The regular snippet-block emit path (`void ((e: any) =>
    // {…})`) would disconnect them from the boundary's prop signature.
    //
    // Identify the failed/pending snippets up front so they can be
    // (a) injected as createElement props and (b) skipped from the
    // children walk (avoiding double-emit). Other snippet names
    // (user-defined) walk through the regular path.
    let boundary_snippet_props: Vec<&svn_parser::SnippetBlock> =
        if dom_emit && matches!(s.kind, SvelteElementKind::Boundary) {
            s.children
                .nodes
                .iter()
                .filter_map(|n| match n {
                    svn_parser::Node::SnippetBlock(b)
                        if b.name.as_str() == "failed" || b.name.as_str() == "pending" =>
                    {
                        Some(b.as_ref())
                    }
                    _ => None,
                })
                .collect()
        } else {
            Vec::new()
        };
    if dom_emit {
        if matches!(s.kind, SvelteElementKind::Boundary) {
            // Inline emit so boundary's `failed` / `pending` snippets
            // type against the createElement's contextual prop
            // signature.
            let tag = format!("svelte:{}", s.kind.as_str());
            emit_dom_element_open_with_snippet_props(
                buf,
                source,
                s.range.start,
                &tag,
                true,
                &s.attributes,
                depth,
                &action_indices,
                &boundary_snippet_props,
                insts,
                action_counter,
            );
        } else {
            emit_svelte_element_open(buf, source, s, depth, &action_indices);
        }
        emit_dom_directive_checks(buf, source, &directive_tag, &s.attributes, inner_depth);
    }
    // `bind:this` assigns the element on `<svelte:body>` (as `body`) and
    // `<svelte:element>`; elsewhere it is an attribute (`Binding.ts`'s
    // `supportsBindThis`), which the open tag already wrote.
    let bind_tag = match s.kind {
        SvelteElementKind::Element => String::new(),
        SvelteElementKind::Body => "body".to_string(),
        other => format!("svelte:{}", other.as_str()),
    };
    emit_element_bind_checks_inline(buf, source, &bind_tag, &s.attributes, inner_depth);
    if dom_emit {
        emit_dom_action_void_refs(buf, &action_indices, inner_depth);
    } else {
        emit_use_directives_inline_legacy(
            buf,
            source,
            &directive_tag,
            &s.attributes,
            inner_depth,
            action_counter,
        );
    }
    if !boundary_snippet_props.is_empty() {
        // Boundary case: failed / pending snippets were already emitted
        // inline as createElement props. Walk the rest of the children
        // (any other content the user put inside `<svelte:boundary>`).
        // Filter out the matched snippets to avoid double-emit.
        let filtered = svn_parser::Fragment {
            comments: Vec::new(),
            nodes: s
                .children
                .nodes
                .iter()
                .filter(|n| match n {
                    svn_parser::Node::SnippetBlock(b) => {
                        b.name.as_str() != "failed" && b.name.as_str() != "pending"
                    }
                    _ => true,
                })
                .cloned()
                .collect(),
            range: s.children.range,
        };
        emit_children_with_let_bindings(
            buf,
            source,
            &s.attributes,
            &filtered,
            inner_depth,
            insts,
            action_counter,
        );
    } else {
        emit_children_with_let_bindings(
            buf,
            source,
            &s.attributes,
            &s.children,
            inner_depth,
            insts,
            action_counter,
        );
    }
    if dom_emit {
        emit_dom_element_close(buf, depth);
    }
}

/// Emit the upstream-shape `svelteHTML.createElement("tag", { …attrs });`
/// call for a DOM element. Opens a scoped `{ }` block so element-local
/// let-bindings (`{@const}`, `let:x`, action-attr `const $$action_N`)
/// stay confined to this element — matches upstream Element.ts's
/// transformation result.
///
/// Output shape (matches upstream svelte2tsx):
///   `{ svelteHTML.createElement("tag", { "name": value, name2, … }); `
/// Closing `}` is emitted by the caller after children + bind/use
/// checks recurse into the same scope. `tag_literal` controls whether
/// the first arg is a quoted string literal (`"div"`) — set false for
/// `svelte:element this={tag}` where the caller passes the expression
/// verbatim as `tag_name`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_dom_element_open(
    buf: &mut EmitBuffer,
    source: &str,
    tag_start: u32,
    tag_name: &str,
    tag_literal: bool,
    attributes: &[svn_parser::Attribute],
    depth: usize,
    action_indices: &std::ops::Range<usize>,
) {
    emit_dom_element_open_with_snippet_props(
        buf,
        source,
        tag_start,
        tag_name,
        tag_literal,
        attributes,
        depth,
        action_indices,
        &[],
        &HashMap::new(),
        &mut 0,
    );
}

/// Variant of [`emit_dom_element_open`] that also emits a slice of
/// `{#snippet NAME(params)}` blocks as `NAME: (params) => {…}` props
/// inside the createElement attrs object — used for `<svelte:boundary>`'s
/// `failed` / `pending` snippet children. Mirrors upstream svelte2tsx
/// where `<svelte:boundary failed:(e) => {…}>` is emitted INSIDE the
/// createElement attrs so `(e)` types against svelte/elements'
/// `'svelte:boundary'.failed` snippet-prop signature.
///
/// Emitted as ordinary snippet blocks, the boundary's failed/pending
/// snippets would be disconnected from the boundary's prop signature:
/// the declared `failed: Snippet<[error, reset]>` shape would never
/// reach the snippet body, and `e` would get no type from it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_dom_element_open_with_snippet_props(
    buf: &mut EmitBuffer,
    source: &str,
    tag_start: u32,
    tag_name: &str,
    tag_literal: bool,
    attributes: &[svn_parser::Attribute],
    depth: usize,
    action_indices: &std::ops::Range<usize>,
    snippet_props: &[&svn_parser::SnippetBlock],
    insts: &HashMap<u32, &svn_analyze::ComponentInstantiation>,
    action_counter: &mut usize,
) {
    let indent = "    ".repeat(depth);
    let call_start = buf.len();
    // Build the `__svn_union(__svn_action_0, __svn_action_1, …)`
    // second arg when any `use:` directives are present. Matches
    // upstream `svelte2tsx`'s 3-arg overload emit — the `attrs`
    // parameter type becomes `Elements[Key] & T` (intersection)
    // which tsgo eagerly expands in error messages.
    let union_prefix = if action_indices.is_empty() {
        String::new()
    } else {
        let mut args = String::new();
        for (i, index) in action_indices.clone().enumerate() {
            if i > 0 {
                args.push_str(", ");
            }
            let _ = write!(args, "__svn_action_{index}");
        }
        format!("__svn_union({args}), ")
    };
    // The call head stands in for the tag's `<` and a literal tag name
    // is the source name, the way svelte2tsx's `Element.ts` writes them
    // over the start tag. A diagnostic anywhere on the head maps to the
    // `<`, and one on the punctuation after the name to the name.
    let lt = svn_core::Range::new(tag_start, tag_start + 1);
    let typings = crate::util::typings_namespace();
    buf.append_synthetic(&indent);
    if tag_literal {
        buf.append_with_source(&format!("{{ {typings}.createElement(\""), lt);
        let name_start = tag_start as usize + 1;
        let name_end = name_start + tag_name.len();
        if source.get(name_start..name_end) == Some(tag_name) {
            buf.append_with_source(
                tag_name,
                svn_core::Range::new(name_start as u32, name_end as u32),
            );
        } else {
            buf.append_synthetic(tag_name);
        }
        let _ = write!(buf, "\", {union_prefix}{{");
    } else {
        buf.append_with_source(&format!("{{ {typings}.createElement("), lt);
        let _ = write!(buf, "{tag_name}, {union_prefix}{{");
    }
    let mut any = false;
    // Attribute-name case-folding (upstream `transformAttributeCase`)
    // applies only to static DOM elements that are NOT custom elements.
    // A dynamic `<svelte:element this={expr}>` (non-literal tag) keeps
    // names verbatim, as does a custom element — autonomous (`my-el`,
    // tag contains `-`) or customized built-in (`<div is="x-y">`, an `is`
    // attribute whose value contains `-`). Mirrors upstream's
    // `Element.isCustomElement()` (Element.ts:263-275).
    let is_custom_element = (tag_literal && tag_name.contains('-'))
        || attributes.iter().any(|a| match a {
            svn_parser::Attribute::Plain(p) if p.name.as_str() == "is" => p
                .value
                .as_ref()
                .and_then(|v| v.parts.first())
                .is_some_and(|part| match part {
                    svn_parser::AttrValuePart::Text { range } => range.slice(source).contains('-'),
                    _ => false,
                }),
            _ => false,
        });
    // Upstream gates `transformAttributeCase` on `!preserveCase`
    // (the `namespace: 'foreign'` option), but `svelte-check --tsgo`
    // never passes a namespace to svelte2tsx, so case is never preserved.
    // A `<svelte:window>`-style element is not an `Element` node to
    // svelte2tsx, so its attribute names keep their case and its numeric
    // attributes stay strings; `<svelte:element>` (passed with a
    // non-literal tag) is one.
    let svelte_element = !tag_literal;
    let parent_is_element = !(tag_literal && tag_name.starts_with("svelte:"));
    let should_lowercase =
        parent_is_element && !is_custom_element && !crate::util::preserve_attribute_case();
    // The line break after a comma sequence value's separator, until the
    // next attribute that writes anything (see
    // [`map_line_break_after_separator`]).
    let mut line_break: Option<u32> = None;
    // For the content mapper svelte2tsx gives an attribute or event
    // handler whose key the element already has its own
    // `createElement` call after the element's, so TypeScript checks it
    // like the first instead of reporting a duplicate property (1117).
    let split_repeats = crate::util::content_mapper_mode() && tag_name != "slot";
    let mut keys: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut repeated = EmitBuffer::with_capacity(0);
    let moved_comments = comments_moved_with_directives(attributes, source);
    for attr in attributes {
        if split_repeats
            && let Some(key) = repeat_key(attr, should_lowercase, svelte_element)
            && !keys.insert(key)
        {
            let tag = if tag_literal {
                format!("\"{tag_name}\"")
            } else {
                "\"\"".to_string()
            };
            let _ = writeln!(repeated, "{indent}{typings}.createElement({tag}, {{");
            match attr {
                svn_parser::Attribute::Plain(p) => {
                    emit_plain(
                        &mut repeated,
                        source,
                        p,
                        depth + 1,
                        should_lowercase,
                        parent_is_element,
                    );
                }
                svn_parser::Attribute::Expression(e) => {
                    emit_expression(&mut repeated, source, e, depth + 1, should_lowercase);
                }
                svn_parser::Attribute::Shorthand(sh) => {
                    emit_shorthand(&mut repeated, source, sh, depth + 1);
                }
                svn_parser::Attribute::Directive(d) => {
                    emit_dom_event_handler(&mut repeated, source, d, depth + 1);
                }
                _ => {}
            }
            let _ = writeln!(repeated, "{indent}}});");
            continue;
        }
        settle_line_break(buf, &mut line_break);
        match attr {
            svn_parser::Attribute::Plain(p) => {
                if should_skip(p.name.as_str(), p.value.as_ref(), svelte_element) {
                    continue;
                }
                if !any {
                    buf.push_str("\n");
                    any = true;
                }
                if emit_plain(
                    buf,
                    source,
                    p,
                    depth + 1,
                    should_lowercase,
                    parent_is_element,
                ) {
                    settle_line_break(buf, &mut line_break);
                    line_break = Some(buf.len() as u32 - 1);
                }
            }
            svn_parser::Attribute::Expression(e) => {
                if should_skip(e.name.as_str(), None, svelte_element) {
                    continue;
                }
                if !any {
                    buf.push_str("\n");
                    any = true;
                }
                if emit_expression(buf, source, e, depth + 1, should_lowercase) {
                    settle_line_break(buf, &mut line_break);
                    line_break = Some(buf.len() as u32 - 1);
                }
            }
            svn_parser::Attribute::Shorthand(s) => {
                if should_skip(s.name.as_str(), None, svelte_element) {
                    continue;
                }
                if !any {
                    buf.push_str("\n");
                    any = true;
                }
                emit_shorthand(buf, source, s, depth + 1);
            }
            svn_parser::Attribute::Comment(c) => {
                // Thread an in-tag JS comment verbatim onto its own line
                // inside the createElement attrs object, so a
                // `// @ts-ignore` / `// @ts-expect-error` directive
                // suppresses the diagnostic on the attribute that
                // follows it (and, for `@ts-expect-error`, fires TS2578
                // when nothing follows errs — both match tsgo natively
                // once the comment reaches the overlay). Mirrors upstream
                // svelte2tsx's leading/trailing comment threading
                // (htmlxtojsx_v2/nodes/Comment.ts, PR #2950). Non-directive
                // comments are inert, so emitting all in-tag comments is
                // safe and keeps the attrs object shaped like upstream's.
                if moved_comments.contains(&c.range.start) {
                    continue;
                }
                if let Some(text) = source.get(c.range.start as usize..c.range.end as usize) {
                    if !any {
                        buf.push_str("\n");
                        any = true;
                    }
                    // svelte2tsx writes the comment itself next, from
                    // its source text.
                    if let Some(at) = line_break.take() {
                        map_line_break_after_separator(buf, at, Some(c.range.start));
                    }
                    buf.push_str(&"    ".repeat(depth + 1));
                    buf.append_with_source(text, c.range);
                    buf.push_str("\n");
                }
            }
            svn_parser::Attribute::Spread(s) => {
                // Bail-check first (skip empty / whitespace-only
                // expressions) so the leading newline only flushes
                // when we're going to emit. Mirrors the per-attribute
                // pattern used for plain/expression/shorthand above.
                if !crate::nodes::spread::can_emit(source, s) {
                    continue;
                }
                if !any {
                    buf.push_str("\n");
                    any = true;
                }
                emit_spread(buf, source, s, depth);
            }
            svn_parser::Attribute::Attach(a) => {
                let Some(expr) = crate::nodes::attach_tag::expression_range(source, a) else {
                    continue;
                };
                if !any {
                    buf.push_str("\n");
                    any = true;
                }
                buf.push_str(&"    ".repeat(depth + 1));
                crate::nodes::attach_tag::emit_attach_entry(buf, source, expr);
                buf.push_str(",\n");
            }
            // Directives mostly handled outside createElement (bind/use
            // passes + emit_dom_directive_checks). Exception:
            // `on:event={handler}` is emitted INLINE as an `"on:NAME":
            // handler` attribute key — matches upstream svelte2tsx's
            // `htmlxtojsx_v2/nodes/EventHandler.ts` for the DOM-element
            // branch. Without this, tsgo never sees the user's handler
            // body and any reassignments inside it never narrow the
            // captured variables — e.g. `<button on:click={() => x =
            // "a"}>` with later `x === "b"` falsely fires TS2367
            // because flow-narrowing collapses x to its initial literal.
            svn_parser::Attribute::Directive(d) => {
                // A `let:` no parent component destructured is an
                // ordinary attribute to svelte2tsx (`Let.ts` →
                // `handleAttribute`, named `let:NAME`).
                if d.kind == svn_parser::DirectiveKind::Let
                    && !crate::nodes::let_directive::lets_destructured_by_parent(attributes)
                {
                    if !any {
                        buf.push_str("\n");
                        any = true;
                    }
                    emit_let_attribute(buf, source, d, depth + 1, should_lowercase);
                }
                if d.kind == svn_parser::DirectiveKind::On {
                    if !any {
                        buf.push_str("\n");
                        any = true;
                    }
                    emit_dom_event_handler(buf, source, d, depth + 1);
                }
                // A `bind:` the typed binding passes don't model, and any
                // get/set pair but `bind:this`, is an attribute upstream
                // (`"bind:NAME": EXPR` in the createElement literal,
                // Binding.ts `preserveBind`): a name the element's
                // attribute type doesn't declare fires TS2353 there, a
                // value it doesn't accept TS2322, and the expression is
                // read.
                if is_bind_attribute(d, tag_literal, tag_name)
                    && let Some(parts) = dom_bind_attribute_parts(source, d)
                {
                    if !any {
                        buf.push_str("\n");
                        any = true;
                    }
                    emit_dom_bind_attribute(buf, parts, depth + 1);
                }
            }
        }
    }
    settle_line_break(buf, &mut line_break);
    // Snippet-as-prop entries (boundary's `failed` / `pending`).
    // Emitted as `NAME: (params) => { body; return
    // __svn_snippet_return(); },` inside the createElement attrs so
    // `(params)` types against the element's declared snippet-prop
    // signature.
    for snippet in snippet_props {
        if !any {
            buf.push_str("\n");
            any = true;
        }
        let prop_indent = "    ".repeat(depth + 1);
        buf.push_str(&prop_indent);
        crate::nodes::inline_component::write_snippet_arrow_prop(
            buf,
            source,
            snippet,
            depth + 1,
            insts,
            action_counter,
        );
        buf.push_str(",\n");
    }
    if any {
        let _ = writeln!(buf, "{indent}}});");
        // svelte2tsx writes the call over the start tag as one line,
        // whatever lines the tag's attributes are on, so a `@ts-ignore`
        // or `@ts-expect-error` comment on the line above covers all of
        // it.
        if snippet_props.is_empty() {
            buf.join_lines_from(call_start, false);
        }
    } else {
        buf.push_str("}); ");
    }
    if !repeated.as_str().is_empty() {
        if !any {
            buf.push_str("\n");
        }
        buf.append_buffer(repeated);
    }
}

/// The key svelte2tsx tracks repeats of on an element: an attribute's
/// name (case-folded where the element's names are) or `on:<event>`.
/// `data-` attributes (`data-sveltekit-` aside) have none.
fn repeat_key(
    attr: &svn_parser::Attribute,
    lowercase: bool,
    svelte_element: bool,
) -> Option<String> {
    let name = match attr {
        svn_parser::Attribute::Plain(p) => {
            if should_skip(p.name.as_str(), p.value.as_ref(), svelte_element) {
                return None;
            }
            p.name.as_str()
        }
        svn_parser::Attribute::Expression(e) => {
            if should_skip(e.name.as_str(), None, svelte_element) {
                return None;
            }
            e.name.as_str()
        }
        svn_parser::Attribute::Shorthand(s) => {
            if should_skip(s.name.as_str(), None, svelte_element) {
                return None;
            }
            s.name.as_str()
        }
        svn_parser::Attribute::Directive(d) if d.kind == svn_parser::DirectiveKind::On => {
            return Some(format!("on:{}", d.name));
        }
        _ => return None,
    };
    if name.starts_with("data-") && !name.starts_with("data-sveltekit-") {
        return None;
    }
    Some(if lowercase {
        name.to_lowercase()
    } else {
        name.to_string()
    })
}

/// Is `d` a `bind:` directive written into the element's attribute
/// literal? See the call site in [`emit_dom_element_open_with_snippet_props`].
fn is_bind_attribute(d: &svn_parser::Directive, tag_literal: bool, tag_name: &str) -> bool {
    d.kind == svn_parser::DirectiveKind::Bind
        && (crate::nodes::binding::is_attribute_binding(d)
            || (d.name.as_str() == "this"
                && tag_literal
                && tag_name.starts_with("svelte:")
                && tag_name != "svelte:body"))
}

/// The value side of a `"bind:NAME": …` attribute entry.
enum BindValue<'a> {
    /// `bind:NAME={expr}` / `bind:NAME` — the expression as written.
    Expr {
        text: &'a str,
        range: svn_core::Range,
    },
    /// `bind:NAME={get, set}` — upstream passes
    /// `__sveltets_2_get_set_binding(get, set)` as the value.
    GetSet {
        getter: &'a str,
        getter_range: svn_core::Range,
        setter: &'a str,
        setter_range: svn_core::Range,
    },
}

/// The pieces of a `"bind:NAME": (EXPR),` attribute entry: the key
/// text and the source byte it anchors to, plus the value.
struct DomBindAttribute<'a> {
    key_text: &'a str,
    key_anchor: u32,
    /// Where the directive's `=` is, when it has one: the key's closing
    /// quote maps there.
    key_equals: Option<u32>,
    value: BindValue<'a>,
}

/// Resolve a DOM `bind:` directive into its attribute-entry pieces
/// (upstream `Binding.ts`, the `preserveBind` name). `None` when there
/// is nothing to emit: an empty expression, or a quoted value that is
/// not a single `{expr}`.
///
/// The key is the source text from the directive start up to its `=`
/// (so whitespace before the `=` stays part of the key, as upstream's
/// diagnostic message shows it). A diagnostic on the key reports at
/// the directive's start, where upstream maps the key's opening quote.
fn dom_bind_attribute_parts<'a>(
    source: &'a str,
    d: &svn_parser::Directive,
) -> Option<DomBindAttribute<'a>> {
    let name = d.name.as_str();
    let expression_range = match &d.value {
        Some(svn_parser::DirectiveValue::Expression {
            expression_range, ..
        }) => *expression_range,
        // `bind:NAME="{expr}"` — the quoted form of the same binding.
        Some(svn_parser::DirectiveValue::Quoted(v)) => match v.parts.as_slice() {
            [
                svn_parser::AttrValuePart::Expression {
                    expression_range, ..
                },
            ] => *expression_range,
            _ => return None,
        },
        // Shorthand `bind:NAME` reads the same-named local.
        None => {
            let start = d.range.start + 5;
            let end = start + name.len() as u32;
            let key_text = source.get(d.range.start as usize..end as usize)?;
            return Some(DomBindAttribute {
                key_text,
                key_anchor: d.range.start,
                key_equals: None,
                value: BindValue::Expr {
                    text: &key_text[5..],
                    range: svn_core::Range::new(start, end),
                },
            });
        }
        Some(svn_parser::DirectiveValue::BindPair {
            getter_range,
            setter_range,
            ..
        }) => {
            let head = source.get(d.range.start as usize..getter_range.start as usize)?;
            let eq = head.rfind('=')?;
            return Some(DomBindAttribute {
                key_text: &head[..eq],
                key_anchor: d.range.start,
                key_equals: Some(d.range.start + eq as u32),
                value: BindValue::GetSet {
                    getter: source.get(getter_range.start as usize..getter_range.end as usize)?,
                    getter_range: *getter_range,
                    setter: source.get(setter_range.start as usize..setter_range.end as usize)?,
                    setter_range: *setter_range,
                },
            });
        }
    };
    let expr = source.get(expression_range.start as usize..expression_range.end as usize)?;
    let text = expr.trim();
    if text.is_empty() {
        return None;
    }
    let leading_ws = (expr.len() - expr.trim_start().len()) as u32;
    let start = expression_range.start + leading_ws;
    let head = source.get(d.range.start as usize..expression_range.start as usize)?;
    let eq = head.rfind('=')?;
    Some(DomBindAttribute {
        key_text: &head[..eq],
        key_anchor: d.range.start,
        key_equals: Some(d.range.start + eq as u32),
        value: BindValue::Expr {
            text,
            range: svn_core::Range::new(start, start + text.len() as u32),
        },
    })
}

/// Emit a `"bind:NAME": (EXPR),` entry into the open `createElement`
/// attribute literal.
fn emit_dom_bind_attribute(buf: &mut EmitBuffer, parts: DomBindAttribute<'_>, depth: usize) {
    buf.push_str(&"    ".repeat(depth));
    // Typings other than `svelteHTML` have no `bind:` keys: svelte2tsx
    // writes the attribute's own name (`Binding.ts`, `preserveBind`
    // off).
    let other_typings = crate::util::typings_namespace() != "svelteHTML";
    match parts.key_equals {
        _ if other_typings => {
            let name = parts
                .key_text
                .strip_prefix("bind:")
                .unwrap_or(parts.key_text);
            let start = parts.key_anchor + (parts.key_text.len() - name.len()) as u32;
            let name = name.trim_end();
            buf.append_with_source(name, svn_core::Range::new(start, start + name.len() as u32));
        }
        // svelte2tsx inserts the opening quote, copies the name, and
        // writes the closing quote over the `=`. A diagnostic on the
        // key therefore runs between wherever the opening quote landed
        // and the `=`. A span map (the content mapper) has no segment
        // for either quote, so there it covers the name alone, as below.
        Some(equals) if !crate::util::content_mapper_mode() => {
            buf.append_with_source(
                "\"",
                svn_core::Range::new(parts.key_anchor, parts.key_anchor + 1),
            );
            buf.append_with_source(
                &format!("{}\"", parts.key_text),
                svn_core::Range::new(equals - parts.key_text.len() as u32, equals + 1),
            );
        }
        // The quoted key: with a span map (the content mapper)
        // svelte2tsx maps it to the name, `bind:NAME`.
        _ => buf.append_with_source(
            &format!("\"{}\"", parts.key_text),
            svn_core::Range::new(
                parts.key_anchor,
                if crate::util::content_mapper_mode() {
                    parts.key_anchor + parts.key_text.len() as u32
                } else {
                    parts.key_anchor + 1
                },
            ),
        ),
    }
    buf.push_str(": (");
    match parts.value {
        BindValue::Expr { text, range } => buf.append_with_source(text, range),
        BindValue::GetSet {
            getter,
            getter_range,
            setter,
            setter_range,
        } => {
            buf.push_str("__svn_get_set_binding(");
            buf.append_with_source(getter, getter_range);
            buf.push_str(", ");
            buf.append_with_source(setter, setter_range);
            buf.push_str(")");
        }
    }
    buf.push_str("),\n");
}

/// Maps a pending line break (see [`map_line_break_after_separator`])
/// once an attribute has been written after it.
fn settle_line_break(buf: &mut EmitBuffer, line_break: &mut Option<u32>) {
    if let Some(at) = *line_break
        && buf.len() > at as usize + 1
    {
        map_line_break_after_separator(buf, at, None);
        *line_break = None;
    }
}

/// Maps the line break at `at`, which ends an attribute whose comma
/// sequence value wrote its own separator, to where the next attribute
/// starts in the source.
///
/// svelte2tsx writes the next attribute right after that separator, and
/// the bare sequence leaves TypeScript's `':' expected` on it, so the
/// error's range ends at the next attribute's first character: the
/// source text that attribute's own text starts with (its name, or a
/// spread's `...`), or `next` when given. Text it starts with that has
/// no source of its own (a `data-` attribute's wrapper call) leaves the
/// line break unmapped, and the range ends at the separator, as
/// svelte2tsx's ends there too.
fn map_line_break_after_separator(buf: &mut EmitBuffer, at: u32, next: Option<u32>) {
    let next = next.or_else(|| {
        let after = buf.as_str().get(at as usize + 1..)?;
        let first = at + 1 + (after.len() - after.trim_start().len()) as u32;
        buf.token_map()
            .iter()
            .find(|t| t.overlay_byte_start == first && t.overlay_byte_end > first)
            .map(|t| t.source_byte_start)
    });
    if let Some(source_start) = next {
        buf.push_token_map(crate::TokenMapEntry {
            overlay_byte_start: at,
            overlay_byte_end: at + 1,
            source_byte_start: source_start,
            source_byte_end: source_start + 1,
            sourcemap_only: false,
        });
    }
}

/// Emit a `"on:NAME": handler` entry into the open `createElement`
/// attribute literal for a Svelte-4 `on:event={…}` directive on a
/// DOM element. Mirrors upstream `EventHandler.ts:24-32`.
///
/// - `on:click={fn}` → `"on:click": (fn),`
/// - `on:click` (event bubbling, no expression) → `"on:click": undefined,`
/// - Modifier suffixes (`on:click|once|preventDefault`) are stripped
///   at the parser level — `d.name` already excludes them.
fn emit_dom_event_handler(
    buf: &mut EmitBuffer,
    source: &str,
    d: &svn_parser::Directive,
    depth: usize,
) {
    let indent = "    ".repeat(depth);
    buf.push_str(&indent);
    let name = d.name.as_str();
    // The name range starts after the `on:` prefix in the source.
    // d.range covers the whole `on:click[|...][={expr}]` span; the
    // identifier we want to map for source-map purposes is just the
    // event name itself, which sits at `range.start + 3` (length of
    // "on:") for `len(name)` bytes.
    let name_start = d.range.start + 3;
    let name_end = name_start + name.len() as u32;
    buf.append_with_source(
        &format!("\"on:{name}\""),
        svn_core::Range::new(name_start, name_end),
    );
    buf.push_str(": ");
    match &d.value {
        Some(svn_parser::DirectiveValue::Expression {
            expression_range, ..
        }) => {
            let Some(expr) =
                source.get(expression_range.start as usize..expression_range.end as usize)
            else {
                buf.push_str("undefined,\n");
                return;
            };
            let trimmed = expr.trim();
            if trimmed.is_empty() {
                buf.push_str("undefined,\n");
                return;
            }
            let leading_ws = (expr.len() - expr.trim_start().len()) as u32;
            let start = expression_range.start + leading_ws;
            let end = start + trimmed.len() as u32;
            buf.push_str("(");
            buf.append_with_source(trimmed, svn_core::Range::new(start, end));
            let _ = writeln!(buf, "),");
        }
        _ => {
            // Bare `on:click` (event bubbling) or quoted form: no real
            // expression to type-check; emit `undefined` so the prop
            // key still references a valid value.
            buf.push_str("undefined,\n");
        }
    }
}

/// Post-createElement directive checks for `class:`, `style:`,
/// `animate:`, `transition:` / `in:` / `out:` attributes. Emit each
/// directive's check as a bare statement inside the element's scoped
/// block. Per-directive-kind emit lives in [`crate::nodes::class`],
/// [`crate::nodes::style_directive`], [`crate::nodes::animation`],
/// and [`crate::nodes::transition`].
///
/// `tag_name` threads through to animation/transition handlers — they
/// emit `__svn_map_element_tag('TAG')` so the directive function gets
/// a typed `HTMLElementTagNameMap[TAG]` first argument (ties the
/// directive's element-type generic to the host tag).
pub(crate) fn emit_dom_directive_checks(
    buf: &mut EmitBuffer,
    source: &str,
    tag_name: &str,
    attributes: &[svn_parser::Attribute],
    depth: usize,
) {
    let indent = "    ".repeat(depth);
    for (index, attr) in attributes.iter().enumerate() {
        let svn_parser::Attribute::Directive(d) = attr else {
            continue;
        };
        match d.kind {
            svn_parser::DirectiveKind::Class => emit_class_directive(buf, source, d, &indent),
            svn_parser::DirectiveKind::Style => emit_style_directive(buf, source, d, &indent),
            svn_parser::DirectiveKind::Animate
            | svn_parser::DirectiveKind::Transition
            | svn_parser::DirectiveKind::In
            | svn_parser::DirectiveKind::Out => {
                let comments = svn_analyze::comment_thread(attributes, index, source);
                crate::nodes::comment::write_leading_comments(buf, source, &comments);
                if d.kind == svn_parser::DirectiveKind::Animate {
                    emit_animation_directive(buf, source, d, &indent, tag_name);
                } else {
                    emit_transition_directive(buf, source, d, &indent, tag_name);
                }
                crate::nodes::comment::write_trailing_comments(buf, source, &comments);
            }
            _ => {}
        }
    }
}

/// A directive svelte2tsx writes as a statement of its own, outside the
/// element's attributes object, taking the comments written around it
/// along: `use:`, `animate:`, `transition:`, `in:` and `out:`.
pub(crate) fn directive_takes_its_comments(attr: &svn_parser::Attribute) -> bool {
    matches!(
        attr,
        svn_parser::Attribute::Directive(d) if matches!(
            d.kind,
            svn_parser::DirectiveKind::Use
                | svn_parser::DirectiveKind::Animate
                | svn_parser::DirectiveKind::Transition
                | svn_parser::DirectiveKind::In
                | svn_parser::DirectiveKind::Out
        )
    )
}

/// Where the in-tag comments start that are written with such a
/// directive's statement, and so not in the attributes object.
fn comments_moved_with_directives(attributes: &[svn_parser::Attribute], source: &str) -> Vec<u32> {
    if !attributes
        .iter()
        .any(|a| matches!(a, svn_parser::Attribute::Comment(_)))
    {
        return Vec::new();
    }
    let mut moved = Vec::new();
    for (index, attr) in attributes.iter().enumerate() {
        if directive_takes_its_comments(attr) {
            let thread = svn_analyze::comment_thread(attributes, index, source);
            moved.extend(
                thread
                    .leading
                    .iter()
                    .chain(&thread.trailing)
                    .map(|c| c.range.start),
            );
        }
    }
    moved
}

/// Close the scoped block opened by `emit_dom_element_open`.
pub(crate) fn emit_dom_element_close(buf: &mut EmitBuffer, depth: usize) {
    let indent = "    ".repeat(depth);
    let _ = writeln!(buf, "{indent}}}");
}

/// Open a `svelteHTML.createElement` scoped block for a
/// `<svelte:*>` element. Dispatches on `SvelteElementKind`:
///   - Body/Head/Window/Document/Options/Fragment: literal
///     `"svelte:<name>"` tag string. IntrinsicElements in our
///     shim has these as named keys.
///   - Element: `<svelte:element this={expr}>` — pass the `this`
///     expression verbatim as the first createElement arg so TS
///     checks the tag against IntrinsicElements keys.
///   - SelfRef/Component/missing-this: skip the createElement scope
///     (not DOM elements). Open a bare `{ }` block so child emit
///     still scopes locals correctly.
///   - Boundary: never reaches this fn — the caller diverts
///     `<svelte:boundary>` to a snippet-prop-aware path.
pub(crate) fn emit_svelte_element_open(
    buf: &mut EmitBuffer,
    source: &str,
    s: &svn_parser::SvelteElement,
    depth: usize,
    action_indices: &std::ops::Range<usize>,
) {
    use svn_parser::SvelteElementKind::*;
    let indent = "    ".repeat(depth);
    match s.kind {
        Body | Head | Window | Document | Options | Fragment => {
            // `<svelte:body|head|window|document|options|fragment>` join
            // the createElement group: literal `"svelte:<name>"` tag
            // string so their directive/prop signatures type-check
            // against svelte/elements' IntrinsicElements keys.
            let tag = format!("svelte:{}", s.kind.as_str());
            emit_dom_element_open(
                buf,
                source,
                s.range.start,
                &tag,
                true,
                &s.attributes,
                depth,
                action_indices,
            );
        }
        Boundary => {
            // Unreachable: callers divert `<svelte:boundary>` to
            // emit_dom_element_open_with_snippet_props before reaching
            // here so the failed/pending snippets type against the
            // createElement prop signature (see emit_svelte_element_node).
            debug_assert!(
                false,
                "Boundary should be handled by the caller's inline path"
            );
            let _ = writeln!(buf, "{indent}{{");
        }
        Element => {
            // The tag is `this`: an expression, a static string, or — when
            // missing — the empty string, as `Element.ts` writes it.
            let tag = s.attributes.iter().find_map(|a| match a {
                svn_parser::Attribute::Expression(e) if e.name.as_str() == "this" => source
                    .get(e.expression_range.start as usize..e.expression_range.end as usize)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|expr| format!("({expr})")),
                svn_parser::Attribute::Plain(p) if p.name.as_str() == "this" => {
                    let text = match p.value.as_ref().map(|v| v.parts.as_slice()) {
                        Some([svn_parser::AttrValuePart::Text { range }]) => range.slice(source),
                        _ => "",
                    };
                    Some(format!(
                        "\"{}\"",
                        text.replace('\\', "\\\\").replace('"', "\\\"")
                    ))
                }
                _ => None,
            });
            emit_dom_element_open(
                buf,
                source,
                s.range.start,
                tag.as_deref().unwrap_or("\"\""),
                false,
                &s.attributes,
                depth,
                action_indices,
            );
        }
        SelfRef | Component => {
            // Not a DOM element — bare scope for children. Reached only
            // when analyze recorded no component instantiation for this
            // node (the caller routes recorded ones through
            // `emit_component_call`); props go un-checked here and only
            // the child template type-checks.
            let _ = writeln!(buf, "{indent}{{");
        }
    }
}

/// Map a static HTML/SVG tag name to a `HTMLElementTagNameMap['tag']`
/// / `SVGElementTagNameMap['tag']` indexed-access type. Dynamic
/// tags (empty string) fall back to `HTMLElement`. Unknown tag
/// names that aren't in either map would resolve through these
/// indexed accesses to `any` — acceptable, just means the check
/// stays lax for custom elements.
pub(crate) fn element_type_annotation(tag_name: &str) -> String {
    if tag_name.is_empty() {
        return "HTMLElement".to_string();
    }
    format!("HTMLElementTagNameMap['{tag_name}']")
}

/// Write a `let:NAME[={EXPR}]` directive as the attribute
/// `"let:NAME": EXPR` (or `true`), keyed at the directive's start.
fn emit_let_attribute(
    buf: &mut EmitBuffer,
    source: &str,
    d: &svn_parser::Directive,
    depth: usize,
    should_lowercase: bool,
) {
    let name = format!("let:{}", d.name);
    match &d.value {
        Some(svn_parser::DirectiveValue::Expression {
            expression_range, ..
        }) => {
            let attr = svn_parser::ExpressionAttr {
                name: name.as_str().into(),
                expression_range: *expression_range,
                range: d.range,
            };
            emit_expression(buf, source, &attr, depth, should_lowercase);
        }
        _ => {
            let key = if should_lowercase {
                name.to_lowercase()
            } else {
                name.clone()
            };
            buf.push_str(&"    ".repeat(depth));
            crate::nodes::attribute::write_attribute_key(
                buf,
                &key,
                svn_core::Range::new(d.range.start, d.range.start + name.len() as u32),
                false,
            );
            buf.push_str(" true,\n");
        }
    }
}

/// Emit a `__svn_create_slot("NAME", { prop1: <expr>, ... });` check
/// for a `<slot>` element. The companion declaration `const
/// __svn_create_slot = __svn_create_create_slot<$$Slots>();` lives at
/// the top of the template-check fn body.
///
/// Source-mapping anchors:
/// - The slot-name literal `"NAME"` carries a TokenMap entry covering
///   the `name="…"` attribute value range (or the `<slot` token range
///   when the name is implicit `default`). TS2345 fires here when
///   `NAME` isn't in `keyof $$Slots`, matching upstream LS's
///   diagnostic position.
/// - Each attr's KEY position covers the source attr name (TS2353
///   excess-prop fires here).
/// - Each attr's VALUE expression carries its source expression range
///   (TS2322 type-mismatch fires here).
///
/// Mirrors upstream svelte2tsx's
/// `htmlxtojsx_v2/nodes/Element.ts` (`getStartTransformation`,
/// `case 'slot'`, building `__sveltets_createSlot(...)`).
fn emit_slot_check(buf: &mut EmitBuffer, source: &str, e: &svn_parser::Element, depth: usize) {
    use svn_parser::Attribute;
    let inner = "    ".repeat(depth + 1);
    let outer = "    ".repeat(depth);
    let _ = writeln!(buf, "{outer}{{");
    // The helper name maps to the `<` of `<slot`, as upstream's moved
    // start tag does: a root snippet hoisted to module scope cannot see
    // the helper declared in the render function (TS2304 there).
    buf.push_str(&inner);
    buf.append_with_source(
        "__svn_create_slot",
        svn_core::Range::new(e.range.start, e.range.start + 1),
    );
    buf.push('(');
    // Slot name: `name="X"` plain attr if present, else literal
    // `"default"`. Source range maps to the `name` attribute's full
    // span when present, or the `<slot` token's `slot` identifier
    // otherwise.
    // svelte2tsx takes the first value chunk of the first attribute
    // called `name` and writes its source text in quotes: a text chunk
    // without its quotes, a `{…}` chunk with its braces, a `{name}`
    // shorthand as the bare name. An empty `name=""` writes nothing,
    // leaving an argument-less call that tsgo rejects at the `<slot`.
    let name_attr = e.attributes.iter().find(|a| match a {
        Attribute::Plain(p) => p.name.as_str() == "name",
        Attribute::Expression(x) => x.name.as_str() == "name",
        Attribute::Shorthand(x) => x.name.as_str() == "name",
        Attribute::Directive(d) => d.name.as_str() == "name",
        Attribute::Spread(_) | Attribute::Attach(_) | Attribute::Comment(_) => false,
    });
    let name_chunk: Option<svn_core::Range> = match name_attr {
        None => None,
        Some(Attribute::Plain(p)) => match p.value.as_ref().and_then(|v| v.parts.first()) {
            Some(svn_parser::AttrValuePart::Text { range }) => Some(*range),
            Some(svn_parser::AttrValuePart::Expression { range, .. }) => Some(*range),
            None if p.value.is_some() => Some(svn_core::Range::new(p.range.end, p.range.end)),
            None => Some(p.range),
        },
        Some(Attribute::Expression(x)) => {
            let open = source
                .get(x.range.start as usize..x.expression_range.start as usize)
                .and_then(|s| s.rfind('{'))
                .map_or(x.expression_range.start, |i| x.range.start + i as u32);
            Some(svn_core::Range::new(open, x.range.end))
        }
        Some(Attribute::Shorthand(x)) => {
            let inner = source
                .get(x.range.start as usize + 1..x.range.end as usize)
                .unwrap_or("");
            let start = x.range.start + 1 + (inner.len() - inner.trim_start().len()) as u32;
            Some(svn_core::Range::new(start, start + x.name.len() as u32))
        }
        Some(other) => Some(other.range()),
    };
    match name_chunk {
        Some(range) if range.start == range.end => {
            buf.append_with_source(
                ", { ",
                svn_core::Range::new(e.range.start, e.range.start + 1),
            );
        }
        Some(range) => {
            let name = range.slice(source);
            let literal = format!("\"{}\"", name.replace('"', "\\\""));
            buf.append_with_source(&literal, range);
            buf.push_str(", { ");
        }
        None => {
            // `<slot>` with no `name=` attr — implicit `"default"` slot.
            // Anchor on the `<slot` token (5 bytes from `e.range.start +
            // 1`) so any TS2345 from a missing `default` key in $$Slots
            // reverse-maps onto the user's `<slot>` site.
            let name_start = e.range.start.saturating_add(1);
            let name_end = name_start.saturating_add(4); // "slot"
            buf.append_with_source("\"default\"", svn_core::Range::new(name_start, name_end));
            buf.push_str(", { ");
        }
    }
    // Slot props: every attr that isn't `name=`, emitted as
    // `"propName": (expr)` with the propName carrying the source
    // attr-name range and the expression carrying its source range.
    let mut first = true;
    for a in &e.attributes {
        match a {
            Attribute::Plain(p) if p.name.as_str() == "name" => continue,
            Attribute::Expression(x) if x.name.as_str() == "name" => continue,
            Attribute::Shorthand(x) if x.name.as_str() == "name" => continue,
            Attribute::Plain(p) => {
                // Value goes through the shared plain-attr value
                // transform (same one element/component attribute
                // entries use): text becomes a backtick template
                // literal (newline-safe), and `{expr}` interpolations
                // become `${expr}` holes with token-map anchors so a
                // diagnostic inside the expression maps back to the
                // .svelte source. Splicing the raw quoted source here
                // instead would break the overlay on multi-line values
                // and swallow interpolations into the string literal.
                // Upstream `Attribute.ts` routes slot-prop attrs
                // through the same value handling, skipping only
                // `name=`.
                if let Some(v) = &p.value
                    && crate::nodes::attribute::plain_value_is_dropped(source, v)
                {
                    continue;
                }
                if !first {
                    buf.push_str(", ");
                }
                first = false;
                emit_slot_prop_key(buf, p.name.as_str(), p.range);
                buf.push_str(": ");
                if let Some(v) = &p.value {
                    crate::nodes::attribute::emit_plain_value(buf, source, v);
                } else {
                    buf.push_str("true");
                }
            }
            Attribute::Expression(ea) => {
                if !first {
                    buf.push_str(", ");
                }
                first = false;
                emit_slot_prop_key(buf, ea.name.as_str(), ea.range);
                buf.push_str(": (");
                let expr = source
                    .get(ea.expression_range.start as usize..ea.expression_range.end as usize)
                    .unwrap_or("");
                buf.append_with_source(expr, ea.expression_range);
                buf.push_str(")");
            }
            Attribute::Shorthand(s) => {
                if !first {
                    buf.push_str(", ");
                }
                first = false;
                let inner_text = source
                    .get(s.range.start as usize + 1..s.range.end as usize)
                    .unwrap_or("");
                let leading_ws = (inner_text.len() - inner_text.trim_start().len()) as u32;
                let name_start = s.range.start + 1 + leading_ws;
                let name_end = name_start + s.name.len() as u32;
                // Written as a shorthand property, as svelte2tsx writes
                // it, so a name with no value in scope is TS18004.
                let name_range = svn_core::Range::new(name_start, name_end);
                buf.append_with_source(s.name.as_str(), name_range);
            }
            Attribute::Spread(sp) => {
                if !first {
                    buf.push_str(", ");
                }
                first = false;
                buf.push_str("...(");
                let expr = source
                    .get(sp.expression_range.start as usize..sp.expression_range.end as usize)
                    .unwrap_or("");
                buf.append_with_source(expr, sp.expression_range);
                buf.push_str(")");
            }
            // svelte2tsx adds an attachment to the slot element's
            // attributes like any other (`handleAttachTag`).
            Attribute::Attach(a) => {
                let Some(expr) = crate::nodes::attach_tag::expression_range(source, a) else {
                    continue;
                };
                if !first {
                    buf.push_str(", ");
                }
                first = false;
                crate::nodes::attach_tag::emit_attach_entry(buf, source, expr);
            }
            Attribute::Comment(_) => {}
            Attribute::Directive(_) => {
                // Directives on `<slot>` (e.g. `let:`) are not slot
                // props — they bind names from the parent's scope.
                // Skip from the type-check object.
            }
        }
    }
    buf.push_str(" });\n");
    let _ = writeln!(buf, "{outer}}}");
}

/// Write a slot-prop key. Quotes the name when it isn't a simple JS
/// identifier (e.g. CSS custom properties) and attaches a TokenMap
/// entry so TS2353 excess-prop diagnostics reverse-map to the source
/// attr-name span.
fn emit_slot_prop_key(buf: &mut EmitBuffer, name: &str, range: svn_core::Range) {
    let is_simple = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if is_simple {
        buf.append_with_source(name, range);
    } else {
        let quoted = format!("\"{}\"", name.replace('"', "\\\""));
        buf.append_with_source(&quoted, range);
    }
}
