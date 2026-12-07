//! Port of the compiler's selector matching
//! (`phases/2-analyze/css/css-prune.js`): which selectors may apply to
//! an element of the component, marking them `used`. Only what the
//! `css_unused_selector` warning reads is kept: the scoping marks code
//! generation reads are left out.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};

use super::Sheet;
use super::analyze::is_unscoped_pseudo_class;
use super::ast::*;
use super::template::{Attr, AttrValue, Id, Kind, Template};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Forward,
    Backward,
}
use Direction::*;

/// How sure a sibling is to exist.
const PROBABLY: u8 = 0;
const DEFINITELY: u8 = 1;

type Siblings = BTreeMap<Id, u8>;

/// A relative selector as the matching holds it: the compiler copies
/// one to change its combinator or drop some of its selectors, sharing
/// the rest.
#[derive(Clone)]
struct Rel<'s> {
    combinator: Option<&'s str>,
    selectors: Vec<&'s SimpleSelector>,
    is_global: bool,
    is_global_like: bool,
}

impl<'s> Rel<'s> {
    fn of(r: &'s RelativeSelector) -> Self {
        Rel {
            combinator: r.combinator.as_ref().map(|c| c.name.as_str()),
            selectors: r.selectors.iter().collect(),
            is_global: r.is_global.get(),
            is_global_like: r.is_global_like.get(),
        }
    }
}

/// The message of the exception the compiler crashes with on a nesting
/// selector outside any nesting rule.
const NO_PARENT_RULE: &str = "Cannot read properties of null (reading 'prelude')";

pub(crate) struct Pruner<'s, 't> {
    sheet: &'t Sheet<'s>,
    template: &'t Template,
    /// The synthetic `&` the compiler puts before a nested rule's
    /// selectors, and the `*` it puts before a `:has(...)` argument.
    nesting: &'s SimpleSelector,
    any: &'s SimpleSelector,
    /// The exception the compiler would crash with, once met.
    crash: RefCell<Option<&'static str>>,
    /// Each `<select>`'s first `<selectedcontent>`, once looked up.
    selectedcontent: RefCell<BTreeMap<Id, Option<Id>>>,
}

/// The synthetic selectors a [`Pruner`] refers to.
pub(crate) struct Synthetic {
    nesting: SimpleSelector,
    any: SimpleSelector,
}

impl Synthetic {
    pub fn new() -> Self {
        Synthetic {
            nesting: SimpleSelector {
                start: 0,
                end: 0,
                kind: SimpleKind::Nesting,
            },
            any: SimpleSelector {
                start: 0,
                end: 0,
                kind: SimpleKind::Type {
                    name: "*".to_string(),
                },
            },
        }
    }
}

/// Mark each selector that may apply to an element as `used`. `Err`
/// is the exception the compiler crashes with instead.
pub(crate) fn prune<'s>(
    sheet: &Sheet<'s>,
    template: &Template,
    synthetic: &'s Synthetic,
) -> Result<(), &'static str> {
    let pruner = Pruner {
        sheet,
        template,
        nesting: &synthetic.nesting,
        any: &synthetic.any,
        crash: RefCell::new(None),
        selectedcontent: RefCell::new(BTreeMap::new()),
    };
    for node in &sheet.sheet.children {
        pruner.node(node);
        if let Some(message) = *pruner.crash.borrow() {
            return Err(message);
        }
    }
    Ok(())
}

impl<'s> Pruner<'s, '_> {
    fn crashed(&self) -> bool {
        self.crash.borrow().is_some()
    }

    fn parent_rule(&self, rule: &'s Rule) -> Option<&'s Rule> {
        match rule.parent_rule.get() {
            Some(id) => Some(self.sheet.rule(id)),
            None => {
                *self.crash.borrow_mut() = Some(NO_PARENT_RULE);
                None
            }
        }
    }

    fn node(&self, node: &'s Node) {
        match node {
            Node::Rule(rule) => {
                for complex in &rule.prelude.children {
                    self.complex(complex);
                }
                if !rule.is_global_block.get() {
                    for child in &rule.block.children {
                        self.node(child);
                    }
                }
            }
            Node::Atrule(at) => {
                if let Some(block) = &at.block {
                    for child in &block.children {
                        self.node(child);
                    }
                }
            }
            Node::Declaration(_) => {}
        }
    }

    fn complex(&self, node: &'s ComplexSelector) {
        let selectors = self.relative_selectors(node);
        // Invariant: the analysis sets every complex selector's rule.
        let Some(rule_id) = node.rule.get() else {
            return;
        };
        let rule = self.sheet.rule(rule_id);
        // Global rules depend on no element of this component.
        if self.every_is_global(&selectors, 0, selectors.len(), rule) {
            node.used.set(true);
        }
        for &element in &self.template.elements {
            if self.crashed() {
                return;
            }
            // `<svelte:head>` elements are not scoped.
            let in_head = self
                .template
                .ancestors(element)
                .any(|a| self.template.node(a).kind == Kind::SvelteHead);
            if !in_head
                && self.apply_selector(&selectors, rule, element, Backward, 0, selectors.len())
            {
                node.used.set(true);
            }
        }
    }

    /// The relative selectors without the trailing globals, with a `&`
    /// before them when the rule is nested and they have none, so that
    /// matching goes on to the parent rule.
    fn relative_selectors(&self, node: &'s ComplexSelector) -> Vec<Rel<'s>> {
        let mut selectors = truncate(node);
        let nested = node
            .rule
            .get()
            .is_some_and(|id| self.sheet.rule(id).parent_rule.get().is_some());
        if nested && !selectors.is_empty() {
            let explicit = selectors
                .iter()
                .any(|r| r.selectors.iter().any(|s| has_nesting(s)));
            if !explicit {
                if selectors[0].combinator.is_none() {
                    selectors[0].combinator = Some(" ");
                }
                selectors.insert(
                    0,
                    Rel {
                        combinator: None,
                        selectors: vec![self.nesting],
                        is_global: false,
                        is_global_like: false,
                    },
                );
            }
        }
        selectors
    }

    fn apply_selector(
        &self,
        rels: &[Rel<'s>],
        rule: &'s Rule,
        element: Id,
        direction: Direction,
        from: usize,
        to: usize,
    ) -> bool {
        if from >= to || self.crashed() {
            return false;
        }
        let (index, rest_from, rest_to) = match direction {
            Forward => (from, from + 1, to),
            Backward => (to - 1, from, to - 1),
        };
        let rel = &rels[index];
        self.might_apply(rel, rule, element, direction)
            && self.apply_combinator(rel, rels, rest_from, rest_to, rule, element, direction)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_combinator(
        &self,
        rel: &Rel<'s>,
        rels: &[Rel<'s>],
        from: usize,
        to: usize,
        rule: &'s Rule,
        node: Id,
        direction: Direction,
    ) -> bool {
        let combinator = match direction {
            Forward => {
                if from < to {
                    rels[from].combinator
                } else {
                    None
                }
            }
            Backward => rel.combinator,
        };
        let Some(combinator) = combinator else {
            return true;
        };
        match combinator {
            " " | ">" => {
                let adjacent = combinator == ">";
                let parents = match direction {
                    Forward => self.descendants(node, adjacent),
                    Backward => self.ancestors(node, adjacent, &mut HashSet::new()),
                };
                let mut matched = false;
                for &parent in &parents {
                    if self.apply_selector(rels, rule, parent, direction, from, to) {
                        matched = true;
                    }
                }
                matched
                    || (direction == Backward
                        && (!adjacent || parents.is_empty())
                        && self.every_is_global(rels, from, to, rule))
            }
            "+" | "~" => {
                let siblings =
                    self.siblings(node, direction, combinator == "+", &mut HashSet::new());
                let mut matched = false;
                for &sibling in siblings.keys() {
                    let kind = self.template.node(sibling).kind;
                    if matches!(kind, Kind::RenderTag | Kind::SlotElement | Kind::Component) {
                        // `{@render foo()}<p>foo</p>` with `:global(.x) + p`
                        if to - from == 1 && rels[from].is_global {
                            matched = true;
                        }
                    } else if self.apply_selector(rels, rule, sibling, direction, from, to) {
                        matched = true;
                    }
                }
                matched
                    || (direction == Backward
                        && self.element_parent(node).is_none()
                        && self.every_is_global(rels, from, to, rule))
            }
            _ => true,
        }
    }

    fn every_is_global(&self, rels: &[Rel<'s>], from: usize, to: usize, rule: &'s Rule) -> bool {
        rels[from..to].iter().all(|r| self.is_global(r, rule))
    }

    /// `:global(...)`, an unscopeable selector, or `:is(...)` /
    /// `:where(...)` holding a global selector.
    fn is_global(&self, selector: &Rel<'s>, rule: &'s Rule) -> bool {
        if selector.is_global || selector.is_global_like {
            return true;
        }
        let mut explicitly_global = false;
        for s in &selector.selectors {
            let mut list = None;
            let mut can_be_global = false;
            let mut owner = rule;
            match &s.kind {
                SimpleKind::PseudoClass { name, args } => {
                    if (name == "is" || name == "where") && args.is_some() {
                        list = args.as_ref();
                    } else {
                        can_be_global = is_unscoped_pseudo_class(s);
                    }
                }
                SimpleKind::Nesting => {
                    let Some(parent) = self.parent_rule(rule) else {
                        return false;
                    };
                    owner = parent;
                    list = Some(&parent.prelude);
                }
                _ => {}
            }
            let has_global_selectors = list.is_some_and(|list| {
                list.children.iter().any(|complex| {
                    complex
                        .children
                        .iter()
                        .all(|r| self.is_global(&Rel::of(r), owner))
                })
            });
            explicitly_global |= has_global_selectors;
            if !has_global_selectors && !can_be_global {
                return false;
            }
        }
        explicitly_global || selector.selectors.is_empty()
    }

    /// Whether `element` may satisfy every simple selector of `rel`.
    fn might_apply(
        &self,
        rel: &Rel<'s>,
        rule: &'s Rule,
        element: Id,
        direction: Direction,
    ) -> bool {
        let mut include_self: Option<bool> = None;
        for &selector in &rel.selectors {
            if let SimpleKind::PseudoClass {
                name,
                args: Some(args),
            } = &selector.kind
                && name == "has"
            {
                let include_self =
                    *include_self.get_or_insert_with(|| self.has_includes_self(rule));
                // `.x:has(.y)` is matched like `.x .y`: the selectors
                // inside first, then the rest as for an ancestor.
                let mut matched = false;
                for complex in &args.children {
                    let truncated = truncate(complex);
                    let Some(first) = truncated.first() else {
                        // Just a `:global(...)`.
                        complex.used.set(true);
                        matched = true;
                        continue;
                    };
                    let rest = &truncated[1..];
                    if include_self {
                        let mut including_self = vec![Rel {
                            combinator: None,
                            ..first.clone()
                        }];
                        including_self.extend(rest.iter().cloned());
                        if self.apply_selector(
                            &including_self,
                            rule,
                            element,
                            Forward,
                            0,
                            including_self.len(),
                        ) {
                            complex.used.set(true);
                            matched = true;
                        }
                    }
                    let mut excluding_self = vec![
                        Rel {
                            combinator: None,
                            selectors: vec![self.any],
                            is_global: false,
                            is_global_like: false,
                        },
                        Rel {
                            combinator: first.combinator.or(Some(" ")),
                            ..first.clone()
                        },
                    ];
                    excluding_self.extend(rest.iter().cloned());
                    if self.apply_selector(
                        &excluding_self,
                        rule,
                        element,
                        Forward,
                        0,
                        excluding_self.len(),
                    ) {
                        complex.used.set(true);
                        matched = true;
                    }
                }
                if !matched {
                    return false;
                }
                continue;
            }

            match &selector.kind {
                SimpleKind::Percentage | SimpleKind::Nth | SimpleKind::PseudoElement { .. } => {}
                SimpleKind::PseudoClass { name, args } => {
                    let name = unescape(name);
                    if name == "host" || name == "root" {
                        return false;
                    }
                    if name == "global" {
                        match args {
                            Some(args) if rel.selectors.len() == 1 => {
                                let rels: Vec<Rel<'s>> =
                                    args.children[0].children.iter().map(Rel::of).collect();
                                return self.apply_selector(
                                    &rels,
                                    rule,
                                    element,
                                    Backward,
                                    0,
                                    rels.len(),
                                );
                            }
                            // Everything after a `:global` is global, and
                            // so a possible match.
                            None => return true,
                            Some(_) => {}
                        }
                    }
                    if name == "not"
                        && let Some(args) = args
                    {
                        // `:not(...)` stays unscoped.
                        for complex in &args.children {
                            mark_used_deep(complex);
                        }
                        continue;
                    }
                    if (name == "is" || name == "where")
                        && let Some(args) = args
                    {
                        let mut matched = false;
                        for complex in &args.children {
                            let truncated = truncate(complex);
                            if truncated.is_empty()
                                || self.apply_selector(
                                    &truncated,
                                    rule,
                                    element,
                                    Backward,
                                    0,
                                    truncated.len(),
                                )
                                // `foo :is(bar baz)` can also mean that
                                // `bar` is an ancestor of `foo` and `baz`
                                // a descendant: assumed to match.
                                || complex.children.len() > 1
                            {
                                complex.used.set(true);
                                matched = true;
                            }
                        }
                        if !matched {
                            return false;
                        }
                    }
                }
                SimpleKind::Attribute {
                    name,
                    matcher,
                    value,
                    flags,
                } => {
                    let element_name = self.template.node(element).name.to_lowercase();
                    let lower = name.to_lowercase();
                    let whitelisted =
                        matches!(element_name.as_str(), "details" | "dialog") && lower == "open";
                    let flags = flags.as_deref().unwrap_or("");
                    let case_insensitive = flags.contains('i')
                        || (!flags.contains('s')
                            && CASE_INSENSITIVE_ATTRIBUTES.contains(&lower.as_str()));
                    let value = value.as_deref().map(unquote);
                    if !whitelisted
                        && !self.attribute_matches(
                            element,
                            name,
                            value.as_deref(),
                            matcher.as_deref(),
                            case_insensitive,
                        )
                    {
                        return false;
                    }
                }
                SimpleKind::Class { name } => {
                    let name = unescape(name);
                    if !self.attribute_matches(element, "class", Some(&name), Some("~="), false) {
                        return false;
                    }
                }
                SimpleKind::Id { name } => {
                    let name = unescape(name);
                    if !self.attribute_matches(element, "id", Some(&name), Some("="), false) {
                        return false;
                    }
                }
                SimpleKind::Type { name } => {
                    let name = unescape(name);
                    let node = self.template.node(element);
                    if node.name.to_lowercase() != name.to_lowercase()
                        && name != "*"
                        && node.kind != Kind::SvelteElement
                    {
                        return false;
                    }
                }
                SimpleKind::Nesting => {
                    let Some(parent) = self.parent_rule(rule) else {
                        return false;
                    };
                    let mut matched = false;
                    for complex in &parent.prelude.children {
                        let rels = self.relative_selectors(complex);
                        if self.apply_selector(&rels, parent, element, direction, 0, rels.len())
                            || complex
                                .children
                                .iter()
                                .all(|s| self.is_global(&Rel::of(s), parent))
                        {
                            complex.used.set(true);
                            matched = true;
                        }
                    }
                    if !matched {
                        return false;
                    }
                }
            }
        }
        // A possible match.
        true
    }

    /// For a `:has(...)` in a global selector the element itself counts
    /// too: the global selector may be for an element outside the
    /// component (`:root:has(.scoped)`, `:global(.foo):has(.scoped)`).
    fn has_includes_self(&self, rule: &'s Rule) -> bool {
        let mut rules = vec![rule];
        while let Some(id) = rules[rules.len() - 1].parent_rule.get() {
            rules.push(self.sheet.rule(id));
        }
        let global = rules.iter().any(|r| {
            r.prelude
                .children
                .iter()
                .any(|c| c.children.iter().any(|s| self.is_global(&Rel::of(s), r)))
        });
        global
            || rules[rules.len() - 1].prelude.children.iter().any(|c| {
                c.children.iter().any(|r| {
                    r.selectors.iter().any(|s| {
                        matches!(
                            s.pseudo_class(),
                            Some(("root", _)) | Some(("global", Some(_)))
                        )
                    })
                })
            })
    }

    fn attribute_matches(
        &self,
        element: Id,
        name: &str,
        expected: Option<&str>,
        operator: Option<&str>,
        case_insensitive: bool,
    ) -> bool {
        let name_lower = name.to_lowercase();
        for attribute in &self.template.node(element).attributes {
            match attribute {
                Attr::Spread => return true,
                Attr::Bind(n) if n == name => return true,
                // A directive matches, but not exactly.
                Attr::Style if name_lower == "style" => return true,
                Attr::Class(n) if name_lower == "class" => {
                    if operator != Some("~=") || Some(n.as_str()) == expected {
                        return true;
                    }
                }
                Attr::Plain { name: n, value } if n.to_lowercase() == name_lower => {
                    let AttrValue::Chunks(chunks) = value else {
                        if let AttrValue::Text(text) = value {
                            let Some(expected) = expected else {
                                return true;
                            };
                            let matches =
                                test_attribute(operator, expected, case_insensitive, text);
                            // A class or style directive may still match.
                            if !matches && (name_lower == "class" || name_lower == "style") {
                                continue;
                            }
                            return matches;
                        }
                        // No value.
                        return operator.is_none();
                    };
                    let Some(expected) = expected else {
                        return true;
                    };
                    match combinations(chunks) {
                        // Every combination can't be told.
                        None => return true,
                        Some(values) => {
                            if values
                                .iter()
                                .any(|v| test_attribute(operator, expected, case_insensitive, v))
                            {
                                return true;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// The ancestor elements of `node`, nearest first.
    fn ancestors(&self, node: Id, adjacent_only: bool, seen: &mut HashSet<Id>) -> Vec<Id> {
        let t = self.template;
        let mut ancestors = Vec::new();
        let path: Vec<Id> = t.ancestors(node).collect();
        for (i, &parent) in path.iter().enumerate() {
            let p = t.node(parent);
            if p.kind == Kind::SnippetBlock {
                if seen.insert(parent) {
                    for &site in &p.sites {
                        ancestors.extend(self.ancestors(site, adjacent_only, seen));
                    }
                }
                break;
            }
            if p.kind.is_element() {
                // Elements in an `<option>` are also descendants of the
                // `<selectedcontent>` cloning the selected option.
                if p.kind == Kind::RegularElement && p.name == "option" {
                    let is_direct_child = ancestors.is_empty();
                    let select = path[i + 1..].iter().copied().find(|&a| {
                        let n = t.node(a);
                        n.kind == Kind::RegularElement && n.name == "select"
                    });
                    if let Some(select) = select
                        && (!adjacent_only || is_direct_child)
                        && let Some(selectedcontent) = self.selectedcontent(select)
                    {
                        if adjacent_only && is_direct_child {
                            return vec![selectedcontent, parent];
                        }
                        ancestors.push(selectedcontent);
                    }
                }
                ancestors.push(parent);
                if adjacent_only {
                    break;
                }
            }
        }
        ancestors
    }

    /// The first `<selectedcontent>` inside `select`.
    fn selectedcontent(&self, select: Id) -> Option<Id> {
        *self
            .selectedcontent
            .borrow_mut()
            .entry(select)
            .or_insert_with(|| {
                self.template.subtree(select).into_iter().find(|&n| {
                    let node = self.template.node(n);
                    node.kind == Kind::RegularElement && node.name == "selectedcontent"
                })
            })
    }

    /// The descendant elements of `node` (only the children with
    /// `adjacent_only`).
    fn descendants(&self, node: Id, adjacent_only: bool) -> Vec<Id> {
        let t = self.template;
        let mut seen = HashSet::new();
        let mut descendants = Vec::new();
        let start = if t.node(node).kind == Kind::RenderTag {
            Some(node)
        } else {
            t.node(node).fragments.first().copied().flatten()
        };
        if let Some(start) = start {
            self.walk_children(start, adjacent_only, &mut seen, &mut descendants);
        }
        // `<selectedcontent>` clones the selected `<option>`'s content.
        let n = t.node(node);
        if n.kind == Kind::RegularElement && n.name == "selectedcontent" {
            let select = t.ancestors(node).find(|&a| {
                let n = t.node(a);
                n.kind == Kind::RegularElement && n.name == "select"
            });
            if let Some(select) = select {
                self.walk_options(select, false, adjacent_only, &mut seen, &mut descendants);
            }
        }
        descendants
    }

    fn walk_children(
        &self,
        node: Id,
        adjacent_only: bool,
        seen: &mut HashSet<Id>,
        out: &mut Vec<Id>,
    ) {
        let t = self.template;
        let n = t.node(node);
        if n.kind.is_element() {
            out.push(node);
            if adjacent_only {
                return;
            }
        } else if n.kind == Kind::RenderTag {
            for &snippet in &n.snippets {
                if seen.insert(snippet)
                    && let Some(body) = t.node(snippet).fragments.first().copied().flatten()
                {
                    self.walk_children(body, adjacent_only, seen, out);
                }
            }
            return;
        }
        for child in children(t, node) {
            self.walk_children(child, adjacent_only, seen, out);
        }
    }

    /// The elements inside each `<option>` of `node`'s subtree.
    fn walk_options(
        &self,
        node: Id,
        inside_option: bool,
        adjacent_only: bool,
        seen: &mut HashSet<Id>,
        out: &mut Vec<Id>,
    ) {
        let t = self.template;
        let n = t.node(node);
        if n.kind == Kind::RegularElement && n.name == "option" {
            for child in children(t, node) {
                self.walk_options(child, true, adjacent_only, seen, out);
            }
        } else if inside_option {
            self.walk_children(node, adjacent_only, seen, out);
        } else {
            for child in children(t, node) {
                self.walk_options(child, false, adjacent_only, seen, out);
            }
        }
    }

    fn element_parent(&self, node: Id) -> Option<Id> {
        self.template
            .ancestors(node)
            .find(|&a| self.template.node(a).kind.is_element())
    }

    /// The elements that may be `node`'s siblings in `direction`.
    fn siblings(
        &self,
        node: Id,
        direction: Direction,
        adjacent_only: bool,
        seen: &mut HashSet<Id>,
    ) -> Siblings {
        let t = self.template;
        let mut result = Siblings::new();
        let mut current = node;
        loop {
            let Some(fragment) = t.node(current).parent else {
                break;
            };
            let nodes = &t.node(fragment).nodes;
            let at = nodes.iter().position(|&n| n == current);
            let mut j: isize = match (at, direction) {
                (Some(i), Forward) => i as isize + 1,
                (Some(i), Backward) => i as isize - 1,
                // `indexOf` finds nothing: -1.
                (None, Forward) => 0,
                (None, Backward) => -2,
            };
            while j >= 0 && (j as usize) < nodes.len() {
                let sibling = nodes[j as usize];
                let s = t.node(sibling);
                match s.kind {
                    Kind::RegularElement => {
                        let has_slot_attribute = s.attributes.iter().any(|a| {
                            matches!(a, Attr::Plain { name, .. } if name.eq_ignore_ascii_case("slot"))
                        });
                        if !has_slot_attribute {
                            result.insert(sibling, DEFINITELY);
                            if adjacent_only {
                                return result;
                            }
                        }
                    }
                    kind if kind.is_block() || kind == Kind::Component => {
                        if matches!(kind, Kind::SlotElement | Kind::Component) {
                            result.insert(sibling, PROBABLY);
                        }
                        let nested = self.nested_siblings(
                            sibling,
                            direction,
                            adjacent_only,
                            &mut HashSet::new(),
                        );
                        let definite = has_definite(&nested);
                        add_to_map(&nested, &mut result);
                        if adjacent_only && kind != Kind::Component && definite {
                            return result;
                        }
                    }
                    Kind::SvelteElement => {
                        result.insert(sibling, PROBABLY);
                    }
                    Kind::RenderTag => {
                        result.insert(sibling, PROBABLY);
                        for &snippet in &s.snippets {
                            let nested = self.nested_siblings(
                                snippet,
                                direction,
                                adjacent_only,
                                &mut HashSet::new(),
                            );
                            add_to_map(&nested, &mut result);
                        }
                    }
                    _ => {}
                }
                j += if direction == Forward { 1 } else { -1 };
            }

            let Some(parent) = t.node(fragment).parent else {
                break;
            };
            current = parent;
            let c = t.node(current);
            if matches!(
                c.kind,
                Kind::Component | Kind::SvelteComponent | Kind::SvelteSelf
            ) {
                continue;
            }
            if c.kind == Kind::SnippetBlock {
                if !seen.insert(current) {
                    break;
                }
                for &site in &c.sites {
                    let siblings = self.siblings(site, direction, adjacent_only, seen);
                    let definite = has_definite(&siblings);
                    add_to_map(&siblings, &mut result);
                    if adjacent_only && c.sites.len() == 1 && definite {
                        return result;
                    }
                }
            }
            if !c.kind.is_block() {
                break;
            }
            // `{#each ...}<a /><b />{/each}`: `<b>` can be the previous
            // sibling of `<a />`.
            if c.kind == Kind::EachBlock && c.fragments.first().copied().flatten() == Some(fragment)
            {
                let nested =
                    self.nested_siblings(current, direction, adjacent_only, &mut HashSet::new());
                add_to_map(&nested, &mut result);
            }
        }
        result
    }

    fn nested_siblings(
        &self,
        node: Id,
        direction: Direction,
        adjacent_only: bool,
        seen: &mut HashSet<Id>,
    ) -> Siblings {
        let t = self.template;
        let n = t.node(node);
        let mut fragments: Vec<Option<Id>> = Vec::new();
        match n.kind {
            Kind::EachBlock
            | Kind::IfBlock
            | Kind::AwaitBlock
            | Kind::KeyBlock
            | Kind::SlotElement => {
                fragments.extend(n.fragments.iter().copied());
            }
            Kind::SnippetBlock => {
                if !seen.insert(node) {
                    return Siblings::new();
                }
                fragments.extend(n.fragments.iter().copied());
            }
            Kind::Component => {
                fragments.extend(n.fragments.iter().copied());
                for &snippet in &n.snippets {
                    fragments.push(t.node(snippet).fragments.first().copied().flatten());
                }
            }
            _ => {}
        }
        let mut result = Siblings::new();
        let mut exhaustive = !matches!(n.kind, Kind::SlotElement | Kind::SnippetBlock);
        for fragment in fragments {
            let Some(fragment) = fragment else {
                exhaustive = false;
                continue;
            };
            let map = self.loop_child(&t.node(fragment).nodes, direction, adjacent_only, seen);
            exhaustive &= has_definite(&map);
            add_to_map(&map, &mut result);
        }
        if !exhaustive {
            for exists in result.values_mut() {
                *exists = PROBABLY;
            }
        }
        result
    }

    fn loop_child(
        &self,
        children: &[Id],
        direction: Direction,
        adjacent_only: bool,
        seen: &mut HashSet<Id>,
    ) -> Siblings {
        let t = self.template;
        let mut result = Siblings::new();
        let order: Box<dyn Iterator<Item = &Id>> = match direction {
            Forward => Box::new(children.iter()),
            Backward => Box::new(children.iter().rev()),
        };
        for &child in order {
            let c = t.node(child);
            match c.kind {
                Kind::RegularElement => {
                    result.insert(child, DEFINITELY);
                    if adjacent_only {
                        break;
                    }
                }
                Kind::SvelteElement => {
                    result.insert(child, PROBABLY);
                }
                Kind::RenderTag => {
                    for &snippet in &c.snippets {
                        let nested = self.nested_siblings(snippet, direction, adjacent_only, seen);
                        add_to_map(&nested, &mut result);
                    }
                }
                kind if kind.is_block() => {
                    let nested = self.nested_siblings(child, direction, adjacent_only, seen);
                    let definite = has_definite(&nested);
                    add_to_map(&nested, &mut result);
                    if adjacent_only && definite {
                        break;
                    }
                }
                _ => {}
            }
        }
        result
    }
}

/// A node's children as the compiler's walk reaches them.
fn children(t: &Template, node: Id) -> Vec<Id> {
    let n = t.node(node);
    if n.kind == Kind::Fragment {
        n.nodes.clone()
    } else {
        n.fragments.iter().flatten().copied().collect()
    }
}

fn has_definite(map: &Siblings) -> bool {
    map.values().any(|&e| e == DEFINITELY)
}

fn add_to_map(from: &Siblings, to: &mut Siblings) {
    for (&element, &exists) in from {
        let entry = to.entry(element).or_insert(exists);
        *entry = (*entry).max(exists);
    }
}

/// The relative selectors of `node` up to its last one that is not
/// global; `:root` compounds keep only their `:has(...)`s, which stay
/// scoped.
fn truncate(node: &ComplexSelector) -> Vec<Rel<'_>> {
    let last = node.children.iter().rposition(|r| {
        let first_is_bare_global = r
            .selectors
            .first()
            .is_some_and(|s| s.global() == Some(false));
        !r.is_global_like.get() && !first_is_bare_global && !r.is_global.get()
    });
    let Some(last) = last else {
        return Vec::new();
    };
    node.children[..=last]
        .iter()
        .map(|child| {
            let mut rel = Rel::of(child);
            let has_root = child
                .selectors
                .iter()
                .any(|s| matches!(s.pseudo_class(), Some(("root", _))));
            if has_root && !child.is_global_like.get() {
                rel.selectors
                    .retain(|s| matches!(s.pseudo_class(), Some(("has", _))));
            }
            rel
        })
        .collect()
}

/// Whether a `&` occurs in `selector`, at any depth.
fn has_nesting(selector: &SimpleSelector) -> bool {
    match &selector.kind {
        SimpleKind::Nesting => true,
        _ => selector.args().is_some_and(|args| {
            args.children.iter().any(|c| {
                c.children
                    .iter()
                    .any(|r| r.selectors.iter().any(has_nesting))
            })
        }),
    }
}

/// Mark `complex` and every complex selector inside it as used.
fn mark_used_deep(complex: &ComplexSelector) {
    complex.used.set(true);
    for relative in &complex.children {
        for s in &relative.selectors {
            if let Some(args) = s.args() {
                for c in &args.children {
                    mark_used_deep(c);
                }
            }
        }
    }
}

/// HTML attributes whose enumerated values match case-insensitively.
const CASE_INSENSITIVE_ATTRIBUTES: &[&str] = &[
    "accept-charset",
    "autocapitalize",
    "autocomplete",
    "behavior",
    "charset",
    "crossorigin",
    "decoding",
    "dir",
    "direction",
    "draggable",
    "enctype",
    "enterkeyhint",
    "fetchpriority",
    "formenctype",
    "formmethod",
    "formtarget",
    "hidden",
    "http-equiv",
    "inputmode",
    "kind",
    "loading",
    "method",
    "preload",
    "referrerpolicy",
    "rel",
    "rev",
    "role",
    "rules",
    "scope",
    "shape",
    "spellcheck",
    "target",
    "translate",
    "type",
    "valign",
    "wrap",
];

/// `name` with each `\x` escape replaced by `x` (`/\\(.)/g`, where `.`
/// matches no line terminator).
fn unescape(name: &str) -> String {
    if !name.contains('\\') {
        return name.to_string();
    }
    let mut out = String::with_capacity(name.len());
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&next) = chars.peek()
            && !matches!(next, '\n' | '\r' | '\u{2028}' | '\u{2029}')
        {
            out.push(next);
            chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

/// The compiler's `unquote`.
fn unquote(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let quoted = match (chars.first(), chars.last()) {
        (Some('\''), Some('\'')) => true,
        (Some('"'), _) => true,
        _ => false,
    };
    if quoted {
        let end = chars.len().saturating_sub(1).max(1);
        chars[1.min(chars.len())..end].iter().collect()
    } else {
        s.to_string()
    }
}

fn test_attribute(
    operator: Option<&str>,
    expected: &str,
    case_insensitive: bool,
    value: &str,
) -> bool {
    let (expected, value) = if case_insensitive {
        (expected.to_lowercase(), value.to_lowercase())
    } else {
        (expected.to_string(), value.to_string())
    };
    match operator {
        Some("=") => value == expected,
        Some("~=") => value
            .split(svn_parser::is_svelte_whitespace)
            .any(|word| word == expected),
        Some("|=") => format!("{value}-").starts_with(&format!("{expected}-")),
        Some("^=") => value.starts_with(&expected),
        Some("$=") => value.ends_with(&expected),
        Some("*=") => value.contains(&expected),
        // The compiler throws "this shouldn't happen": a value always
        // comes with an operator.
        _ => false,
    }
}

fn starts_with_whitespace(s: &str) -> bool {
    s.chars()
        .next()
        .is_some_and(svn_parser::is_svelte_whitespace)
}

fn ends_with_whitespace(s: &str) -> bool {
    s.chars()
        .next_back()
        .is_some_and(svn_parser::is_svelte_whitespace)
}

/// The values an attribute made of `chunks` may have, as the compiler
/// combines them (`None` when it gives up).
fn combinations(chunks: &[Option<Vec<String>>]) -> Option<Vec<String>> {
    let mut possible: Vec<String> = Vec::new();
    let add = |possible: &mut Vec<String>, v: String| {
        if !possible.contains(&v) {
            possible.push(v);
        }
    };
    let mut prev: Vec<String> = Vec::new();
    for chunk in chunks {
        let current = chunk.as_ref()?;
        if !prev.is_empty() {
            let (start_with_space, remaining): (Vec<&String>, Vec<&String>) =
                current.iter().partition(|v| starts_with_whitespace(v));
            if !remaining.is_empty() {
                if !start_with_space.is_empty() {
                    for p in &prev {
                        add(&mut possible, p.clone());
                    }
                }
                let mut combined = Vec::new();
                for p in &prev {
                    for v in &remaining {
                        combined.push(format!("{p}{v}"));
                    }
                }
                prev = combined;
                for v in start_with_space {
                    if ends_with_whitespace(v) {
                        add(&mut possible, v.clone());
                    } else {
                        prev.push(v.clone());
                    }
                }
                continue;
            }
            for p in &prev {
                add(&mut possible, p.clone());
            }
            prev.clear();
        }
        for v in current {
            if ends_with_whitespace(v) {
                add(&mut possible, v.clone());
            } else {
                prev.push(v.clone());
            }
        }
        if prev.len() < current.len() {
            prev.push(" ".to_string());
        }
        if prev.len() > 20 {
            // May grow exponentially.
            return None;
        }
    }
    for p in prev {
        add(&mut possible, p);
    }
    Some(possible)
}
