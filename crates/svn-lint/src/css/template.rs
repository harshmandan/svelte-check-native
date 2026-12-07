//! The template as the compiler's stylesheet pruning sees it
//! (`css-prune.js`): each node's ancestors (its `metadata.path`, with
//! the fragments between), the elements the analysis collects, the
//! snippets each `{@render}` or component may render, and what the
//! attribute matching reads of each element's attributes.

use oxc_allocator::Allocator;
use oxc_ast::ast::{ArrayExpressionElement, Expression, ObjectPropertyKind, PropertyKey};
use oxc_span::SourceType;
use svn_core::Range;
use svn_parser::ast::{
    AttrValuePart, Attribute, DirectiveKind, Fragment, InterpolationKind, Node, SvelteElementKind,
};

use crate::scope::ScopeTree;
use crate::scope_types::{BindingKind, DeclarationKind, InitialKind};

pub(crate) type Id = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Root,
    Fragment,
    RegularElement,
    /// `<svelte:element>`.
    SvelteElement,
    SlotElement,
    Component,
    SvelteComponent,
    SvelteSelf,
    RenderTag,
    IfBlock,
    EachBlock,
    AwaitBlock,
    KeyBlock,
    SnippetBlock,
    SvelteHead,
    /// Any other node holding a fragment (`<title>` in the head, other
    /// `<svelte:*>` elements).
    Other,
}

impl Kind {
    pub fn is_element(self) -> bool {
        matches!(self, Kind::RegularElement | Kind::SvelteElement)
    }

    /// The compiler's `is_block` in `css-prune.js`.
    pub fn is_block(self) -> bool {
        matches!(
            self,
            Kind::IfBlock | Kind::EachBlock | Kind::AwaitBlock | Kind::KeyBlock | Kind::SlotElement
        )
    }
}

/// What attribute matching reads of an element attribute.
#[derive(Debug)]
pub(crate) enum Attr {
    Spread,
    Bind(String),
    /// `class:name`.
    Class(String),
    /// `style:name`.
    Style,
    Plain {
        name: String,
        /// `name` lowercased, as the matching compares it.
        name_lower: String,
        value: AttrValue,
    },
    /// An attribute matching never looks at.
    Other,
}

#[derive(Debug)]
pub(crate) enum AttrValue {
    /// No value (`<details open>`).
    True,
    /// A single text chunk, decoded.
    Text(String),
    /// Text and expression chunks: the values they may combine into,
    /// or `None` when they can't be known.
    Values(Option<Vec<String>>),
    /// Not read: no selector of the sheet names this attribute.
    Unread,
}

#[derive(Debug)]
pub(crate) struct TNode {
    pub kind: Kind,
    pub parent: Option<Id>,
    /// A fragment's nodes (only those the pruning looks at).
    pub nodes: Vec<Id>,
    /// Any other node's fragments, in the compiler's order; `None` for
    /// one it doesn't have (an `{#each}` without `{:else}`).
    pub fragments: Vec<Option<Id>>,
    /// An element's tag name.
    pub name: String,
    /// `name` lowercased.
    pub name_lower: String,
    pub attributes: Vec<Attr>,
    /// The snippets a `{@render}` or component may render.
    pub snippets: Vec<Id>,
    /// The renderers that may render a snippet.
    pub sites: Vec<Id>,
}

pub(crate) struct Template {
    pub nodes: Vec<TNode>,
    /// The elements the analysis collects (`analysis.elements`).
    pub elements: Vec<Id>,
}

impl Template {
    pub fn node(&self, id: Id) -> &TNode {
        &self.nodes[id]
    }

    /// The node's ancestors, nearest first (its `metadata.path`
    /// reversed).
    pub fn ancestors(&self, id: Id) -> impl Iterator<Item = Id> + '_ {
        std::iter::successors(self.nodes[id].parent, |&p| self.nodes[p].parent)
    }

    /// Every node of the subtree under `id`, `id` first, in the order
    /// the compiler walks them.
    pub fn subtree(&self, id: Id) -> Vec<Id> {
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            out.push(n);
            let node = &self.nodes[n];
            let children: Vec<Id> = if node.kind == Kind::Fragment {
                node.nodes.clone()
            } else {
                node.fragments.iter().flatten().copied().collect()
            };
            stack.extend(children.into_iter().rev());
        }
        out
    }
}

/// A renderer whose snippets are resolved once every snippet is known.
enum Renderer {
    Render {
        id: Id,
        callee: Option<String>,
        at: u32,
    },
    Component {
        id: Id,
        /// Each attribute the compiler reads for the snippets it may
        /// pass: `None` when it makes the component unresolved.
        props: Vec<Option<(Prop, u32)>>,
        /// The snippets declared directly inside.
        children: Vec<Id>,
    },
}

enum Prop {
    Identifier(String),
    Literal,
    Unknown,
}

/// `queried`: the attribute names (lowercased) a selector of the sheet
/// can read; only these attributes' values are worked out.
pub(crate) fn build(
    fragment: &Fragment,
    source: &str,
    scopes: Option<&ScopeTree>,
    queried: &std::collections::HashSet<String>,
    custom_renderer: bool,
) -> Template {
    let mut b = Builder {
        source,
        queried,
        custom_renderer,
        nodes: Vec::new(),
        elements: Vec::new(),
        snippets: Vec::new(),
        renderers: Vec::new(),
    };
    let root = b.push(Kind::Root, None);
    let frag = b.fragment(fragment, root, Stack::default());
    b.nodes[root].fragments.push(Some(frag));
    b.resolve_snippets(scopes);
    Template {
        nodes: b.nodes,
        elements: b.elements,
    }
}

struct Builder<'s> {
    source: &'s str,
    queried: &'s std::collections::HashSet<String>,
    /// The component has a custom renderer, which keeps a `<textarea>`'s
    /// children as they are.
    custom_renderer: bool,
    nodes: Vec<TNode>,
    elements: Vec<Id>,
    /// Every snippet, with its name's range.
    snippets: Vec<(Id, Option<Range>)>,
    renderers: Vec<Renderer>,
}

/// What the parser's stack says about where a tag is read.
#[derive(Clone, Copy, Default)]
struct Stack {
    /// `<title>` here is the head's title.
    in_head: bool,
    /// Inside an element with a `shadowrootmode` attribute.
    in_shadowroot: bool,
}

impl Builder<'_> {
    fn push(&mut self, kind: Kind, parent: Option<Id>) -> Id {
        self.nodes.push(TNode {
            kind,
            parent,
            nodes: Vec::new(),
            fragments: Vec::new(),
            name: String::new(),
            name_lower: String::new(),
            attributes: Vec::new(),
            snippets: Vec::new(),
            sites: Vec::new(),
        });
        self.nodes.len() - 1
    }

    fn fragment(&mut self, fragment: &Fragment, parent: Id, stack: Stack) -> Id {
        let id = self.push(Kind::Fragment, Some(parent));
        for node in &fragment.nodes {
            if let Some(child) = self.node(node, id, stack) {
                self.nodes[id].nodes.push(child);
            }
        }
        id
    }

    fn opt_fragment(&mut self, fragment: Option<&Fragment>, parent: Id, stack: Stack) {
        let frag = fragment.map(|f| self.fragment(f, parent, stack));
        self.nodes[parent].fragments.push(frag);
    }

    fn node(&mut self, node: &Node, parent: Id, stack: Stack) -> Option<Id> {
        match node {
            Node::Text(_) | Node::Comment(_) => None,
            Node::Interpolation(i) => {
                if i.kind != InterpolationKind::AtRender {
                    return None;
                }
                let id = self.push(Kind::RenderTag, Some(parent));
                let callee = with_expression(self.source, i.expression_range, |e| {
                    let call = match unwrap(e) {
                        Expression::ChainExpression(chain) => match &chain.expression {
                            oxc_ast::ast::ChainElement::CallExpression(call) => Some(&**call),
                            _ => None,
                        },
                        Expression::CallExpression(call) => Some(&**call),
                        _ => None,
                    };
                    call.and_then(|c| match unwrap(&c.callee) {
                        Expression::Identifier(id) => Some(id.name.to_string()),
                        _ => None,
                    })
                })
                .flatten();
                self.renderers.push(Renderer::Render {
                    id,
                    callee,
                    at: i.range.start,
                });
                Some(id)
            }
            Node::Element(el) => {
                let kind = if el.name == "title" && stack.in_head {
                    Kind::Other
                } else if el.name == "slot" && !stack.in_shadowroot {
                    Kind::SlotElement
                } else {
                    Kind::RegularElement
                };
                let id = self.push(kind, Some(parent));
                self.nodes[id].name = el.name.to_string();
                self.nodes[id].name_lower = el.name.to_lowercase();
                // The analysis moves dynamic `<textarea>` content into a
                // `value` attribute and empties the element
                // (`RegularElement.js`).
                let textarea_value = (kind == Kind::RegularElement
                    && el.name == "textarea"
                    && !self.custom_renderer)
                    .then(|| self.textarea_value(&el.children))
                    .flatten();
                if kind == Kind::RegularElement {
                    self.elements.push(id);
                    self.nodes[id].attributes = self.attributes(&el.attributes);
                }
                if let Some(value) = textarea_value {
                    self.nodes[id].attributes.push(value);
                    return Some(id);
                }
                let mut inner = stack;
                if kind == Kind::RegularElement {
                    inner.in_head = false;
                    if el
                        .attributes
                        .iter()
                        .any(|a| attribute_name(a) == Some("shadowrootmode"))
                    {
                        inner.in_shadowroot = true;
                    }
                }
                self.opt_fragment(Some(&el.children), id, inner);
                Some(id)
            }
            Node::Component(c) => {
                let id = self.push(Kind::Component, Some(parent));
                self.component(id, &c.attributes, &c.children, stack, false);
                Some(id)
            }
            Node::SvelteElement(se) => {
                let kind = match se.kind {
                    SvelteElementKind::Element => Kind::SvelteElement,
                    SvelteElementKind::Component => Kind::SvelteComponent,
                    SvelteElementKind::SelfRef => Kind::SvelteSelf,
                    SvelteElementKind::Head => Kind::SvelteHead,
                    _ => Kind::Other,
                };
                let id = self.push(kind, Some(parent));
                match kind {
                    Kind::SvelteComponent | Kind::SvelteSelf => {
                        // The parser takes `<svelte:component this>` out of
                        // the attributes, so it is no prop.
                        let attributes = if kind == Kind::SvelteComponent {
                            without_first_this(&se.attributes)
                        } else {
                            se.attributes.clone()
                        };
                        self.component(id, &attributes, &se.children, stack, true);
                    }
                    _ => {
                        let mut inner = stack;
                        if kind == Kind::SvelteElement {
                            self.nodes[id].name = "svelte:element".to_string();
                            self.nodes[id].name_lower = "svelte:element".to_string();
                            self.elements.push(id);
                            // The parser takes `this` out of the attributes.
                            let attributes = without_first_this(&se.attributes);
                            self.nodes[id].attributes = self.attributes(&attributes);
                        }
                        if kind == Kind::SvelteHead {
                            inner.in_head = true;
                        }
                        self.opt_fragment(Some(&se.children), id, inner);
                    }
                }
                Some(id)
            }
            Node::IfBlock(block) => {
                let id = self.push(Kind::IfBlock, Some(parent));
                self.opt_fragment(Some(&block.consequent), id, stack);
                // `{:else if}` is an `{#if}` alone in the alternate.
                let mut current = id;
                for arm in &block.elseif_arms {
                    let frag = self.push(Kind::Fragment, Some(current));
                    self.nodes[current].fragments.push(Some(frag));
                    let inner = self.push(Kind::IfBlock, Some(frag));
                    self.nodes[frag].nodes.push(inner);
                    self.opt_fragment(Some(&arm.body), inner, stack);
                    current = inner;
                }
                self.opt_fragment(block.alternate.as_ref(), current, stack);
                Some(id)
            }
            Node::EachBlock(block) => {
                let id = self.push(Kind::EachBlock, Some(parent));
                self.opt_fragment(Some(&block.body), id, stack);
                self.opt_fragment(block.alternate.as_ref(), id, stack);
                Some(id)
            }
            Node::AwaitBlock(block) => {
                let id = self.push(Kind::AwaitBlock, Some(parent));
                self.opt_fragment(block.pending.as_ref(), id, stack);
                self.opt_fragment(block.then_branch.as_ref().map(|t| &t.body), id, stack);
                self.opt_fragment(block.catch_branch.as_ref().map(|c| &c.body), id, stack);
                Some(id)
            }
            Node::KeyBlock(block) => {
                let id = self.push(Kind::KeyBlock, Some(parent));
                self.opt_fragment(Some(&block.body), id, stack);
                Some(id)
            }
            Node::SnippetBlock(block) => {
                let id = self.push(Kind::SnippetBlock, Some(parent));
                self.snippets
                    .push((id, crate::scope::snippet_name_range(block, self.source)));
                self.opt_fragment(Some(&block.body), id, stack);
                Some(id)
            }
        }
    }

    /// The compiler's `visit_component`: which snippets the component
    /// may render.
    fn component(
        &mut self,
        id: Id,
        attributes: &[Attribute],
        children: &Fragment,
        stack: Stack,
        svelte_tag: bool,
    ) {
        let mut inner = stack;
        if !svelte_tag {
            inner.in_head = false;
        }
        self.opt_fragment(Some(children), id, inner);
        let mut props = Vec::new();
        for attribute in attributes {
            match attribute {
                Attribute::Spread(_) => props.push(None),
                Attribute::Directive(d) if d.kind == DirectiveKind::Bind => props.push(None),
                Attribute::Shorthand(s) => {
                    props.push(Some((Prop::Identifier(s.name.to_string()), s.range.start)));
                }
                Attribute::Expression(e) => {
                    props.push(Some((self.prop(e.expression_range), e.range.start)));
                }
                Attribute::Plain(p) => {
                    if let Some(value) = &p.value
                        && let [
                            AttrValuePart::Expression {
                                expression_range, ..
                            },
                        ] = value.parts.as_slice()
                    {
                        props.push(Some((self.prop(*expression_range), p.range.start)));
                    }
                }
                _ => {}
            }
        }
        let frag = self.nodes[id].fragments[0];
        let children = frag
            .map(|f| {
                self.nodes[f]
                    .nodes
                    .iter()
                    .copied()
                    .filter(|&n| self.nodes[n].kind == Kind::SnippetBlock)
                    .collect()
            })
            .unwrap_or_default();
        self.renderers.push(Renderer::Component {
            id,
            props,
            children,
        });
    }

    fn prop(&self, range: Range) -> Prop {
        with_expression(self.source, range, |e| match unwrap(e) {
            Expression::Identifier(id) => Prop::Identifier(id.name.to_string()),
            Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_) => Prop::Literal,
            _ => Prop::Unknown,
        })
        .unwrap_or(Prop::Unknown)
    }

    fn resolve_snippets(&mut self, scopes: Option<&ScopeTree>) {
        let snippet_of = |name: &str, at: u32| -> (bool, Option<Id>) {
            let Some(tree) = scopes else {
                return (true, None);
            };
            let Some(binding) = tree
                .resolve(tree.innermost_template_scope_at(at), name)
                .map(|id| tree.binding(id))
            else {
                return (true, None);
            };
            let is_snippet = matches!(binding.initial, InitialKind::SnippetBlock);
            let snippet = is_snippet
                .then(|| {
                    self.snippets
                        .iter()
                        .find(|(_, range)| *range == Some(binding.range))
                        .map(|(id, _)| *id)
                })
                .flatten();
            let resolved = binding.declaration_kind == DeclarationKind::Import
                || matches!(
                    binding.kind,
                    BindingKind::Prop | BindingKind::RestProp | BindingKind::BindableProp
                )
                || is_snippet;
            (resolved, snippet)
        };
        let all: Vec<Id> = self.snippets.iter().map(|(id, _)| *id).collect();
        let mut links: Vec<(Id, Vec<Id>)> = Vec::new();
        for renderer in &self.renderers {
            let (id, mut snippets, resolved) = match renderer {
                Renderer::Render { id, callee, at } => match callee {
                    Some(name) => {
                        let (resolved, snippet) = snippet_of(name, *at);
                        (*id, snippet.into_iter().collect::<Vec<_>>(), resolved)
                    }
                    None => (*id, Vec::new(), false),
                },
                Renderer::Component {
                    id,
                    props,
                    children,
                } => {
                    let mut resolved = true;
                    let mut snippets = Vec::new();
                    for prop in props {
                        match prop {
                            None => resolved = false,
                            Some((Prop::Identifier(name), at)) => {
                                let (r, snippet) = snippet_of(name, *at);
                                resolved &= r;
                                snippets.extend(snippet);
                            }
                            Some((Prop::Literal, _)) => {}
                            Some((Prop::Unknown, _)) => resolved = false,
                        }
                    }
                    if resolved {
                        snippets.extend(children.iter().copied());
                    }
                    (*id, snippets, resolved)
                }
            };
            if !resolved {
                snippets = all.clone();
            }
            let mut unique = Vec::new();
            for s in snippets {
                if !unique.contains(&s) {
                    unique.push(s);
                }
            }
            links.push((id, unique));
        }
        for (id, snippets) in links {
            for &snippet in &snippets {
                if !self.nodes[snippet].sites.contains(&id) {
                    self.nodes[snippet].sites.push(id);
                }
            }
            self.nodes[id].snippets = snippets;
        }
    }

    fn attributes(&self, attributes: &[Attribute]) -> Vec<Attr> {
        attributes.iter().map(|a| self.attribute(a)).collect()
    }

    /// The `value` attribute the analysis makes of a `<textarea>`'s
    /// content when it is more than one node or not plain text: its
    /// chunks are the content's text (a leading newline stripped) and
    /// expressions. `None` when the content stays as it is.
    fn textarea_value(&self, children: &Fragment) -> Option<Attr> {
        let nodes = &children.nodes;
        if nodes.is_empty() || (nodes.len() == 1 && matches!(nodes[0], Node::Text(_))) {
            return None;
        }
        let value = if self.queried.contains("value") {
            let chunks: Vec<Option<Vec<String>>> = nodes
                .iter()
                .enumerate()
                .map(|(i, node)| match node {
                    Node::Text(t) => {
                        let raw = t.range.slice(self.source);
                        let raw = if i == 0 {
                            raw.strip_prefix("\r\n")
                                .or_else(|| raw.strip_prefix('\n'))
                                .unwrap_or(raw)
                        } else {
                            raw
                        };
                        Some(vec![
                            crate::html_decode::decode_character_references(raw, true).into_owned(),
                        ])
                    }
                    Node::Interpolation(i) if i.kind == InterpolationKind::Expression => {
                        with_expression(self.source, i.expression_range, |e| {
                            possible_values(e, false)
                        })
                        .flatten()
                    }
                    _ => None,
                })
                .collect();
            AttrValue::Values(combinations(&chunks))
        } else {
            AttrValue::Unread
        };
        Some(Attr::Plain {
            name: "value".to_string(),
            name_lower: "value".to_string(),
            value,
        })
    }

    fn attribute(&self, attribute: &Attribute) -> Attr {
        let (name, range_value) = match attribute {
            Attribute::Spread(_) => return Attr::Spread,
            Attribute::Directive(d) => {
                return match d.kind {
                    DirectiveKind::Bind => Attr::Bind(d.name.to_string()),
                    DirectiveKind::Class => Attr::Class(d.name.to_string()),
                    DirectiveKind::Style => Attr::Style,
                    _ => Attr::Other,
                };
            }
            Attribute::Attach(_) | Attribute::Comment(_) => return Attr::Other,
            Attribute::Shorthand(s) => (&s.name, None),
            Attribute::Expression(e) => (&e.name, None),
            Attribute::Plain(p) => (&p.name, Some(&p.value)),
        };
        let name_lower = name.to_lowercase();
        if !self.queried.contains(&name_lower) {
            return Attr::Plain {
                name: name.to_string(),
                name_lower,
                value: AttrValue::Unread,
            };
        }
        let is_class = name_lower == "class";
        let possible = |range: Range| {
            with_expression(self.source, range, |e| possible_values(e, is_class)).flatten()
        };
        let decoded = |range: &Range| {
            crate::html_decode::decode_character_references(range.slice(self.source), true)
                .into_owned()
        };
        let value = match (attribute, range_value) {
            // `{name}` is the identifier `name`: its values are unknown.
            (Attribute::Shorthand(_), _) => AttrValue::Values(None),
            (Attribute::Expression(e), _) => {
                AttrValue::Values(combinations(&[possible(e.expression_range)]))
            }
            (_, Some(None)) | (_, None) => AttrValue::True,
            (_, Some(Some(v))) => match v.parts.as_slice() {
                [] => AttrValue::Text(String::new()),
                [AttrValuePart::Text { range }] => AttrValue::Text(decoded(range)),
                parts => {
                    let chunks: Vec<Option<Vec<String>>> = parts
                        .iter()
                        .map(|part| match part {
                            AttrValuePart::Text { range } => Some(vec![decoded(range)]),
                            AttrValuePart::Expression {
                                expression_range, ..
                            } => possible(*expression_range),
                        })
                        .collect();
                    AttrValue::Values(combinations(&chunks))
                }
            },
        };
        Attr::Plain {
            name: name.to_string(),
            name_lower,
            value,
        }
    }
}

/// The attributes the parser leaves on `<svelte:component>` and
/// `<svelte:element>`: it takes out the first `this` (`element.js`).
fn without_first_this(attributes: &[Attribute]) -> Vec<Attribute> {
    let mut out = attributes.to_vec();
    if let Some(at) = out.iter().position(|a| attribute_name(a) == Some("this")) {
        out.remove(at);
    }
    out
}

fn attribute_name(attribute: &Attribute) -> Option<&str> {
    match attribute {
        Attribute::Plain(p) => Some(&p.name),
        Attribute::Expression(e) => Some(&e.name),
        Attribute::Shorthand(s) => Some(&s.name),
        _ => None,
    }
}

/// Read the expression at `range`, as the compiler holds it once the
/// TypeScript nodes are gone.
fn with_expression<R>(
    source: &str,
    range: Range,
    f: impl FnOnce(&Expression<'_>) -> R,
) -> Option<R> {
    let text = source.get(range.start as usize..range.end as usize)?;
    let alloc = Allocator::default();
    let source_type = SourceType::default()
        .with_module(true)
        .with_typescript(true);
    let expr = oxc_parser::Parser::new(&alloc, text, source_type)
        .parse_expression()
        .ok()?;
    Some(f(&expr))
}

/// The expression without parentheses (acorn keeps none) and the
/// TypeScript wrappers the compiler removes before analysis.
fn unwrap<'e, 'a>(mut e: &'e Expression<'a>) -> &'e Expression<'a> {
    loop {
        e = match e {
            Expression::ParenthesizedExpression(p) => &p.expression,
            Expression::TSAsExpression(x) => &x.expression,
            Expression::TSSatisfiesExpression(x) => &x.expression,
            Expression::TSNonNullExpression(x) => &x.expression,
            Expression::TSTypeAssertion(x) => &x.expression,
            Expression::TSInstantiationExpression(x) => &x.expression,
            _ => return e,
        };
    }
}

/// A value `gather_possible_values` collects: a string, or one of the
/// falsy values it adds for an unknown left side of `&&`.
#[derive(Debug, Clone, PartialEq)]
enum Value {
    Str(String),
    False,
    NaN,
    Zero,
}

impl Value {
    fn is_falsy(&self) -> bool {
        match self {
            Value::Str(s) => s.is_empty(),
            _ => true,
        }
    }

    fn into_string(self) -> String {
        match self {
            Value::Str(s) => s,
            Value::False => "false".to_string(),
            Value::NaN => "NaN".to_string(),
            Value::Zero => "0".to_string(),
        }
    }
}

#[derive(Default)]
struct Values {
    unknown: bool,
    values: Vec<Value>,
}

impl Values {
    fn add(&mut self, value: Value) {
        if !self.values.contains(&value) {
            self.values.push(value);
        }
    }
}

/// The compiler's `get_possible_values` for an expression chunk.
fn possible_values(e: &Expression<'_>, is_class: bool) -> Option<Vec<String>> {
    let mut set = Values::default();
    gather(e, is_class, &mut set, false);
    if set.unknown {
        return None;
    }
    Some(set.values.into_iter().map(Value::into_string).collect())
}

fn gather(e: &Expression<'_>, is_class: bool, set: &mut Values, nested: bool) {
    if set.unknown {
        return;
    }
    let e = unwrap(e);
    if let Some(literal) = literal_string(e) {
        set.add(Value::Str(literal));
        return;
    }
    match e {
        Expression::ConditionalExpression(c) => {
            gather(&c.consequent, is_class, set, nested);
            gather(&c.alternate, is_class, set, nested);
        }
        Expression::LogicalExpression(l) => {
            if l.operator == oxc_syntax::operator::LogicalOperator::And {
                // Only a falsy left side can be the value.
                let mut left = Values::default();
                gather(&l.left, is_class, &mut left, nested);
                let keeps_falsy = !is_class || !nested;
                if left.unknown {
                    if keeps_falsy {
                        set.add(Value::Str(String::new()));
                        set.add(Value::False);
                        set.add(Value::NaN);
                        set.add(Value::Zero);
                    }
                } else if keeps_falsy {
                    for value in left.values {
                        if value.is_falsy() {
                            set.add(value);
                        }
                    }
                }
                gather(&l.right, is_class, set, nested);
            } else {
                gather(&l.left, is_class, set, nested);
                gather(&l.right, is_class, set, nested);
            }
        }
        Expression::ArrayExpression(a) if is_class => {
            for element in &a.elements {
                match element {
                    ArrayExpressionElement::Elision(_) => {}
                    ArrayExpressionElement::SpreadElement(_) => set.unknown = true,
                    other => {
                        if let Some(expr) = other.as_expression() {
                            gather(expr, is_class, set, true);
                        }
                    }
                }
            }
        }
        Expression::ObjectExpression(o) if is_class => {
            for property in &o.properties {
                let key = match property {
                    ObjectPropertyKind::ObjectProperty(p) => static_key(&p.key),
                    ObjectPropertyKind::MethodProperty(m) => static_key(&m.key),
                    ObjectPropertyKind::SpreadProperty(_) => None,
                };
                match key {
                    Some(key) => set.add(Value::Str(key)),
                    None => set.unknown = true,
                }
            }
        }
        _ => set.unknown = true,
    }
}

/// The name a non-computed key gives its property.
fn static_key(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
        PropertyKey::StaticStringLiteral(s) => Some(s.value.display().to_string()),
        PropertyKey::StaticNumericLiteral(n) => Some(js_number(n.value)),
        PropertyKey::StaticBigIntLiteral(b) => Some(b.value.to_string()),
        _ => None,
    }
}

/// `String(node.value)` of a literal.
fn literal_string(e: &Expression<'_>) -> Option<String> {
    Some(match e {
        Expression::StringLiteral(s) => s.value.display().to_string(),
        Expression::NumericLiteral(n) => js_number(n.value),
        Expression::BooleanLiteral(b) => b.value.to_string(),
        Expression::NullLiteral(_) => "null".to_string(),
        Expression::BigIntLiteral(b) => b.value.to_string(),
        Expression::RegExpLiteral(r) => format!("/{}/{}", r.regex.pattern.text, r.regex.flags),
        _ => return None,
    })
}

/// JavaScript's `String(number)` for the values a literal can hold.
fn js_number(n: f64) -> String {
    if n.is_infinite() {
        return "Infinity".to_string();
    }
    // `-0` prints as `0` in JavaScript.
    if n == 0.0 {
        return "0".to_string();
    }
    // Rust's `Display` writes the shortest digits that read back as `n`,
    // as JavaScript's `String(n)` does, in positional notation.
    if n.fract() == 0.0 && n.abs() < 1e21 {
        return format!("{n}");
    }
    let s = format!("{n}");
    if n.abs() >= 1e21 || (n != 0.0 && n.abs() < 1e-6) {
        let e = format!("{n:e}");
        return match e.split_once('e') {
            Some((m, exp)) if !exp.starts_with('-') => format!("{m}e+{exp}"),
            _ => e,
        };
    }
    s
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
pub(crate) fn combinations(chunks: &[Option<Vec<String>>]) -> Option<Vec<String>> {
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
