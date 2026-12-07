//! Port of the compiler's `css_unused_selector` pass
//! (`phases/2-analyze/css/css-warn.js`).

use svn_core::Range;

use super::ast::*;

/// Each unused selector, with its text, in the order the compiler warns.
pub(crate) fn unused(sheet: &StyleSheet, source: &str) -> Vec<(String, Range)> {
    let mut out = Vec::new();
    for node in &sheet.children {
        node_unused(node, source, &mut out);
    }
    out
}

fn node_unused(node: &Node, source: &str, out: &mut Vec<(String, Range)>) {
    match node {
        Node::Rule(rule) => {
            for complex in &rule.prelude.children {
                complex_unused(complex, None, source, out);
            }
            if !rule.is_global_block.get() {
                for child in &rule.block.children {
                    node_unused(child, source, out);
                }
            }
        }
        Node::Atrule(at) => {
            if !is_keyframes(&at.name)
                && let Some(block) = &at.block
            {
                for child in &block.children {
                    node_unused(child, source, out);
                }
            }
        }
        Node::Declaration(_) => {}
    }
}

/// `outer`: the complex selector whose `:is(...)` / `:where(...)` holds
/// this one; it is reported only when that one is used (no double
/// report for `.unused:is(.unused)`).
fn complex_unused(
    node: &ComplexSelector,
    outer: Option<&ComplexSelector>,
    source: &str,
    out: &mut Vec<(String, Range)>,
) {
    if !node.used.get() && outer.is_none_or(|o| o.used.get()) {
        let range = Range::new(node.start, node.end);
        out.push((range.slice(source).to_string(), range));
    }
    for relative in &node.children {
        for selector in &relative.selectors {
            if let SimpleKind::PseudoClass {
                name,
                args: Some(args),
            } = &selector.kind
                && (name == "is" || name == "where")
            {
                for complex in &args.children {
                    complex_unused(complex, Some(node), source, out);
                }
            }
        }
    }
}

/// `@keyframes`, with or without a browser prefix.
fn is_keyframes(name: &str) -> bool {
    let unprefixed = ["-webkit-", "-moz-", "-o-", "-ms-"]
        .iter()
        .find_map(|p| name.strip_prefix(p))
        .unwrap_or(name);
    unprefixed == "keyframes"
}
