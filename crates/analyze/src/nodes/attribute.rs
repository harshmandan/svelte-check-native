//! Attribute analyze pass — mirrors upstream
//! `htmlxtojsx_v2/nodes/Attribute.ts`. Also hosts the directive
//! dispatcher (`walk_attributes` / `walk_directive`) since
//! directives reach analyze through the attribute list and the
//! dispatcher's only job is to route each directive to the
//! per-node handler.

use svn_parser::{Attribute, Directive, DirectiveKind};

use crate::nodes::binding::handle_bind_directive;
use crate::walker::{Counters, TemplateSummary};

/// Per-walk context threaded through `walk_attributes` /
/// `walk_directive`. Currently a single-field source-text wrapper —
/// keeps the per-arm handlers' signatures uniform and leaves room
/// for additional contextual state without churning every handler.
pub(crate) struct WalkCtx<'src> {
    pub(crate) source: &'src str,
}

/// Iterate the attribute list, routing each `Directive` arm to
/// `walk_directive`. Plain attributes carry no analyze logic here.
pub(crate) fn walk_attributes(
    attrs: &[Attribute],
    summary: &mut TemplateSummary,
    counters: &mut Counters,
    ctx: &WalkCtx<'_>,
) {
    for attr in attrs {
        if let Attribute::Directive(d) = attr {
            walk_directive(d, summary, counters, ctx);
        }
    }
}

/// Per-kind dispatcher. Only `Bind` carries analyze logic here; the
/// other kinds are picked up elsewhere (component-side `on:` collection
/// in `inline_component`, element-side `on:` bubbling in
/// `event_handler`) or need nothing from this pass: a `use:` action is
/// type-checked by the call emit writes for it.
fn walk_directive(
    d: &Directive,
    summary: &mut TemplateSummary,
    counters: &mut Counters,
    ctx: &WalkCtx<'_>,
) {
    if d.kind == DirectiveKind::Bind {
        handle_bind_directive(d, summary, counters, ctx.source);
    }
}

/// Like [`literal_attr_value`], but also returns the value's source
/// range (without quotes).
pub fn literal_attr_value_range<'a>(
    attrs: &[Attribute],
    name: &str,
    source: &'a str,
) -> Option<(&'a str, svn_core::Range)> {
    for attr in attrs {
        let Attribute::Plain(p) = attr else {
            continue;
        };
        if p.name.as_str() != name {
            continue;
        }
        let value = p.value.as_ref()?;
        let [svn_parser::AttrValuePart::Text { range }] = value.parts.as_slice() else {
            return None;
        };
        return Some((range.slice(source), *range));
    }
    None
}

/// Return the literal string value of a plain attribute `name="LITERAL"`,
/// or None if the attribute is absent, quoted with an expression
/// interpolation, or bound via `name={expr}`. Used for context-aware
/// bind dispatch (`<input type="number" bind:value={...}>`).
pub fn literal_attr_value<'a>(attrs: &[Attribute], name: &str, source: &'a str) -> Option<&'a str> {
    for attr in attrs {
        let Attribute::Plain(p) = attr else {
            continue;
        };
        if p.name.as_str() != name {
            continue;
        }
        let value = p.value.as_ref()?;
        // Require a single text part — reject interpolated values like
        // `type="my-{x}"` where we can't statically resolve the type.
        let [svn_parser::AttrValuePart::Text { range }] = value.parts.as_slice() else {
            return None;
        };
        return Some(range.slice(source));
    }
    None
}
