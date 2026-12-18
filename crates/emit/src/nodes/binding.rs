//! `bind:NAME={EXPR}` binding-directive emission for DOM elements.
//!
//! Mirrors upstream svelte2tsx's
//! `language-tools/packages/svelte2tsx/src/htmlxtojsx_v2/nodes/Binding.ts`.
//!
//! Component bindings (`bind:VALUE` on `<Comp>` instantiations) are
//! emitted via the prop-shape writer in [`crate::nodes::inline_component`]
//! — they thread through the component-call's props literal and the
//! post-`new` widen trailers, not as standalone bind checks.

use std::fmt::Write;

use crate::emit_buffer::EmitBuffer;
use crate::emit_is_ts;
use crate::nodes::element::element_type_annotation;

/// A `bind:` name upstream turns into a `"bind:NAME": EXPR` attribute
/// of the element (Binding.ts, "other bindings which are transformed
/// to normal attributes"): everything but `this`, `group`, the
/// element-native one-way names and the not-on-element one-way names.
/// `bind:value`, `bind:checked` and `bind:files` are among them — the
/// element's attribute type (`svelte/elements`) is what checks their
/// value.
fn is_untyped_binding(name: &str) -> bool {
    !matches!(name, "this" | "group") && svn_analyze::dom_binding::type_for(name).is_none()
}

/// A DOM `bind:` directive upstream writes into the element's attribute
/// literal as `"bind:NAME": …`: an untyped name (above), or any get/set
/// pair (`bind:NAME={get, set}`) but `bind:this`. A get/set binding never
/// reaches Binding.ts's `group` and one-way branches, which only handle a
/// plain expression, so `bind:clientWidth={null, set}` is the attribute
/// `"bind:clientWidth": __sveltets_2_get_set_binding(null, set)` and the
/// element's attribute type checks the setter.
pub(crate) fn is_attribute_binding(d: &svn_parser::Directive) -> bool {
    let name = d.name.as_str();
    is_untyped_binding(name)
        || (name != "this" && matches!(d.value, Some(svn_parser::DirectiveValue::BindPair { .. })))
}

/// Emit a type-check line per `bind:NAME` directive on a DOM element.
///
/// Shape: `{indent}EXPR = null as TYPE;` (the cast ignore-marked) — direct assignment
/// (NOT wrapped in a never-called lambda).
///
/// For upstream's ONE-WAY bindings (`bind:this`, `clientWidth`,
/// `naturalHeight`, the ResizeObserver/media-list family) this matches
/// upstream svelte2tsx's `appendOneWayBinding` direct form
/// (`Binding.ts:86-136`), which checks TYPE assignable to EXPR.
///
/// For TWO-WAY bindings (`bind:value`, `bind:checked`, `bind:files`)
/// this is a DELIBERATE deviation: upstream emits a widening lambda
/// `() => EXPR = __sveltets_2_any(null);` (`Binding.ts:139-146`) that
/// does NOT check the value, and runs the real check in the opposite
/// direction via `addAttribute` (binding value assignable to the
/// attribute type). Our direct form additionally narrows EXPR's flow
/// type for subsequent uses — e.g. `let x = $state<number>()`
/// (`number | undefined`) flows as `number` after `bind:clientWidth`
/// at a later `<Child {x}/>` site. An earlier lambda wrapper on our
/// side isolated the assignment from narrowing, producing spurious
/// "possibly undefined" errors.
///
/// Supports all DOM bind: variants under one loop:
///   - `bind:this` — TYPE = `HTMLElementTagNameMap['tag']` (or
///     `HTMLElement` for the dynamic `<svelte:element>` escape hatch
///     when `tag_name == ""`). Member expressions
///     (`bind:this={refs.input}`) and bare identifiers both work;
///     the assignment is verbatim from source.
///   - `bind:value` / `bind:checked` / `bind:files` and every other
///     name upstream turns into an attribute — emitted as
///     `"bind:NAME": EXPR` in the element's attribute literal
///     (`element.rs`); here they only get the widening lambda.
///   - One-way bindings (`bind:clientWidth`, `bind:naturalHeight`,
///     `bind:contentRect`, …) — TYPE from
///     `svn_analyze::dom_binding::type_for(name)`;
///     unknown names are skipped.
///
/// EXPR resolution:
///   - `bind:NAME={expr}` → trimmed EXPR with a source range that
///     exactly covers the trimmed slice; `append_with_source` pushes
///     a TokenMapEntry so diagnostics land at the source position.
///   - `bind:NAME` (shorthand, NAME ≠ `this`) → uses NAME as the
///     target; no source range since there's no user expression to
///     map back to.
///   - `bind:this` without an `={EXPR}` value is not valid Svelte
///     shorthand; skipped.
pub(crate) fn emit_element_bind_checks_inline(
    buf: &mut EmitBuffer,
    source: &str,
    tag_name: &str,
    attributes: &[svn_parser::Attribute],
    depth: usize,
) {
    let indent = "    ".repeat(depth);
    for attr in attributes {
        let svn_parser::Attribute::Directive(directive) = attr else {
            continue;
        };
        if directive.kind != svn_parser::DirectiveKind::Bind {
            continue;
        }
        let name = directive.name.as_str();
        // `bind:group` on `<input>` — upstream Binding.ts:99-109 emits a
        // widening reassignment `EXPR = __sveltets_2_any(null);`. It (a)
        // references the bound variable (so `bind:group={typo}` fires
        // TS2304) and (b) resets flow-narrowing of a single-write
        // variable. `type_for("group")` is None, so this must run BEFORE
        // the type dispatch below or the directive is dropped. The LHS is
        // source-mapped so TS2304 lands on the user's expression; the RHS
        // is `any` so no spurious TS2322. `$store`-valued targets work
        // because the `let $store` subscribe decl is emitted at render-fn
        // scope (lib.rs:1243), dominating this bind site.
        if name == "group" && tag_name == "input" {
            let (expr_text, expr_range): (std::borrow::Cow<'_, str>, Option<svn_core::Range>) =
                match &directive.value {
                    Some(svn_parser::DirectiveValue::Expression {
                        expression_range, ..
                    }) => {
                        let Some(slice) = source
                            .get(expression_range.start as usize..expression_range.end as usize)
                        else {
                            continue;
                        };
                        let trimmed = slice.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let leading_ws = (slice.len() - slice.trim_start().len()) as u32;
                        let start = expression_range.start + leading_ws;
                        let end = start + trimmed.len() as u32;
                        (
                            std::borrow::Cow::Borrowed(trimmed),
                            Some(svn_core::Range::new(start, end)),
                        )
                    }
                    // Shorthand `bind:group` == `bind:group={group}`.
                    None => (std::borrow::Cow::Borrowed(directive.name.as_str()), None),
                    // get/set form: upstream handles group only in the
                    // non-get-set branch — drop (matches prior behaviour).
                    _ => continue,
                };
            buf.push_str(&indent);
            let split = BindTarget::new(&expr_text, expr_range);
            split.write_head(buf);
            buf.push_str(" = __svn_any(null)");
            split.write_tail(buf);
            buf.push_str(";\n");
            continue;
        }
        // `None` for a binding with no known target type (`bind:innerWidth`
        // on `<svelte:window>`, `bind:value` on an element that has none):
        // upstream still emits its widening reassignment for those.
        // `bind:this` on an element that doesn't support it is an
        // attribute, written with the element's other attributes.
        if name == "this" && tag_name.starts_with("svelte:") {
            continue;
        }
        let ty: Option<String> = if name == "this" {
            Some(element_type_annotation(tag_name))
        } else {
            svn_analyze::dom_binding::type_for(name).map(str::to_string)
        };
        let (expr_text, expr_source_range): (std::borrow::Cow<'_, str>, Option<svn_core::Range>) =
            match &directive.value {
                Some(svn_parser::DirectiveValue::Expression {
                    expression_range, ..
                }) => {
                    let Some(slice) =
                        source.get(expression_range.start as usize..expression_range.end as usize)
                    else {
                        continue;
                    };
                    let trimmed = slice.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let leading_ws = (slice.len() - slice.trim_start().len()) as u32;
                    let start = expression_range.start + leading_ws;
                    let end = start + trimmed.len() as u32;
                    (
                        std::borrow::Cow::Borrowed(trimmed),
                        Some(svn_core::Range::new(start, end)),
                    )
                }
                None => {
                    // `bind:this` has no shorthand form — always
                    // carries `={EXPR}`. Skip when missing.
                    if name == "this" {
                        continue;
                    }
                    (std::borrow::Cow::Borrowed(directive.name.as_str()), None)
                }
                // Svelte 5 `bind:this={get, set}` on DOM: mirror
                // upstream's direct `(set)($$_element)` call. The
                // setter's parameter is checked by assignability — it
                // accepts the element type or any supertype. The getter
                // is ignored. Every other get/set pair is an attribute
                // of the element (`is_attribute_binding`), written with
                // its other attributes, so nothing is emitted here.
                Some(svn_parser::DirectiveValue::BindPair { setter_range, .. }) => {
                    if name != "this" {
                        continue;
                    }
                    let Some(ty) = &ty else {
                        continue;
                    };
                    let setter = &source[setter_range.start as usize..setter_range.end as usize];
                    buf.push_str(&indent);
                    buf.push_str("(");
                    buf.append_with_source(setter, *setter_range);
                    // `as` is TypeScript syntax: a JavaScript overlay
                    // casts with a JSDoc comment instead.
                    if emit_is_ts() {
                        let _ = writeln!(buf, ")(null as any as {ty});");
                    } else {
                        let _ = writeln!(
                            buf,
                            ")(/** @type {{{ty}}} */ (/** @type {{any}} */ (null)));"
                        );
                    }
                    continue;
                }
                _ => continue,
            };
        if expr_text.is_empty() {
            continue;
        }
        // No target type to check against: emit only upstream's
        // never-called widening reassignment (Binding.ts:139-145). It
        // references the bound variable, so a typo fires TS2304, and it
        // counts as an assignment, so an uninitialised `let` read
        // elsewhere in a closure doesn't fire TS2454.
        let target = BindTarget::new(&expr_text, expr_source_range);
        let Some(ty) = ty else {
            buf.push_str(&indent);
            buf.push_str("/*svn:ignore_start*/void (() => { ");
            target.write_head(buf);
            buf.push_str(" = __svn_any(null); });/*svn:ignore_end*/\n");
            continue;
        };
        buf.push_str(&indent);
        target.write_head(buf);
        // For `<svelte:element this={tagExpr} bind:this={target}>`
        // narrow the RHS through `svelteHTML.createElement(tagExpr, {})` so
        // when `tagExpr` is a literal type (e.g. `'div'`), TS resolves the
        // return to `HTMLDivElement` instead of the loose `HTMLElement`
        // annotation. Mirrors upstream svelte2tsx's
        // `const $$_svelteelement0 = svelteHTML.createElement(tag, {…});
        // target = $$_svelteelement0;` shape (Element.ts).
        let svelte_element_this_expr = (tag_name.is_empty() && name == "this")
            .then(|| svelte_element_tag_expr(attributes, source))
            .flatten();
        // Element-native one-way bindings (clientWidth, naturalWidth, …)
        // on a static tag resolve through the tag's createElement return,
        // mirroring upstream's `EXPR = element.NAME` (Binding.ts:112-115):
        // a binding on the wrong element (`bind:naturalWidth` on `<div>`)
        // fires TS2339, and unknown/custom tags fall back to `any` via
        // the createElement overload. Valid in both JS and TS overlays.
        if svn_analyze::dom_binding::is_element_native_oneway(name) && !tag_name.is_empty() {
            // Bind the element to a concrete-typed local first, then read
            // the property off it. A concrete local (vs an inline
            // `createElement(...).NAME`) stops TS's generic inference from
            // escaping to the `any`-tag overload, so a binding on the
            // WRONG element (`bind:naturalWidth` on `<div>`) fires TS2339
            // like upstream's `EXPR = element.NAME` (Binding.ts:112-115).
            // The property name is source-mapped to the `bind:NAME` span
            // (`bind:` is 5 bytes) so that TS2339 surfaces at the user's
            // directive rather than being dropped as unmapped synth code.
            // `EXPR` was already appended above; complete the assignment.
            let name_range = svn_core::Range::new(
                directive.range.start + 5,
                directive.range.start + 5 + name.len() as u32,
            );
            let _ = write!(
                buf,
                " = (() => {{ const __svn_el = {}.createElement(\"",
                crate::util::typings_namespace()
            );
            buf.push_str(tag_name);
            buf.push_str("\", {}); return __svn_el.");
            // svelte2tsx's span map leaves the property name unmapped, so
            // for the content mapper a problem with it is in virtual code.
            if crate::util::content_mapper_mode() {
                buf.push_str(name);
            } else {
                buf.append_with_source(name, name_range);
            }
            buf.push_str("; })()");
            target.write_tail(buf);
            buf.push_str(";\n");
            continue;
        }
        if name == "this" && !tag_name.is_empty() {
            // `el = $$_div` upstream: the element `createElement` returns,
            // an `SVGPathElement` for `<path>`, `any` for a custom tag.
            let _ = write!(
                buf,
                " = {}.createElement(\"{tag_name}\", {{}})",
                crate::util::typings_namespace()
            );
        } else if emit_is_ts() {
            if let Some((tag_expr, tag_range)) = &svelte_element_this_expr {
                let _ = write!(
                    buf,
                    " = {}.createElement(",
                    crate::util::typings_namespace()
                );
                buf.append_with_source(tag_expr, *tag_range);
                buf.push_str(", {})");
            } else {
                let _ = write!(buf, " = /*svn:ignore_start*/null as {ty}/*svn:ignore_end*/");
            }
        } else if let Some((tag_expr, tag_range)) = &svelte_element_this_expr {
            let _ = write!(
                buf,
                " = {}.createElement(",
                crate::util::typings_namespace()
            );
            buf.append_with_source(tag_expr, *tag_range);
            buf.push_str(", {})");
        } else {
            // JS overlay: `as T` is TS-only syntax. Use a JSDoc cast
            // on the RHS instead — `/** @type {T} */(null)` gives the
            // null literal type T, which assigns into the LHS (the
            // bound variable) and fires TS2322 when the LHS's declared
            // type can't accept T. The cast itself is ours, so upstream
            // marks it ignored (`Binding.ts`, one-way bindings not on the
            // element) and a complaint about the cast never reaches the
            // user; only the assignment to their variable can.
            let _ = write!(
                buf,
                " = /*svn:ignore_start*//** @type {{{ty}}} */ (null)/*svn:ignore_end*/"
            );
        }
        target.write_tail(buf);
        buf.push_str(";\n");
    }
}

/// A bind target split the way upstream's `getEnd` splits it: the
/// TypeScript wrappers (`x as T`, `x satisfies T`, `x!`) are not part of
/// the assignment target, so it writes `x = value as T;` rather than
/// assigning to a wrapper, which TypeScript rejects.
pub(crate) struct BindTarget<'a> {
    text: &'a str,
    range: Option<svn_core::Range>,
    head: (usize, usize),
    /// The wrappers after the target, when they are the rest of the
    /// text (no parentheses were taken off): written after the value.
    tail: bool,
}

impl<'a> BindTarget<'a> {
    pub(crate) fn new(text: &'a str, range: Option<svn_core::Range>) -> Self {
        let (start, end, tail) = bind_operand(text).unwrap_or((0, text.len(), true));
        Self {
            text,
            range,
            head: (start, end),
            tail,
        }
    }

    pub(crate) fn write_head(&self, buf: &mut EmitBuffer) {
        self.write_part(buf, self.head.0, self.head.1);
    }

    pub(crate) fn write_tail(&self, buf: &mut EmitBuffer) {
        if self.tail {
            self.write_part(buf, self.head.1, self.text.len());
        }
    }

    fn write_part(&self, buf: &mut EmitBuffer, from: usize, to: usize) {
        let part = &self.text[from..to];
        if part.is_empty() {
            return;
        }
        match self.range {
            Some(r) => buf.append_with_source(
                part,
                svn_core::Range::new(r.start + from as u32, r.start + to as u32),
            ),
            None => buf.push_str(part),
        }
    }
}

/// Where the assignment target inside `expr`'s outer parentheses and
/// TypeScript wrappers (`as`, `satisfies`, non-null) starts and ends,
/// and whether the text after it is the wrappers alone (`None` when
/// `expr` has neither). The compiler's parser keeps no parentheses, so
/// `(y as number)` binds `y` there; and svelte2tsx strips only the
/// outermost wrapper, which leaves `x as unknown = …` for
/// `x as unknown as T`: a syntax error that makes TypeScript skip
/// semantic checking for the whole program. Every layer goes here.
fn bind_operand(expr: &str) -> Option<(usize, usize, bool)> {
    use oxc_ast::ast::{Expression, Statement};
    use oxc_span::GetSpan;
    let wrapped = format!("({expr});");
    let alloc = oxc_allocator::Allocator::default();
    let parsed = svn_parser::parse_script_body(&alloc, &wrapped, svn_parser::ScriptLang::Ts);
    let Some(Statement::ExpressionStatement(stmt)) = parsed.program.body.first() else {
        return None;
    };
    let Expression::ParenthesizedExpression(paren) = &stmt.expression else {
        return None;
    };
    let mut operand = &paren.expression;
    let mut stripped = false;
    let mut parenthesized = false;
    loop {
        operand = match operand {
            Expression::ParenthesizedExpression(e) => {
                parenthesized = true;
                &e.expression
            }
            Expression::TSAsExpression(e) => &e.expression,
            Expression::TSSatisfiesExpression(e) => &e.expression,
            Expression::TSNonNullExpression(e) => &e.expression,
            _ if stripped => break,
            _ => return None,
        };
        stripped = true;
    }
    // `wrapped` starts with the `(` added above.
    let span = operand.span();
    Some((
        span.start as usize - 1,
        span.end as usize - 1,
        !parenthesized,
    ))
}

/// Extract the `this={EXPR}` expression text + source range from a
/// `<svelte:element>`'s attribute list. Used to narrow the
/// `bind:this={target}` RHS through `svelteHTML.createElement(EXPR,
/// {})` so a literal-typed `tag: 'div'` produces `HTMLDivElement`
/// (not the loose `HTMLElement` fallback).
fn svelte_element_tag_expr<'a>(
    attributes: &[svn_parser::Attribute],
    source: &'a str,
) -> Option<(std::borrow::Cow<'a, str>, svn_core::Range)> {
    for attr in attributes {
        let svn_parser::Attribute::Expression(e) = attr else {
            continue;
        };
        if e.name.as_str() != "this" {
            continue;
        }
        let slice =
            source.get(e.expression_range.start as usize..e.expression_range.end as usize)?;
        let trimmed = slice.trim();
        if trimmed.is_empty() {
            return None;
        }
        let leading_ws = (slice.len() - slice.trim_start().len()) as u32;
        let start = e.expression_range.start + leading_ws;
        let end = start + trimmed.len() as u32;
        return Some((
            std::borrow::Cow::Borrowed(trimmed),
            svn_core::Range::new(start, end),
        ));
    }
    None
}
