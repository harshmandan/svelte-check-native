//! The stylesheet tree the compiler builds from a component's top-level
//! `<style>` (`AST.CSS.*`), with the metadata its analysis and pruning
//! record on it. Offsets are byte offsets into the component source.
//!
//! The metadata lives in `Cell`s: the analysis and the selector
//! matching read the tree while they mark it, as the compiler mutates
//! its nodes during its walks.

use std::cell::Cell;

/// `AST.CSS.StyleSheet`.
#[derive(Debug)]
pub(crate) struct StyleSheet {
    /// Where the CSS text starts (after `<style ...>`).
    pub content_start: u32,
    pub children: Vec<Node>,
}

/// A rule, at-rule or declaration, wherever the grammar allows each.
#[derive(Debug)]
pub(crate) enum Node {
    Rule(Box<Rule>),
    Atrule(Box<Atrule>),
    Declaration(Declaration),
}

#[derive(Debug)]
pub(crate) struct Atrule {
    pub name: String,
    pub prelude: String,
    pub block: Option<Block>,
}

#[derive(Debug)]
pub(crate) struct Block {
    pub children: Vec<Node>,
}

#[derive(Debug)]
pub(crate) struct Declaration {
    pub start: u32,
    pub end: u32,
}

/// A style rule: `prelude { block }`.
#[derive(Debug)]
pub(crate) struct Rule {
    /// Position of this rule among all rules of the sheet, in the order
    /// their reading starts; indexes [`super::Sheet::rules`].
    pub id: usize,
    pub prelude: SelectorList,
    pub block: Block,
    /// The rule this one is nested in.
    pub parent_rule: Cell<Option<usize>>,
    pub has_local_selectors: Cell<bool>,
    pub has_global_selectors: Cell<bool>,
    pub is_global_block: Cell<bool>,
}

#[derive(Debug)]
pub(crate) struct SelectorList {
    pub start: u32,
    pub end: u32,
    pub children: Vec<ComplexSelector>,
}

#[derive(Debug)]
pub(crate) struct ComplexSelector {
    pub start: u32,
    pub end: u32,
    pub children: Vec<RelativeSelector>,
    /// The rule whose prelude holds this selector, directly or inside a
    /// pseudo-class's arguments.
    pub rule: Cell<Option<usize>>,
    pub is_global: Cell<bool>,
    pub used: Cell<bool>,
}

#[derive(Debug)]
pub(crate) struct RelativeSelector {
    pub start: u32,
    pub end: u32,
    pub combinator: Option<Combinator>,
    pub selectors: Vec<SimpleSelector>,
    pub is_global: Cell<bool>,
    pub is_global_like: Cell<bool>,
}

#[derive(Debug, Clone)]
pub(crate) struct Combinator {
    pub start: u32,
    pub end: u32,
    /// `" "`, `"+"`, `"~"`, `">"` or `"||"`.
    pub name: String,
}

#[derive(Debug)]
pub(crate) struct SimpleSelector {
    pub start: u32,
    pub end: u32,
    pub kind: SimpleKind,
}

#[derive(Debug)]
pub(crate) enum SimpleKind {
    Type {
        name: String,
    },
    Id {
        name: String,
    },
    Class {
        name: String,
    },
    Attribute {
        name: String,
        matcher: Option<String>,
        value: Option<String>,
        flags: Option<String>,
    },
    PseudoElement {
        name: String,
        args: Option<SelectorList>,
    },
    PseudoClass {
        name: String,
        args: Option<SelectorList>,
    },
    Nesting,
    Percentage,
    Nth,
}

impl SimpleSelector {
    /// `name` of a pseudo-class, or `None`.
    pub fn pseudo_class(&self) -> Option<(&str, Option<&SelectorList>)> {
        match &self.kind {
            SimpleKind::PseudoClass { name, args } => Some((name, args.as_ref())),
            _ => None,
        }
    }

    pub fn is_pseudo_class(&self) -> bool {
        matches!(self.kind, SimpleKind::PseudoClass { .. })
    }

    pub fn is_pseudo_element(&self) -> bool {
        matches!(self.kind, SimpleKind::PseudoElement { .. })
    }

    /// The selector list in its parentheses, for a pseudo-class or
    /// pseudo-element that has one.
    pub fn args(&self) -> Option<&SelectorList> {
        match &self.kind {
            SimpleKind::PseudoClass { args, .. } | SimpleKind::PseudoElement { args, .. } => {
                args.as_ref()
            }
            _ => None,
        }
    }

    /// Whether this is `:global`, with (`Some(true)`) or without
    /// (`Some(false)`) arguments.
    pub fn global(&self) -> Option<bool> {
        match self.pseudo_class() {
            Some(("global", args)) => Some(args.is_some()),
            _ => None,
        }
    }
}
