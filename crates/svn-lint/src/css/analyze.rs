//! Port of the compiler's stylesheet analysis
//! (`phases/2-analyze/css/css-analyze.js` and the selector predicates
//! of `utils.js`): the `:global` / nesting placement errors, and the
//! selector metadata the pruning reads. What only code generation
//! reads (keyframe names, whether the component has global CSS) is
//! left out.

use svn_core::Range;

use super::Sheet;
use super::ast::*;
use crate::codes::Code;
use crate::messages as m;

/// An analysis error: the compiler throws the first.
pub(crate) type Error = (Code, String, Range);

type Result = std::result::Result<(), Error>;

fn fail(code: Code, message: String, start: u32, end: u32) -> Result {
    Err((code, message, Range::new(start, end)))
}

/// `is_global` of `utils.js`: `:global(...)` or `:global`, followed by
/// nothing that scopes it.
pub(crate) fn is_global(relative: &RelativeSelector) -> bool {
    let Some(first) = relative.selectors.first() else {
        return false;
    };
    match first.global() {
        Some(false) => true,
        Some(true) => relative
            .selectors
            .iter()
            .all(|s| is_unscoped_pseudo_class(s) || s.is_pseudo_element()),
        None => false,
    }
}

/// `is_outer_global` of `utils.js`: `:global(...)` or `:global`,
/// whatever pseudo-classes follow.
pub(crate) fn is_outer_global(relative: &RelativeSelector) -> bool {
    let Some(first) = relative.selectors.first() else {
        return false;
    };
    match first.global() {
        Some(false) => true,
        Some(true) => relative
            .selectors
            .iter()
            .all(|s| s.is_pseudo_class() || s.is_pseudo_element()),
        None => false,
    }
}

/// A pseudo-class that is not (or cannot be) scoped.
pub(crate) fn is_unscoped_pseudo_class(selector: &SimpleSelector) -> bool {
    let Some((name, args)) = selector.pseudo_class() else {
        return false;
    };
    let scoping = name == "has"
        || name == "is"
        || name == "where"
        || (name == "not"
            && args.is_some_and(|args| !args.children.iter().all(|c| c.children.len() == 1)));
    !scoping
        || match args {
            None => true,
            Some(args) => args
                .children
                .iter()
                .all(|c| c.children.iter().all(is_global)),
        }
}

/// `:global` without arguments.
fn is_global_block_selector(selector: &SimpleSelector) -> bool {
    selector.global() == Some(false)
}

/// Mark every complex selector in `selector`'s arguments as used, at
/// every depth.
fn mark_used_deep(selector: &SimpleSelector) {
    if let Some(args) = selector.args() {
        for complex in &args.children {
            complex.used.set(true);
            for relative in &complex.children {
                for s in &relative.selectors {
                    mark_used_deep(s);
                }
            }
        }
    }
}

/// Mark the complex selectors directly in `selector`'s arguments as
/// used.
fn mark_used_shallow(selector: &SimpleSelector) {
    if let Some(args) = selector.args() {
        for complex in &args.children {
            complex.used.set(true);
        }
    }
}

/// Run the analysis over the sheet.
pub(crate) fn analyze(sheet: &Sheet<'_>) -> Result {
    let mut a = Analyzer { sheet };
    for node in &sheet.sheet.children {
        a.node(node, None)?;
    }
    Ok(())
}

struct Analyzer<'a, 's> {
    sheet: &'a Sheet<'s>,
}

impl Analyzer<'_, '_> {
    fn node(&mut self, node: &Node, rule: Option<&Rule>) -> Result {
        match node {
            Node::Rule(r) => self.rule(r, rule),
            Node::Atrule(at) => {
                if let Some(block) = &at.block {
                    for child in &block.children {
                        self.node(child, rule)?;
                    }
                }
                Ok(())
            }
            Node::Declaration(_) => Ok(()),
        }
    }

    fn rule(&mut self, node: &Rule, parent: Option<&Rule>) -> Result {
        node.parent_rule.set(parent.map(|p| p.id));

        // `:global x, :global y` is allowed: preprocessors generate it
        // from `:global { x, y {...} }`.
        for complex in &node.prelude.children {
            let mut is_global_block = false;
            for (selector_idx, child) in complex.children.iter().enumerate() {
                let idx = child.selectors.iter().position(is_global_block_selector);
                if is_global_block {
                    // Everything after `:global` is unscoped.
                    child.is_global_like.set(true);
                }
                match idx {
                    Some(0) => {
                        if child.selectors.len() > 1 && selector_idx == 0 && parent.is_none() {
                            let s = &child.selectors[1];
                            return fail(
                                Code::css_global_block_invalid_modifier_start,
                                m::css_global_block_invalid_modifier_start(),
                                s.start,
                                s.end,
                            );
                        }
                        node.is_global_block.set(true);
                        is_global_block = true;
                        for s in &child.selectors[1..] {
                            mark_used_shallow(s);
                        }
                        if let Some(combinator) = &child.combinator
                            && combinator.name != " "
                        {
                            return fail(
                                Code::css_global_block_invalid_combinator,
                                m::css_global_block_invalid_combinator(&combinator.name),
                                child.start,
                                child.end,
                            );
                        }
                        let declaration = node.block.children.iter().find_map(|c| match c {
                            Node::Declaration(d) => Some(d),
                            _ => None,
                        });
                        let is_lone_global =
                            complex.children.len() == 1 && complex.children[0].selectors.len() == 1;
                        if is_lone_global && node.prelude.children.len() > 1 {
                            // `:global, :global x { z { ... } }` would become
                            // `x { z { ... } }`.
                            return fail(
                                Code::css_global_block_invalid_list,
                                m::css_global_block_invalid_list(),
                                node.prelude.start,
                                node.prelude.end,
                            );
                        }
                        if let Some(declaration) = declaration
                            && node.prelude.children.len() == 1
                            && is_lone_global
                        {
                            return fail(
                                Code::css_global_block_invalid_declaration,
                                m::css_global_block_invalid_declaration(),
                                declaration.start,
                                declaration.end,
                            );
                        }
                    }
                    Some(i) => {
                        let s = &child.selectors[i];
                        return fail(
                            Code::css_global_block_invalid_modifier,
                            m::css_global_block_invalid_modifier(),
                            s.start,
                            s.end,
                        );
                    }
                    None => {}
                }
            }
            if node.is_global_block.get() && !is_global_block {
                return fail(
                    Code::css_global_block_invalid_list,
                    m::css_global_block_invalid_list(),
                    node.prelude.start,
                    node.prelude.end,
                );
            }
        }

        // The selectors first, for their metadata.
        self.selector_list(&node.prelude, node, false)?;
        for selector in &node.prelude.children {
            if selector.is_global.get() {
                node.has_global_selectors.set(true);
            } else {
                node.has_local_selectors.set(true);
            }
        }
        for child in &node.block.children {
            self.node(child, Some(node))?;
        }
        Ok(())
    }

    /// `in_pseudo_class`: the list is a pseudo-class's arguments.
    fn selector_list(&mut self, list: &SelectorList, rule: &Rule, in_pseudo_class: bool) -> Result {
        for complex in &list.children {
            self.complex(complex, rule, in_pseudo_class)?;
        }
        Ok(())
    }

    fn complex(&mut self, node: &ComplexSelector, rule: &Rule, in_pseudo_class: bool) -> Result {
        for relative in &node.children {
            self.relative(relative, node, rule, in_pseudo_class)?;
        }

        if let Some(idx) = node.children.iter().position(is_global) {
            let global = &node.children[idx];
            let first = &global.selectors[0];
            let has_args = first.args().is_some();
            if in_pseudo_class && !has_args {
                return fail(
                    Code::css_global_block_invalid_placement,
                    m::css_global_block_invalid_placement(),
                    first.start,
                    first.end,
                );
            }
            if has_args && idx != 0 && idx != node.children.len() - 1 {
                // `:global(...)` in the middle of a selector, unless
                // only `:global(...)`s follow.
                if node.children[idx + 1..].iter().any(|c| !is_global(c)) {
                    return fail(
                        Code::css_global_invalid_placement,
                        m::css_global_invalid_placement(),
                        first.start,
                        first.end,
                    );
                }
            }
        }

        // `:global(...)` must leave valid CSS once it is removed.
        for relative in &node.children {
            for (i, selector) in relative.selectors.iter().enumerate() {
                if selector.global().is_none() {
                    continue;
                }
                let args = selector.args();
                let child = args
                    .and_then(|a| a.children.first())
                    .and_then(|c| c.children.first());
                if child
                    .and_then(|c| c.selectors.first())
                    .is_some_and(|s| matches!(s.kind, SimpleKind::Type { .. }))
                    && i != 0
                {
                    return fail(
                        Code::css_global_invalid_selector_list,
                        m::css_global_invalid_selector_list(),
                        selector.start,
                        selector.end,
                    );
                }
                if let Some(next) = relative.selectors.get(i + 1)
                    && matches!(next.kind, SimpleKind::Type { .. })
                {
                    return fail(
                        Code::css_type_selector_invalid_placement,
                        m::css_type_selector_invalid_placement(),
                        next.start,
                        next.end,
                    );
                }
                if args.is_some_and(|a| a.children.len() > 1)
                    && (node.children.len() > 1 || relative.selectors.len() > 1)
                {
                    return fail(
                        Code::css_global_invalid_selector,
                        m::css_global_invalid_selector(),
                        selector.start,
                        selector.end,
                    );
                }
            }
        }

        node.rule.set(Some(rule.id));
        let all_global = node
            .children
            .iter()
            .all(|c| c.is_global.get() || c.is_global_like.get());
        node.is_global.set(all_global);
        if all_global {
            node.used.set(true);
        }

        if let Some(parent_id) = rule.parent_rule.get()
            && node
                .children
                .first()
                .and_then(|c| c.selectors.first())
                .is_some_and(|s| matches!(s.kind, SimpleKind::Nesting))
        {
            let first = node.children[0].selectors.get(1);
            let no_nesting_scope = match first {
                Some(s) if s.is_pseudo_class() => is_unscoped_pseudo_class(s),
                _ => true,
            };
            let parent = self.sheet.rule(parent_id);
            let parent_is_global = parent
                .prelude
                .children
                .iter()
                .any(|c| c.children.len() == 1 && c.children[0].is_global.get());
            // `&:hover` in `:global(.foo) { &:hover { ... } }` is used.
            if no_nesting_scope && parent_is_global {
                node.used.set(true);
            }
        }
        Ok(())
    }

    fn relative(
        &mut self,
        node: &RelativeSelector,
        parent: &ComplexSelector,
        rule: &Rule,
        in_pseudo_class: bool,
    ) -> Result {
        if let Some(combinator) = &node.combinator
            && rule.parent_rule.get().is_none()
            && std::ptr::eq(&parent.children[0], node)
            && !in_pseudo_class
        {
            return fail(
                Code::css_selector_invalid,
                m::css_selector_invalid(),
                combinator.start,
                combinator.end,
            );
        }

        node.is_global
            .set(!node.selectors.is_empty() && is_global(node));

        if !node.selectors.is_empty()
            && node
                .selectors
                .iter()
                .all(|s| s.is_pseudo_class() || s.is_pseudo_element())
        {
            let first = &node.selectors[0];
            let global_like = match &first.kind {
                SimpleKind::PseudoClass { name, .. } => name == "host",
                SimpleKind::PseudoElement { name, .. } => matches!(
                    name.as_str(),
                    "view-transition"
                        | "view-transition-group"
                        | "view-transition-old"
                        | "view-transition-new"
                        | "view-transition-image-pair"
                ),
                _ => false,
            };
            if global_like {
                node.is_global_like.set(true);
            }
        }

        // `:root.y:has(.x)` is not global: `.x` inside `:has(...)` is
        // scoped.
        let has_pseudo = |n: &str| {
            node.selectors
                .iter()
                .any(|s| s.pseudo_class().is_some_and(|(name, _)| name == n))
        };
        if has_pseudo("root") && !has_pseudo("has") {
            node.is_global_like.set(true);
        }

        if node.is_global_like.get() || node.is_global.get() {
            // So nested selectors like `:root:not(.x)` are not unused.
            for child in &node.selectors {
                mark_used_deep(child);
            }
        }

        for selector in &node.selectors {
            match &selector.kind {
                SimpleKind::PseudoClass {
                    args: Some(args), ..
                } => self.selector_list(args, rule, true)?,
                SimpleKind::Nesting => self.nesting(selector, rule)?,
                _ => {}
            }
        }
        Ok(())
    }

    fn nesting(&mut self, node: &SimpleSelector, rule: &Rule) -> Result {
        match rule.parent_rule.get() {
            None => {
                let children = &rule.prelude.children;
                let selectors = &children[0].children[0].selectors;
                let lone_global_first = selectors.len() == 1
                    && selectors[0].global().is_some()
                    && selectors[0]
                        .args()
                        .and_then(|a| a.children.first())
                        .and_then(|c| c.children.first())
                        .and_then(|r| r.selectors.first())
                        .is_some_and(|s| std::ptr::eq(s, node));
                if children.len() > 1 || !lone_global_first {
                    return fail(
                        Code::css_nesting_selector_invalid_placement,
                        m::css_nesting_selector_invalid_placement(),
                        node.start,
                        node.end,
                    );
                }
            }
            Some(parent_id) => {
                let parent = self.sheet.rule(parent_id);
                // `:global { &.foo { ... } }` is invalid.
                if parent.is_global_block.get()
                    && parent.parent_rule.get().is_none()
                    && parent.prelude.children[0].children.len() == 1
                    && parent.prelude.children[0].children[0].selectors.len() == 1
                {
                    return fail(
                        Code::css_global_block_invalid_modifier_start,
                        m::css_global_block_invalid_modifier_start(),
                        node.start,
                        node.end,
                    );
                }
            }
        }
        Ok(())
    }
}
