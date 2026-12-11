//! Template-scope pattern primitive — shared between analyze and lint.
//!
//! Both `analyze::walker` and `svn-lint::scope` walk the same
//! kind of binding pattern (each-block context, snippet params, let
//! directive payload, `{@const}` declarator) and reach the same
//! conclusions about which identifiers are bound. Each round of bug
//! fixes had to land in both — F5 (`{:then}`/`{:catch}` branch
//! isolation), G6 (`{@const}` retag boundary), G9 (array-rest
//! coverage). Both now go through a single primitive; this module
//! holds it: the leaf pattern walker that both crates call.
//!
//! ### What lives here today
//!
//! Phase 1 — pattern primitive:
//!
//! - [`BoundIdent`] — name + source span + `inside_rest` flag.
//! - [`PatternBindings`] — the helper's output: the bindings emitted
//!   in walk order, plus the default-value expression ranges that
//!   the caller is responsible for walking in PARENT scope (they're
//!   read-side, not declared).
//! - [`collect_pattern_bindings`] — pre-parsed-pattern entry point.
//!   Caller picks the right oxc wrapper for the construct it's
//!   handling (`(slice) => 0`, `let X;`, `function _(X) {}`) and
//!   passes the resulting `BindingPattern` plus an offset that
//!   translates oxc spans back to the original source.
//!
//! Phase 3 — scope-tracking walker:
//!
//! - [`ScopeKind`] — discriminator for each scope-introducing block.
//! - [`TemplateScopeVisitor`] — trait consumers implement to receive
//!   `enter_scope` / `leave_scope` / per-node `visit_*` calls.
//! - [`walk_with_visitor`] — drives recursion through the template
//!   AST and brackets every scope construct.
//! - [`extract_at_const_bindings`] — pulls every identifier introduced
//!   by a `{@const NAME = EXPR}` (or destructure form) interpolation body.
//!
//! ### Consumers
//!
//! - `analyze::walker::AnalyzeVisitor` — populates
//!   `TemplateSummary` (component instantiations, slot-defs, action
//!   attrs, bind-this, `{@const}` shadow).
//! - `svn-lint::scope::LintScopeVisitor` (Phase 4) — drives
//!   `TreeBuilder`'s declarations + reference-recording + control-
//!   flow tracking.

use oxc_ast::ast::BindingPattern;
use oxc_span::{GetSpan, Span};
use smol_str::SmolStr;
use svn_core::Range;
use svn_parser::{Component, Element, Fragment, Node, SvelteElement};

/// One identifier bound by a destructure / params / `{@const}` /
/// let-directive pattern. Coordinates are in the ORIGINAL source
/// (after the caller's parser-wrapper offset has been applied).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundIdent {
    pub name: SmolStr,
    pub range: Range,
    /// `true` when this identifier sits inside a rest element
    /// (`...rest` for objects; `[..., ...rest]` for arrays). Lint's
    /// `bind_invalid_each_rest` rule consumes the flag; analyze
    /// ignores it.
    pub inside_rest: bool,
    /// For bindings declared by a `let:NAME[={…}]` directive, this
    /// carries the segment chain (in slot-prop coordinates) from the
    /// containing `$$slot_def[slot_name]` value down to this binding.
    /// `None` everywhere else.
    ///
    /// Populated cases:
    /// - shorthand `let:foo` → `[Key("foo")]`.
    /// - alias `let:foo={bar}` → `[Key("foo")]` (single bare-ident
    ///   expression aliases the slot's `foo` value to `bar`).
    /// - destructure `let:foo={{a, b}}` → `[Key("foo"), Key("a")]`
    ///   for `a`, `[Key("foo"), Key("b")]` for `b`.
    /// - destructure rest `let:foo={{a, ...rest}}` → `[Key("foo"),
    ///   ObjectRest{siblings:["a"]}]` for `rest`.
    pub slot_key_path: Option<Vec<DestructureSeg>>,
    /// For bindings declared by a
    /// destructure pattern in `{#each items as PATTERN}`,
    /// `{:then PATTERN}`, or `{:catch PATTERN}`, this carries the
    /// segment chain INSIDE the iterated/awaited/caught value down
    /// to the leaf binding.
    ///
    /// Segments include `Key` (object property name or numeric array
    /// index) and `ObjectRest` (object-pattern rest, with the list
    /// of sibling keys consumed by other properties at that level).
    /// `None` for bare-identifier patterns (no destructure path
    /// needed) and for non-each/await/catch scopes.
    pub destructure_path: Option<Vec<DestructureSeg>>,
    /// `true` if this binding
    /// sits directly under an AssignmentPattern (`{ a = 1 }`'s `a`,
    /// `{:then v = 0}`'s `v`, etc.). The resolver wraps the
    /// projected type in `Exclude<…, undefined>` so the default
    /// narrows the optional slice — mirrors upstream's IIFE
    /// `(({ a = 1 }) => a)(source)` which TS narrows natively.
    pub has_default: bool,
    /// Source range of the default expression's RHS
    /// for any binding under an AssignmentPattern. The resolver
    /// extracts the text and unions a typeof-derived type into the
    /// projection (`Exclude<…, undefined> | <typeof default>`),
    /// matching upstream's fallback-typed IIFE narrowing. `None`
    /// for non-default bindings; the resolver also falls back to
    /// `Exclude`-only when the default's source can't be
    /// typeof-converted (complex expressions).
    pub default_value_range: Option<Range>,
    /// Source range of the OUTER destructure pattern
    /// the binding was extracted from (e.g. for
    /// `{#each items as { value = 42 }}` every binding under the
    /// pattern carries the range of `{ value = 42 }`). Lets the
    /// resolver emit upstream's `((PATTERN) => name)(value)` IIFE
    /// shape (`slot.ts:117`) when a default expression is too
    /// complex to convert to a type-level union — TS evaluates the
    /// destructure with the real default, preserving type fidelity
    /// for object/array/template-literal defaults that the
    /// `Exclude<…, undefined> | <typeof default>` approximation
    /// drops.
    ///
    /// Populated by `collect_pattern_bindings_from_slice` (every
    /// each-block / await-then / await-catch / let-directive /
    /// snippet pattern goes through it). `None` for bindings
    /// produced by `collect_pattern_bindings` directly (already-
    /// parsed `BindingPattern` with no enclosing source slice).
    pub pattern_source_range: Option<Range>,
}

/// Segment of a destructure projection chain. Each segment maps to a
/// type-level operation: `Key` is bracket access (`T[K]`),
/// `ObjectRest` is a `Omit<T, sibling1 | sibling2 | …>` wrap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DestructureSeg {
    /// Object property key or array-pattern numeric index. The
    /// SmolStr is rendered as `["name"]` in TS bracket notation.
    Key(SmolStr),
    /// Object-pattern rest (`{ a, b, ...rest }`'s `rest`). The
    /// `siblings` list captures the OTHER property names at the
    /// same destructure level — the leaf type is
    /// `Omit<parent, sibling1 | sibling2 | …>`.
    ///
    /// Each sibling is either `Static` (literal-known
    /// key, rendered as `"name"`) or `Typeof` (bare-ident computed
    /// key, rendered as `typeof <ident>`). Mixed siblings union into
    /// a single `Omit` exclusion.
    ObjectRest { siblings: Vec<ObjectRestSibling> },
    /// Array-pattern rest (`[a, b, ...tail]`'s
    /// `tail`). `skip` is the number of fixed elements that appeared
    /// BEFORE the rest. Rendered as
    /// `parent extends readonly [unknown, …, ...infer __svn_T] ? __svn_T : never`
    /// (with `skip` `unknown` placeholders). Works for tuples and
    /// — by TS narrowing `array[number]` through the conditional —
    /// also for variable-length arrays.
    ArrayRest { skip: u32 },
    /// Computed-key object-pattern entry whose
    /// key is a bare identifier (`{ [k]: v }`). The leaf type is
    /// `parent[typeof k]`. Non-bare-ident computed keys (e.g.
    /// `{ ['lit']: v }` is handled as plain `Key` since the literal
    /// is statically known; `{ [a + 1]: v }` falls back to no
    /// segment — the leaf inherits the parent path).
    KeyTypeof(SmolStr),
}

/// Kind of sibling captured in `ObjectRest.siblings`.
/// Static keys are known at synth time (static identifier or string
/// literal); Typeof keys are bare-ident computed keys whose value
/// is only knowable at type-check time. Both contribute to the
/// rest's `Omit<…, …>` exclusion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObjectRestSibling {
    Static(SmolStr),
    Typeof(SmolStr),
}

/// Output of [`collect_pattern_bindings`]. Bindings are emitted in
/// walk order — same order as the original recursive callers
/// declared them — so callers iterating sequentially produce
/// byte-equivalent results to the pre-helper recursion.
///
/// `default_value_ranges` carries the source spans of every
/// `AssignmentPattern`'s right-hand expression. These are NOT
/// declarations — the caller (lint) walks them as expressions in
/// the PARENT scope so a `{ a = b }` default's `b` resolves to a
/// parent binding rather than the just-declared `a`.
#[derive(Debug, Default, Clone)]
pub struct PatternBindings {
    pub bindings: Vec<BoundIdent>,
    pub default_value_ranges: Vec<Range>,
}

/// Walk a pre-parsed `BindingPattern` and return every identifier it
/// introduces, plus the source ranges of any default-value expressions
/// for the caller to walk separately.
///
/// `offset` translates oxc spans (relative to the wrapper-text the
/// caller parsed) back to the original source. For example, if the
/// caller wrapped a slice as `let X = 0;` (4 bytes of prefix) and
/// the pattern slice starts at byte 12 in the original source, the
/// offset is `12 - 4 = 8`.
///
/// `inside_rest` is the inherited flag — `false` at the root, set to
/// `true` when descending into a rest binding (`{ ...rest }` or
/// `[..., ...rest]`).
pub fn collect_pattern_bindings(pat: &BindingPattern<'_>, offset: i32) -> PatternBindings {
    let mut out = PatternBindings::default();
    let mut path: Vec<DestructureSeg> = Vec::new();
    walk(pat, offset, false, &mut path, &mut out);
    out
}

fn walk(
    pat: &BindingPattern<'_>,
    offset: i32,
    inside_rest: bool,
    // Segment chain from the
    // pattern root down to the current node, for typed projection
    // of each-block / await-block / catch-block destructure leaves.
    // Object property names land as `Key`, array-pattern indices
    // land as `Key("0")`/`Key("1")`/…, object-rest lands as
    // `ObjectRest { siblings }` capturing the other property names
    // at the same level. Non-each consumers ignore this.
    path: &mut Vec<DestructureSeg>,
    out: &mut PatternBindings,
) {
    match pat {
        BindingPattern::BindingIdentifier(id) => {
            let start = (id.span.start as i32 + offset).max(0) as u32;
            let end = (id.span.end as i32 + offset).max(0) as u32;
            let destructure_path = if path.is_empty() {
                None
            } else {
                Some(path.clone())
            };
            out.bindings.push(BoundIdent {
                name: SmolStr::from(id.name.as_str()),
                range: Range::new(start, end),
                inside_rest,
                slot_key_path: None,
                destructure_path,
                has_default: false,
                default_value_range: None,
                pattern_source_range: None,
            });
        }
        BindingPattern::ObjectPattern(op) => {
            // Collect sibling key info FIRST so the rest-leaf has the
            // full list to subtract.
            //   - static identifier / string literal       → Static
            //   - computed string-literal `['id']`         → Static
            //     (literal known at synth time)
            //   - computed bare ident `[k]`                → Typeof
            //     (resolves at type-check time)
            //   - computed non-static (`[a + 1]`)          → skipped
            //     (rest's Omit can't exclude it cleanly)
            let mut sibling_keys: Vec<ObjectRestSibling> = Vec::new();
            for prop in &op.properties {
                if prop.key.is_computed() {
                    match &prop.key {
                        oxc_ast::ast::PropertyKey::StringLiteral(s) => {
                            if let Some(key) = s.value.as_str() {
                                sibling_keys.push(ObjectRestSibling::Static(SmolStr::from(key)));
                            }
                        }
                        oxc_ast::ast::PropertyKey::Identifier(id) => {
                            sibling_keys
                                .push(ObjectRestSibling::Typeof(SmolStr::from(id.name.as_str())));
                        }
                        _ => {}
                    }
                } else {
                    match &prop.key {
                        oxc_ast::ast::PropertyKey::StaticIdentifier(id) => {
                            sibling_keys
                                .push(ObjectRestSibling::Static(SmolStr::from(id.name.as_str())));
                        }
                        oxc_ast::ast::PropertyKey::StaticStringLiteral(s) => {
                            if let Some(key) = s.value.as_str() {
                                sibling_keys.push(ObjectRestSibling::Static(SmolStr::from(key)));
                            }
                        }
                        _ => {}
                    }
                }
            }
            for prop in &op.properties {
                // Handle computed-key
                // forms.
                //   - bare-ident `{ [k]: v }`    → KeyTypeof(k)
                //     (project as `parent[typeof k]`)
                //   - string-literal `{ ['id']: v }` → Key('id')
                //     (literal known at synth time, equivalent to
                //     static)
                //   - other computed (`[a + 1]`) → no segment;
                //     leaf inherits parent path
                let pushed_seg = if prop.key.is_computed() {
                    match &prop.key {
                        oxc_ast::ast::PropertyKey::Identifier(id) => {
                            Some(DestructureSeg::KeyTypeof(SmolStr::from(id.name.as_str())))
                        }
                        oxc_ast::ast::PropertyKey::StringLiteral(s) => s
                            .value
                            .as_str()
                            .map(|key| DestructureSeg::Key(SmolStr::from(key))),
                        _ => None,
                    }
                } else {
                    match &prop.key {
                        oxc_ast::ast::PropertyKey::StaticIdentifier(id) => {
                            Some(DestructureSeg::Key(SmolStr::from(id.name.as_str())))
                        }
                        oxc_ast::ast::PropertyKey::StaticStringLiteral(s) => s
                            .value
                            .as_str()
                            .map(|key| DestructureSeg::Key(SmolStr::from(key))),
                        _ => None,
                    }
                };
                let pushed = if let Some(seg) = pushed_seg {
                    path.push(seg);
                    true
                } else {
                    false
                };
                walk(&prop.value, offset, inside_rest, path, out);
                if pushed {
                    path.pop();
                }
            }
            // Object-rest (`{ ...rest }`). Project the
            // rest binding via `Omit<parent, sibling1 | sibling2 | …>`
            // by pushing `ObjectRest { siblings }` onto the path.
            if let Some(rest) = &op.rest {
                path.push(DestructureSeg::ObjectRest {
                    siblings: sibling_keys,
                });
                walk(&rest.argument, offset, true, path, out);
                path.pop();
            }
        }
        BindingPattern::ArrayPattern(ap) => {
            let mut leading_count: u32 = 0;
            for (idx, elem) in ap.elements.iter().enumerate() {
                if let Some(elem) = elem {
                    path.push(DestructureSeg::Key(SmolStr::from(idx.to_string())));
                    walk(elem, offset, inside_rest, path, out);
                    path.pop();
                }
                leading_count = leading_count.saturating_add(1);
            }
            // Array-pattern rest
            // (`[head, ...tail]`'s `tail`) projects as a tuple-tail
            // extraction. `skip` = number of elements before the
            // rest (counts elisions too — `[, ...rest]` skips the
            // hole, matching the JS rest semantic).
            if let Some(rest) = &ap.rest {
                path.push(DestructureSeg::ArrayRest {
                    skip: leading_count,
                });
                walk(&rest.argument, offset, true, path, out);
                path.pop();
            }
        }
        BindingPattern::AssignmentPattern(asn) => {
            // The pattern's left side is the binding(s); the right
            // side is the default-value expression. Lint walks the
            // default in PARENT scope (refs resolve to outer
            // bindings), so we just emit its range and let the caller
            // decide.
            //
            // Track which leaves were
            // produced by THIS AssignmentPattern's left side so the
            // resolver can wrap each in `Exclude<…, undefined>`.
            // We mark only leaves added during this walk (record
            // bindings.len() before/after and flip has_default on
            // the new entries).
            let before_len = out.bindings.len();
            walk(&asn.left, offset, inside_rest, path, out);
            mark_default(out, before_len, asn.right.span(), offset);
        }
    }
}

/// Record a default value (`= right`) for the leaves added to `out`
/// since `before_len`, and its range for the caller to walk.
fn mark_default(out: &mut PatternBindings, before_len: usize, right_span: Span, offset: i32) {
    let start = (right_span.start as i32 + offset).max(0) as u32;
    let end = (right_span.end as i32 + offset).max(0) as u32;
    let default_range = Range::new(start, end);
    for b in out.bindings.iter_mut().skip(before_len) {
        b.has_default = true;
        // Store the default's range so the resolver can union
        // its typeof-derived type into the projected leaf.
        // Innermost-wins: a leaf already carrying a default
        // range came from a nested AssignmentPattern, whose
        // default is the more specific one — don't overwrite it
        // with this outer pattern's range.
        if b.default_value_range.is_none() {
            b.default_value_range = Some(default_range);
        }
    }
    out.default_value_ranges.push(default_range);
}

// =====================================================================
// Phase 3: scope-tracking walker.
//
// `walk_with_visitor` drives the recursion through Fragment/Node and
// hands per-node + per-scope work to a `TemplateScopeVisitor` impl.
// Both `analyze::walker::AnalyzeVisitor` and
// `svn-lint::scope::LintScopeVisitor` (Phase 4) consume it.
// =====================================================================

/// What kind of scope a `enter_scope` / `leave_scope` pair is
/// bracketing. Drives the visitor's per-kind binding-tagging
/// (lint maps Each/Snippet/LetDirective to different `BindingKind`s;
/// analyze ignores the discriminator).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    /// `walk_fragment` entry/exit. Used to bracket fragment-scoped
    /// constructs whose own scope has no per-tag closer (`{@const}`).
    Fragment,
    /// `{#each X as PAT [, INDEX] [(KEY)]}` body. Carries the
    /// `is_keyed` flag (for the index binding's `Static` vs
    /// `Template` kind in lint) and `has_index` (which tells the
    /// visitor whether the LAST entry in the bindings array passed
    /// to `enter_scope` is the index). `key_is_index` and
    /// `key_is_item` say whether the key is a bare identifier naming
    /// the index, or naming the item when the item is a bare
    /// identifier: the compiler keeps such an index `static`, and
    /// recreates such an item instead of updating it in place.
    Each {
        is_keyed: bool,
        has_index: bool,
        key_is_index: bool,
        key_is_item: bool,
    },
    /// `{:then PAT}` branch of `{#await}`.
    AwaitThen,
    /// `{:catch PAT}` branch of `{#await}`.
    AwaitCatch,
    /// `{#snippet name(PAT)}` body.
    Snippet,
    /// `<Comp let:foo>` / `<el let:foo>` — let-directive bindings on
    /// an element/component scope its children.
    LetDirective,
    // The kinds below are only produced for visitors that opt into
    // [`TemplateScopeVisitor::COMPILER_SCOPES`].
    /// A block's fragment (`{#if}` branches, `{#each}` fallback,
    /// `{#await}` pending body, `{#key}` body, snippet body, the root
    /// fragment): a non-porous child scope. `{#await}` then/catch
    /// bodies use `AwaitThen` / `AwaitCatch` instead.
    Block,
    /// A regular element, `<slot>`, `<svelte:element>` or
    /// `<svelte:fragment>`: a non-porous child scope holding the
    /// element's attributes, its `let:` bindings and its children.
    Element,
    /// The children fragment of an element-like node: a porous
    /// (block-like) child scope.
    ElementFragment,
    /// A component's default scope: its `let:` bindings (unless the
    /// component itself fills a named slot) and every child without
    /// a `slot="…"` attribute.
    ComponentDefault,
    /// A component child carrying a static `slot="…"` attribute. Its
    /// scope is a SIBLING of the enclosing [`ScopeKind::ComponentDefault`]
    /// scope (a child of the component's own parent scope), so it
    /// does not see the default `let:` bindings.
    ComponentSlot,
    /// The pattern of `{:then PATTERN}` / `{:catch PATTERN}`: a
    /// non-porous child of the await block's scope that declares the
    /// pattern's identifiers as plain bindings and holds the pattern's
    /// default-value expressions.
    AwaitValue,
}

/// Visitor invoked by [`walk_with_visitor`] at every scope boundary
/// and per-node site. Default impls are no-ops so consumers only
/// implement the methods they care about.
#[allow(unused_variables)]
pub trait TemplateScopeVisitor {
    /// Bracket scopes exactly the way the Svelte compiler's scope
    /// builder does (`phases/scope.js` `create_scopes`): every block
    /// fragment, element and component slot gets its own scope, an
    /// `{#each}` fallback resolves in the enclosing scope (visited before
    /// the block's own), pattern defaults inside the block's scope, and
    /// `let:` directive defaults are not walked.
    /// The default (`false`) keeps the svelte2tsx-shaped bracketing
    /// the overlay emit relies on.
    const COMPILER_SCOPES: bool = false;

    /// Compiler-scope mode only: declare `bindings` (a component's
    /// `let:` directives, when the component itself fills a named
    /// slot) into the CURRENT scope without opening a new one.
    fn declare_in_current_scope(&mut self, bindings: &[BoundIdent]) {}

    /// Called at fragment entry. The visitor brackets its scope-stack
    /// here so any `visit_at_const` push during the walk is truncated
    /// at fragment exit.
    fn enter_fragment(&mut self) {}
    fn leave_fragment(&mut self) {}

    /// Called when entering a scope-introducing block. `bindings`
    /// carries the identifiers the construct declares (per-pattern,
    /// in walk order).
    fn enter_scope(&mut self, kind: ScopeKind, bindings: &[BoundIdent], scope_range: Range) {}
    fn leave_scope(&mut self, kind: ScopeKind) {}

    /// Visited at element entry, BEFORE recursion into children. The
    /// visitor handles attribute-level work (`bind:`, `on:`, slot
    /// captures, action attrs) here. The walker handles let-directive
    /// scope-bracketing around the children.
    fn visit_element(&mut self, element: &Element) {}

    /// Visited at component entry, BEFORE recursion into children.
    /// Same role as `visit_element` but for `<Foo …>` instead of
    /// `<div …>`.
    fn visit_component(&mut self, component: &Component) {}

    /// Visited at `<svelte:element>` entry, BEFORE recursion. The
    /// dynamic-tag form behaves like an element for scope purposes.
    fn visit_svelte_element(&mut self, element: &SvelteElement) {}

    /// Visited at each-block entry, BEFORE the each-scope is entered.
    /// Analyze increments `summary.each_block_count` here.
    fn visit_each_block(&mut self, block: &svn_parser::EachBlock) {}

    /// Visited at if-block entry, BEFORE control-flow / expression
    /// walks. Lint walks branches' condition expressions at the
    /// walker-emitted `visit_expr` calls; this hook is reserved for
    /// future per-block work.
    fn visit_if_block(&mut self, block: &svn_parser::IfBlock) {}

    /// Visited at await-block entry, BEFORE control-flow / expression
    /// walks.
    fn visit_await_block(&mut self, block: &svn_parser::AwaitBlock) {}

    /// Visited once the pending branch of an await block has been
    /// walked, before its `{:then}` / `{:catch}` scopes are entered. A
    /// visitor that keeps per-block state from [`Self::visit_await_block`]
    /// for those scopes sets it again here: an await block nested in the
    /// pending branch has been visited in between.
    fn visit_await_branches(&mut self, block: &svn_parser::AwaitBlock) {}

    /// Visited at key-block entry, BEFORE control-flow / expression
    /// walks.
    fn visit_key_block(&mut self, block: &svn_parser::KeyBlock) {}

    /// Visited at snippet-block entry, BEFORE the snippet scope is
    /// entered.
    fn visit_snippet_block(&mut self, block: &svn_parser::SnippetBlock) {}

    /// Walk an expression at `range` in the CURRENT scope context
    /// (the visitor decides which scope from its own state — for
    /// lint, that's `ctx.scope`). Default no-op; lint implements via
    /// `walk_expr_range`. Walker calls this for: `{#if}` and elseif
    /// condition ranges, `{#each}` outer expression + key, `{#await}`
    /// expression, `{#key}` expression, and any `{EXPR}`
    /// interpolation that's not `{@const …}`.
    fn visit_expr(&mut self, range: Range) {}

    /// A plain `{EXPR}` tag in a fragment (not `{@html}`, `{@render}`,
    /// `{@debug}` or an attribute value): where the compiler accepts a
    /// bare `$inspect(...)`. Defaults to [`Self::visit_expr`].
    fn visit_expression_tag(&mut self, range: Range) {
        self.visit_expr(range);
    }

    /// The iterable of an `{#each}` block, walked like any expression
    /// unless the visitor needs what the block knows about it.
    fn visit_each_expression(&mut self, block: &svn_parser::EachBlock) {
        self.visit_expr(block.expression_range);
    }

    /// Bracket entry into a control-flow block (`{#if}` / `{#each}` /
    /// `{#await}` / `{#key}`). Lint's `TemplateCtx.in_control_flow`
    /// flips `true` between these calls; analyze ignores them.
    fn enter_control_flow(&mut self) {}
    fn leave_control_flow(&mut self) {}

    /// `{@const NAME = EXPR}` interpolation. Walker passes the full
    /// expression range (the body slice between `{@const ` and `}`)
    /// for visitors that re-parse the body themselves (lint re-parses
    /// as `let X = EXPR;` to handle destructure patterns + initialiser
    /// walking). `bound_names` is the full identifier list extracted
    /// from the pattern — bare-identifier form yields one name;
    /// destructure form (`{@const { a, b } = X}`) yields all
    /// identifiers in walk order. Analyze's shadow tracking pushes
    /// every name; lint ignores the list and re-parses for
    /// declarations.
    fn visit_at_const(&mut self, bound_names: &[SmolStr], expr_range: Range) {}

    /// A text node of a fragment, in walk order.
    fn visit_text(&mut self, range: Range) {}
}

/// Drive the visitor over a template fragment. Handles all
/// scope-introducing constructs (`{#each}`, `{#snippet}`, await
/// then/catch, `<… let:foo>`) by parsing the binding pattern,
/// calling `enter_scope(kind, bindings)`, recursing children, then
/// `leave_scope(kind)`. The visitor is responsible for all per-node
/// domain work via `visit_element` / `visit_component` /
/// `visit_svelte_element` / `visit_at_const`.
pub fn walk_with_visitor<V: TemplateScopeVisitor>(
    fragment: &Fragment,
    source: &str,
    visitor: &mut V,
) {
    if V::COMPILER_SCOPES {
        // The root fragment is a Fragment node like any other: the
        // compiler gives it a child of the template scope.
        compiler::walk_block_fragment(fragment, fragment.range, source, visitor);
    } else {
        walk_fragment_inner(fragment, source, visitor);
    }
}

fn walk_fragment_inner<V: TemplateScopeVisitor>(
    fragment: &Fragment,
    source: &str,
    visitor: &mut V,
) {
    visitor.enter_fragment();
    for node in &fragment.nodes {
        walk_node_inner(node, source, visitor);
    }
    visitor.leave_fragment();
}

fn walk_node_inner<V: TemplateScopeVisitor>(node: &Node, source: &str, visitor: &mut V) {
    match node {
        Node::Element(e) => {
            visitor.visit_element(e);
            walk_element_children(&e.attributes, &e.children, source, visitor);
        }
        Node::Component(c) => {
            visitor.visit_component(c);
            walk_element_children(&c.attributes, &c.children, source, visitor);
        }
        Node::SvelteElement(s) => {
            visitor.visit_svelte_element(s);
            walk_element_children(&s.attributes, &s.children, source, visitor);
        }
        Node::IfBlock(b) => {
            visitor.visit_if_block(b);
            // Outer condition walks in the parent's `in_control_flow`
            // (it's the discriminator deciding control flow, not yet
            // inside it). Mirrors existing lint walker:
            //   walk_expr(condition_range)   <- parent control-flow
            //   in_control_flow = true
            //   walk consequent / arms / alternate
            //   in_control_flow = saved
            visitor.visit_expr(b.condition_range);
            visitor.enter_control_flow();
            walk_fragment_inner(&b.consequent, source, visitor);
            for arm in &b.elseif_arms {
                // Elseif conditions walk INSIDE the in_control_flow
                // bracket (matches existing lint behaviour).
                visitor.visit_expr(arm.condition_range);
                walk_fragment_inner(&arm.body, source, visitor);
            }
            if let Some(alt) = &b.alternate {
                walk_fragment_inner(alt, source, visitor);
            }
            visitor.leave_control_flow();
        }
        Node::EachBlock(b) => {
            visitor.visit_each_block(b);
            // Outer expression walks in the PARENT scope, in the
            // parent's `in_control_flow` (it's the iterable, outside
            // the each-block's body).
            visitor.visit_each_expression(b);
            // `{#each X as item, i (key)}`. `item` and `i` enter
            // scope for the body. Pattern in `context_range` may be a
            // destructure; index is always a bare identifier.
            // Bindings convention: context entries first, index last
            // when present (consumers gate on `has_index`).
            let mut bindings: Vec<BoundIdent> = Vec::new();
            let mut defaults: Vec<Range> = Vec::new();
            let mut has_index = false;
            let mut is_keyed = false;
            let mut key_range: Option<Range> = None;
            if let Some(as_clause) = &b.as_clause {
                if let Some(ctx) = as_clause.context_range {
                    let context = collect_pattern_bindings_from_slice(source, ctx);
                    bindings.extend(context.bindings);
                    defaults.extend(context.default_value_ranges);
                }
                if let Some(idx) = &as_clause.index_range {
                    let i = collect_pattern_bindings_from_slice(source, *idx);
                    bindings.extend(i.bindings);
                    defaults.extend(i.default_value_ranges);
                    has_index = true;
                }
                if let Some(k) = as_clause.key_range {
                    key_range = Some(k);
                    is_keyed = true;
                }
            }
            let (key_is_index, key_is_item) = each_key_shape(source, b.as_clause.as_ref());
            // Default-value expressions walk in the PARENT scope,
            // BEFORE entering the each-block's child scope — matches
            // upstream's `{ a = b }` semantics where `b` resolves to
            // a parent binding, not the just-declared `a`.
            for default in &defaults {
                visitor.visit_expr(*default);
            }
            visitor.enter_scope(
                ScopeKind::Each {
                    is_keyed,
                    has_index,
                    key_is_index,
                    key_is_item,
                },
                &bindings,
                b.body.range,
            );
            // Key expression walks in the CHILD scope (key may
            // reference the each binding) but in the PARENT's
            // `in_control_flow` — same as the outer expression.
            if let Some(k) = key_range {
                visitor.visit_expr(k);
            }
            // Body recursion is the first site that sees
            // `in_control_flow = true`.
            visitor.enter_control_flow();
            walk_fragment_inner(&b.body, source, visitor);
            visitor.leave_scope(ScopeKind::Each {
                is_keyed,
                has_index,
                key_is_index,
                key_is_item,
            });
            if let Some(alt) = &b.alternate {
                // `{:else}` walks in the parent scope but stays
                // INSIDE the `in_control_flow` bracket — matches
                // existing lint behaviour where `saved` restores
                // only after the alternate.
                walk_fragment_inner(alt, source, visitor);
            }
            visitor.leave_control_flow();
        }
        Node::AwaitBlock(b) => {
            visitor.visit_await_block(b);
            // Awaited expression walks in the parent's
            // `in_control_flow` (the promise is resolved outside
            // the body).
            visitor.visit_expr(b.expression_range);
            visitor.enter_control_flow();
            if let Some(p) = &b.pending {
                walk_fragment_inner(p, source, visitor);
            }
            visitor.visit_await_branches(b);
            if let Some(t) = &b.then_branch {
                let pb = match &t.context_range {
                    Some(r) => collect_pattern_bindings_from_slice(source, *r),
                    None => PatternBindings::default(),
                };
                for default in &pb.default_value_ranges {
                    visitor.visit_expr(*default);
                }
                visitor.enter_scope(ScopeKind::AwaitThen, &pb.bindings, t.body.range);
                walk_fragment_inner(&t.body, source, visitor);
                visitor.leave_scope(ScopeKind::AwaitThen);
            }
            if let Some(c) = &b.catch_branch {
                let pb = match &c.context_range {
                    Some(r) => collect_pattern_bindings_from_slice(source, *r),
                    None => PatternBindings::default(),
                };
                for default in &pb.default_value_ranges {
                    visitor.visit_expr(*default);
                }
                visitor.enter_scope(ScopeKind::AwaitCatch, &pb.bindings, c.body.range);
                walk_fragment_inner(&c.body, source, visitor);
                visitor.leave_scope(ScopeKind::AwaitCatch);
            }
            visitor.leave_control_flow();
        }
        Node::KeyBlock(b) => {
            visitor.visit_key_block(b);
            // Key expression walks in the parent's `in_control_flow`.
            visitor.visit_expr(b.expression_range);
            visitor.enter_control_flow();
            walk_fragment_inner(&b.body, source, visitor);
            visitor.leave_control_flow();
        }
        Node::SnippetBlock(b) => {
            visitor.visit_snippet_block(b);
            let pb = if b.parameters_range.start < b.parameters_range.end {
                collect_pattern_bindings_from_slice(source, b.parameters_range)
            } else {
                PatternBindings::default()
            };
            for default in &pb.default_value_ranges {
                visitor.visit_expr(*default);
            }
            visitor.enter_scope(ScopeKind::Snippet, &pb.bindings, b.body.range);
            walk_fragment_inner(&b.body, source, visitor);
            visitor.leave_scope(ScopeKind::Snippet);
        }
        Node::Interpolation(i)
            if matches!(
                i.kind,
                svn_parser::InterpolationKind::AtConst
                    | svn_parser::InterpolationKind::DeclConst
                    | svn_parser::InterpolationKind::DeclLet
            ) =>
        {
            // Walker emits the FULL bound-names list (handles both
            // bare-identifier and destructure forms — see
            // `extract_at_const_bindings`) AND the full expression
            // range (used by lint to re-parse for initialiser
            // walking and binding declarations). Svelte 5 declaration
            // tags (`{const}` / `{let}`) introduce template-scope
            // bindings exactly like `{@const}`, so they share this arm.
            let names = extract_at_const_bindings(i, source);
            visitor.visit_at_const(&names, i.expression_range);
        }
        Node::Interpolation(i) => {
            // Plain `{EXPR}` — walk the body as an expression in the
            // current scope.
            if i.kind == svn_parser::InterpolationKind::Expression {
                visitor.visit_expression_tag(i.expression_range);
            } else {
                visitor.visit_expr(i.expression_range);
            }
        }
        // Leaf nodes — no children, no scope, nothing for the visitor.
        Node::Text(t) => visitor.visit_text(t.range),
        Node::Comment(_) => {}
    }
}

/// The [`TemplateScopeVisitor::COMPILER_SCOPES`] walk. Mirrors the
/// template visitors of the compiler's `create_scopes`
/// (`phases/scope.js`): `Fragment` → a child scope (porous when the
/// fragment belongs to an element-like node), `RegularElement` /
/// `SlotElement` / `SvelteElement` / `SvelteFragment` → a child scope
/// for attributes and children, `Component` → a default scope plus a
/// sibling scope per `slot="…"` child, `EachBlock` → one scope for
/// the context, key, body and fallback, `AwaitBlock` → a value scope
/// per pattern, `SnippetBlock` → a parameter scope.
mod compiler {
    use super::*;

    pub(super) fn walk_block_fragment<V: TemplateScopeVisitor>(
        fragment: &Fragment,
        range: Range,
        source: &str,
        visitor: &mut V,
    ) {
        visitor.enter_scope(ScopeKind::Block, &[], range);
        walk_nodes(fragment, source, visitor);
        visitor.leave_scope(ScopeKind::Block);
    }

    fn walk_nodes<V: TemplateScopeVisitor>(fragment: &Fragment, source: &str, visitor: &mut V) {
        visitor.enter_fragment();
        for node in &fragment.nodes {
            walk_node(node, source, visitor);
        }
        visitor.leave_fragment();
    }

    fn walk_element_fragment<V: TemplateScopeVisitor>(
        children: &Fragment,
        source: &str,
        visitor: &mut V,
    ) {
        visitor.enter_scope(ScopeKind::ElementFragment, &[], children.range);
        walk_nodes(children, source, visitor);
        visitor.leave_scope(ScopeKind::ElementFragment);
    }

    /// `let:` bindings of an element-like node. The compiler's
    /// `LetDirective` visitor never walks the directive expression,
    /// so default values inside a destructure are dropped here.
    fn let_bindings(attrs: &[svn_parser::Attribute], source: &str) -> Vec<BoundIdent> {
        collect_let_directive_bindings(attrs, source).bindings
    }

    /// Element-like nodes with their own scope (`SvelteFragment`
    /// visitor): attributes, `let:` bindings and children all live in
    /// it.
    fn walk_scoped_element<V: TemplateScopeVisitor>(
        attrs: &[svn_parser::Attribute],
        children: &Fragment,
        range: Range,
        source: &str,
        visitor: &mut V,
        visit_attrs: impl FnOnce(&mut V),
    ) {
        visitor.enter_scope(ScopeKind::Element, &let_bindings(attrs, source), range);
        visit_attrs(visitor);
        walk_element_fragment(children, source, visitor);
        visitor.leave_scope(ScopeKind::Element);
    }

    /// `Component` / `SvelteComponent` / `SvelteSelf`: attributes in
    /// the current scope (the caller visits them first), then the
    /// default scope and one sibling scope per `slot="…"` child. The
    /// children are visited directly — no fragment scope.
    fn walk_component_children<V: TemplateScopeVisitor>(
        attrs: &[svn_parser::Attribute],
        children: &Fragment,
        source: &str,
        visitor: &mut V,
    ) {
        let lets = let_bindings(attrs, source);
        let self_slotted = static_slot_name(attrs, source).is_some();
        if self_slotted {
            visitor.declare_in_current_scope(&lets);
        }
        let default_bindings: &[BoundIdent] = if self_slotted { &[] } else { &lets };
        visitor.enter_scope(
            ScopeKind::ComponentDefault,
            default_bindings,
            children.range,
        );
        visitor.enter_fragment();
        for child in &children.nodes {
            if let Some(range) = slotted_child_range(child, source) {
                visitor.enter_scope(ScopeKind::ComponentSlot, &[], range);
                walk_node(child, source, visitor);
                visitor.leave_scope(ScopeKind::ComponentSlot);
            } else {
                walk_node(child, source, visitor);
            }
        }
        visitor.leave_fragment();
        visitor.leave_scope(ScopeKind::ComponentDefault);
    }

    /// The range of `node` when it is an element-like node carrying a
    /// static `slot="…"` attribute (the compiler's `determine_slot`).
    fn slotted_child_range(node: &Node, source: &str) -> Option<Range> {
        use svn_parser::SvelteElementKind as K;
        let (attrs, range) = match node {
            Node::Element(e) => (&e.attributes, e.range),
            Node::Component(c) => (&c.attributes, c.range),
            Node::SvelteElement(s)
                if matches!(s.kind, K::Element | K::Fragment | K::SelfRef | K::Component) =>
            {
                (&s.attributes, s.range)
            }
            _ => return None,
        };
        static_slot_name(attrs, source).map(|_| range)
    }

    /// The value of a `slot` attribute whose value is exactly one text
    /// chunk (`is_text_attribute`); an empty quoted value counts.
    fn static_slot_name<'s>(attrs: &[svn_parser::Attribute], source: &'s str) -> Option<&'s str> {
        use svn_parser::ast::{AttrValuePart, Attribute};
        attrs.iter().find_map(|a| {
            let Attribute::Plain(p) = a else {
                return None;
            };
            if p.name != "slot" {
                return None;
            }
            let value = p.value.as_ref()?;
            match value.parts.as_slice() {
                [] if value.quoted => Some(""),
                [AttrValuePart::Text { range }] => {
                    source.get(range.start as usize..range.end as usize)
                }
                _ => None,
            }
        })
    }

    fn walk_node<V: TemplateScopeVisitor>(node: &Node, source: &str, visitor: &mut V) {
        use svn_parser::SvelteElementKind as K;
        match node {
            Node::Element(e) => {
                walk_scoped_element(&e.attributes, &e.children, e.range, source, visitor, |v| {
                    v.visit_element(e)
                });
            }
            Node::Component(c) => {
                visitor.visit_component(c);
                walk_component_children(&c.attributes, &c.children, source, visitor);
            }
            Node::SvelteElement(s) => match s.kind {
                K::SelfRef | K::Component => {
                    visitor.visit_svelte_element(s);
                    walk_component_children(&s.attributes, &s.children, source, visitor);
                }
                K::Element | K::Fragment => {
                    walk_scoped_element(
                        &s.attributes,
                        &s.children,
                        s.range,
                        source,
                        visitor,
                        |v| v.visit_svelte_element(s),
                    );
                }
                // `<svelte:head>`, `<svelte:window>`, `<svelte:boundary>`
                // … have no scope visitor: only their (porous) fragment
                // gets one.
                K::Window | K::Document | K::Body | K::Head | K::Options | K::Boundary => {
                    visitor.visit_svelte_element(s);
                    walk_element_fragment(&s.children, source, visitor);
                }
            },
            Node::IfBlock(b) => {
                visitor.visit_if_block(b);
                visitor.visit_expr(b.condition_range);
                visitor.enter_control_flow();
                walk_block_fragment(&b.consequent, b.consequent.range, source, visitor);
                // `{:else if}` parses as an `IfBlock` inside the
                // previous branch's alternate fragment, so each arm's
                // condition sits in a scope nested under the previous
                // alternate scope.
                for arm in &b.elseif_arms {
                    let alt_range = Range::new(arm.condition_range.start, b.range.end);
                    visitor.enter_scope(ScopeKind::Block, &[], alt_range);
                    visitor.visit_expr(arm.condition_range);
                    walk_block_fragment(&arm.body, arm.body.range, source, visitor);
                }
                if let Some(alt) = &b.alternate {
                    walk_block_fragment(alt, alt.range, source, visitor);
                }
                for _ in &b.elseif_arms {
                    visitor.leave_scope(ScopeKind::Block);
                }
                visitor.leave_control_flow();
            }
            Node::EachBlock(b) => {
                visitor.visit_each_block(b);
                visitor.visit_each_expression(b);
                // The compiler visits the `{:else}` fallback right after
                // the iterable, in the enclosing scope: the each block's
                // own scope (its context and index) comes after.
                if let Some(alt) = &b.alternate {
                    visitor.enter_control_flow();
                    walk_block_fragment(alt, alt.range, source, visitor);
                    visitor.leave_control_flow();
                }
                let mut bindings: Vec<BoundIdent> = Vec::new();
                let mut defaults: Vec<Range> = Vec::new();
                let mut has_index = false;
                let mut key_range: Option<Range> = None;
                if let Some(as_clause) = &b.as_clause {
                    if let Some(ctx) = as_clause.context_range {
                        let context = collect_pattern_bindings_from_slice(source, ctx);
                        bindings.extend(context.bindings);
                        defaults.extend(context.default_value_ranges);
                    }
                    if let Some(idx) = &as_clause.index_range {
                        let i = collect_pattern_bindings_from_slice(source, *idx);
                        bindings.extend(i.bindings);
                        has_index = true;
                    }
                    key_range = as_clause.key_range;
                }
                let (key_is_index, key_is_item) = each_key_shape(source, b.as_clause.as_ref());
                let kind = ScopeKind::Each {
                    is_keyed: key_range.is_some(),
                    has_index,
                    key_is_index,
                    key_is_item,
                };
                visitor.enter_scope(kind, &bindings, b.range);
                for default in &defaults {
                    visitor.visit_expr(*default);
                }
                if let Some(k) = key_range {
                    visitor.visit_expr(k);
                }
                visitor.enter_control_flow();
                walk_nodes(&b.body, source, visitor);
                visitor.leave_control_flow();
                visitor.leave_scope(kind);
            }
            Node::AwaitBlock(b) => {
                visitor.visit_await_block(b);
                visitor.visit_expr(b.expression_range);
                visitor.enter_control_flow();
                if let Some(p) = &b.pending {
                    walk_block_fragment(p, p.range, source, visitor);
                }
                visitor.visit_await_branches(b);
                let branches = [
                    b.then_branch
                        .as_ref()
                        .map(|t| (ScopeKind::AwaitThen, t.context_range, &t.body)),
                    b.catch_branch
                        .as_ref()
                        .map(|c| (ScopeKind::AwaitCatch, c.context_range, &c.body)),
                ];
                for (kind, context_range, body) in branches.into_iter().flatten() {
                    let pb = match context_range {
                        Some(r) => collect_pattern_bindings_from_slice(source, r),
                        None => PatternBindings::default(),
                    };
                    visitor.enter_scope(kind, &pb.bindings, body.range);
                    walk_nodes(body, source, visitor);
                    visitor.leave_scope(kind);
                    if let Some(r) = context_range {
                        visitor.enter_scope(ScopeKind::AwaitValue, &pb.bindings, r);
                        for default in &pb.default_value_ranges {
                            visitor.visit_expr(*default);
                        }
                        visitor.leave_scope(ScopeKind::AwaitValue);
                    }
                }
                visitor.leave_control_flow();
            }
            Node::KeyBlock(b) => {
                visitor.visit_key_block(b);
                visitor.visit_expr(b.expression_range);
                visitor.enter_control_flow();
                walk_block_fragment(&b.body, b.body.range, source, visitor);
                visitor.leave_control_flow();
            }
            Node::SnippetBlock(b) => {
                visitor.visit_snippet_block(b);
                let pb = if b.parameters_range.start < b.parameters_range.end {
                    collect_pattern_bindings_from_slice(source, b.parameters_range)
                } else {
                    PatternBindings::default()
                };
                visitor.enter_scope(ScopeKind::Snippet, &pb.bindings, b.range);
                for default in &pb.default_value_ranges {
                    visitor.visit_expr(*default);
                }
                walk_block_fragment(&b.body, b.body.range, source, visitor);
                visitor.leave_scope(ScopeKind::Snippet);
            }
            Node::Interpolation(i)
                if matches!(
                    i.kind,
                    svn_parser::InterpolationKind::AtConst
                        | svn_parser::InterpolationKind::DeclConst
                        | svn_parser::InterpolationKind::DeclLet
                ) =>
            {
                let names = extract_at_const_bindings(i, source);
                visitor.visit_at_const(&names, i.expression_range);
            }
            Node::Interpolation(i) if i.kind == svn_parser::InterpolationKind::Expression => {
                visitor.visit_expression_tag(i.expression_range);
            }
            Node::Interpolation(i) => visitor.visit_expr(i.expression_range),
            Node::Text(t) => visitor.visit_text(t.range),
            Node::Comment(_) => {}
        }
    }
}

/// Drive an element-like node's body: visitor handles attributes
/// inside its `visit_element` / `visit_component` /
/// `visit_svelte_element` (called by the caller before this); walker
/// brackets the let-directive scope around the children.
///
/// Skips `enter_scope` entirely when the element has no let-directives
/// — preserves byte-equivalent behaviour against the pre-Phase-3 lint
/// walker, which only created a child scope when `has_let` was true.
fn walk_element_children<V: TemplateScopeVisitor>(
    attrs: &[svn_parser::Attribute],
    children: &Fragment,
    source: &str,
    visitor: &mut V,
) {
    let LetDirectiveScope {
        bindings: let_bindings,
        defaults: let_defaults,
    } = collect_let_directive_bindings(attrs, source);
    // Default-value expressions inside let-directive patterns
    // (`<Comp let:item={{ x = outer }}>`) walk in the PARENT scope
    // BEFORE entering the let-directive child scope — refs like
    // `outer` resolve to a parent binding, not the just-declared
    // `x`. Mirrors each-block / snippet-param default-value
    // handling in `walk_node_inner`.
    for default in &let_defaults {
        visitor.visit_expr(*default);
    }
    if let_bindings.is_empty() {
        walk_fragment_inner(children, source, visitor);
    } else {
        visitor.enter_scope(ScopeKind::LetDirective, &let_bindings, children.range);
        walk_fragment_inner(children, source, visitor);
        visitor.leave_scope(ScopeKind::LetDirective);
    }
}

/// Output of [`collect_let_directive_bindings`]: bindings to declare
/// in the let-directive child scope, plus default-value expression
/// ranges that the caller walks in PARENT scope before entering the
/// child scope.
struct LetDirectiveScope {
    bindings: Vec<BoundIdent>,
    defaults: Vec<Range>,
}

/// The part of an `{#each}` iterable svelte2tsx compares with the
/// item's name: from where the expression's node starts to where
/// `getEnd` ends it.
///
/// The compiler's node leaves out parentheses around the expression,
/// so `(items)` is `items`. An expression wrapped in `!`, `as T` or
/// `satisfies T` ends at the expression it wraps (one level), so
/// `maybe!` compares equal to an item named `maybe`. If the text does
/// not parse, the range as given.
pub fn each_expression_name_range(source: &str, range: Range) -> Range {
    let Some(slice) = source.get(range.start as usize..range.end as usize) else {
        return range;
    };
    let lead = (slice.len() - slice.trim_start().len()) as u32;
    let alloc = oxc_allocator::Allocator::default();
    let wrapped = format!("({})", slice.trim());
    let parsed = svn_parser::parse_script_body(&alloc, &wrapped, svn_parser::ScriptLang::Ts);
    use oxc_ast::ast::{Expression, Statement};
    let Some(Statement::ExpressionStatement(es)) = parsed.program.body.first() else {
        return range;
    };
    if parsed.panicked {
        return range;
    }
    let expr = es.expression.without_parentheses();
    let end = match expr {
        Expression::TSAsExpression(e) => e.expression.span().end,
        Expression::TSSatisfiesExpression(e) => e.expression.span().end,
        Expression::TSNonNullExpression(e) => e.expression.span().end,
        other => other.span().end,
    };
    // Positions in `wrapped` are one past those in the trimmed slice.
    let at = |position: u32| range.start + lead + position - 1;
    Range::new(at(expr.span().start), at(end))
}

/// Parse a binding-pattern source slice (the `as` clause of
/// `{#each}`, an await branch's `{value}`, or a snippet's
/// `(p1, p2)` list) and return the bindings it declares plus any
/// default-value expression ranges, all in ORIGINAL source
/// coordinates.
///
/// Default-value ranges (e.g. the `expr` in `{ a = expr }`) are
/// emitted alongside the bindings so the caller — typically the
/// walker — can hand them to `visit_expr` in the PARENT scope
/// before entering the each/snippet/let-directive child scope. That
/// matches what the pre-Phase-4 lint walker did inline inside
/// `declare_each_pattern`'s `AssignmentPattern` arm.
///
/// Wrapper: `({trimmed}) => 0`. The `(` adds 1 byte of prefix in
/// the wrapped string, so the offset that translates oxc spans
/// back to original source = `range.start + trim_offset - 1`,
/// where `trim_offset` is the byte distance between `slice.start`
/// and `trimmed.start` (handles leading whitespace inside the
/// pattern slice).
/// Whether an `{#each}` block's key is a bare identifier naming its
/// index, and whether it is one naming its item (when the item is a
/// bare identifier): `(key_is_index, key_is_item)`.
fn each_key_shape(source: &str, as_clause: Option<&svn_parser::ast::EachAsClause>) -> (bool, bool) {
    let Some(clause) = as_clause else {
        return (false, false);
    };
    let identifier = |range: Option<Range>| {
        range
            .and_then(|r| source.get(r.start as usize..r.end as usize))
            .map(str::trim)
            .filter(|text| oxc_syntax::identifier::is_identifier_name(text))
    };
    let Some(key) = identifier(clause.key_range) else {
        return (false, false);
    };
    (
        identifier(clause.index_range) == Some(key),
        identifier(clause.context_range) == Some(key),
    )
}

fn collect_pattern_bindings_from_slice(source: &str, range: Range) -> PatternBindings {
    let start = range.start as usize;
    let end = range.end as usize;
    let Some(slice) = source.get(start..end) else {
        return PatternBindings::default();
    };
    let trimmed = slice.trim_start();
    let trim_byte_offset = slice.len() - trimmed.len();
    let trimmed = trimmed.trim_end();
    if trimmed.is_empty() {
        return PatternBindings::default();
    }
    let alloc = oxc_allocator::Allocator::default();
    let wrapped = format!("({trimmed}) => 0");
    let parsed = svn_parser::parse_script_body(&alloc, &wrapped, svn_parser::ScriptLang::Ts);
    if parsed.panicked {
        return PatternBindings::default();
    }
    use oxc_ast::ast::{Expression, Statement};
    let Some(stmt) = parsed.program.body.first() else {
        return PatternBindings::default();
    };
    let Statement::ExpressionStatement(es) = stmt else {
        return PatternBindings::default();
    };
    let Expression::ArrowFunctionExpression(arrow) = &es.expression else {
        return PatternBindings::default();
    };
    // Wrapper-relative oxc span at byte N → original source byte
    // `(range.start + trim_byte_offset) + (N - 1)` (1 = the `(` prefix).
    let offset = range.start as i32 + trim_byte_offset as i32 - 1;
    let mut out = PatternBindings::default();
    for param in &arrow.params.items {
        let pb = collect_pattern_bindings(&param.pattern, offset);
        let before_len = out.bindings.len();
        out.bindings.extend(pb.bindings);
        out.default_value_ranges.extend(pb.default_value_ranges);
        // oxc keeps a parameter's own default (`{#snippet row(x = y)}`)
        // beside its pattern, not as an AssignmentPattern in it.
        if let Some(default) = &param.initializer {
            mark_default(&mut out, before_len, default.span(), offset);
        }
    }
    // Stamp the OUTER pattern's source range on every
    // leaf binding so the resolver can emit upstream's
    // `((PATTERN) => name)(value)` IIFE shape (`slot.ts:117`) when a
    // default expression is too complex to convert to a type-level
    // union. Every leaf of one destructure shares the same pattern
    // source.
    for b in &mut out.bindings {
        b.pattern_source_range = Some(range);
    }
    out
}

/// Extract every `let:foo` / `let:foo={pattern}` binding from an
/// element's attribute list. Each binding becomes a `BoundIdent` so
/// `enter_scope(LetDirective, …)` can feed the same shape as
/// each-block / snippet pattern bindings.
///
/// Shorthand `let:foo` (no `={…}`) declares the directive name
/// itself; expression form `let:foo={x}` uses the expression slice
/// — usually a bare identifier (`x`) but may be a destructure
/// (`{a, b}` or `[x, y]`).
fn collect_let_directive_bindings(
    attrs: &[svn_parser::Attribute],
    source: &str,
) -> LetDirectiveScope {
    use svn_parser::{Attribute, Directive, DirectiveKind, DirectiveValue};
    let mut out = LetDirectiveScope {
        bindings: Vec::new(),
        defaults: Vec::new(),
    };
    let mut seen: Vec<SmolStr> = Vec::new();
    let push = |b: BoundIdent, out: &mut LetDirectiveScope, seen: &mut Vec<SmolStr>| {
        if !seen.iter().any(|n| n == &b.name) {
            seen.push(b.name.clone());
            out.bindings.push(b);
        }
    };
    for attr in attrs {
        let Attribute::Directive(Directive {
            kind: DirectiveKind::Let,
            name,
            value,
            range,
            ..
        }) = attr
        else {
            continue;
        };
        // Every binding declared by a let-
        // directive carries the directive name as its slot-key path
        // root. For shorthand and bare-identifier-alias forms, the
        // path is just `[directive_name]`; the local var name (the
        // BoundIdent's `name`) may differ from the directive name
        // (alias case `let:foo={bar}`) but both resolve to the SAME
        // slot prop. Destructure patterns leave `slot_key_path` at
        // None — see the field doc on BoundIdent.
        let directive_path: Vec<DestructureSeg> = vec![DestructureSeg::Key(name.clone())];
        match value {
            Some(DirectiveValue::Expression {
                expression_range, ..
            }) => {
                let pb = collect_pattern_bindings_from_slice(source, *expression_range);
                // Alias form `let:foo={bar}`: one plain identifier, no
                // destructure path, no default.
                let is_alias = pb.bindings.len() == 1
                    && pb.default_value_ranges.is_empty()
                    && pb.bindings[0].destructure_path.is_none();
                if pb.bindings.is_empty() {
                    // Empty expression — fall back to the directive name itself.
                    push(
                        BoundIdent {
                            name: name.clone(),
                            range: *range,
                            inside_rest: false,
                            slot_key_path: Some(directive_path.clone()),
                            destructure_path: None,
                            has_default: false,
                            default_value_range: None,
                            pattern_source_range: None,
                        },
                        &mut out,
                        &mut seen,
                    );
                } else if is_alias {
                    // Alias form `let:foo={bar}` — single bare-ident
                    // expression, no default value. Local var
                    // `bar` resolves to the slot's `foo` prop.
                    for mut b in pb.bindings {
                        b.slot_key_path = Some(directive_path.clone());
                        push(b, &mut out, &mut seen);
                    }
                } else {
                    // Destructure pattern (`let:foo={{a, b}}`,
                    // `let:foo={[x, y]}`, defaults like `{a = 1}`).
                    //
                    // Combine the directive
                    // name with each leaf's destructure path so the
                    // resolver projects through `[directive][...inner]`.
                    // Mirrors upstream `slot.ts:resolveDestructuring
                    // AssignmentForLet` (line 129), which wraps the
                    // destructure pattern around `getSingleSlotDef
                    // (component, slotName).${letNode.name}`. For
                    // `<Comp let:foo={{a}}>`, `a` resolves to
                    // `__SvnComponentSlots[…][slot]['foo']['a']`.
                    for mut b in pb.bindings {
                        let mut combined = directive_path.clone();
                        if let Some(inner) = &b.destructure_path {
                            combined.extend(inner.iter().cloned());
                        }
                        b.slot_key_path = Some(combined);
                        // The destructure_path is now subsumed into
                        // slot_key_path for let-directive bindings;
                        // clear it so the each/await resolver path
                        // doesn't double-apply (paranoia — visitor
                        // dispatches by ScopeKind already, but cheap
                        // and self-documenting).
                        b.destructure_path = None;
                        push(b, &mut out, &mut seen);
                    }
                    // Default-value expressions inside let-directive
                    // destructure patterns surface here so the walker
                    // can hand them to `visit_expr` in the PARENT
                    // scope before entering the let-directive child
                    // scope — see `walk_element_children`.
                    out.defaults.extend(pb.default_value_ranges);
                }
            }
            // Shorthand: `let:foo` declares `foo`.
            _ => push(
                BoundIdent {
                    name: name.clone(),
                    range: *range,
                    inside_rest: false,
                    slot_key_path: Some(directive_path),
                    destructure_path: None,
                    has_default: false,
                    default_value_range: None,
                    pattern_source_range: None,
                },
                &mut out,
                &mut seen,
            ),
        }
    }
    out
}

/// Pull every identifier introduced by a `{@const NAME = EXPR}` (or
/// `{@const { a, b } = EXPR}` / `{@const [x, ...rest] = EXPR}`)
/// interpolation body. Returns the names in walk order.
///
/// The body is re-parsed as `let <body>;` and run through the unified
/// pattern walker so analyze's shadow tracking picks the names up —
/// without this, a slot-attr after `{@const { a } = X}` would resolve
/// `a` against the wrong outer binding. Reading a bare name off the
/// text instead misread escaped (`a\u0062c`) and non-ASCII names.
pub fn extract_at_const_bindings(interp: &svn_parser::Interpolation, source: &str) -> Vec<SmolStr> {
    let start = interp.expression_range.start as usize;
    let end = interp.expression_range.end as usize;
    let Some(body) = source.get(start..end) else {
        return Vec::new();
    };
    // Wrapper prefix `let ` is 4 bytes; offset is irrelevant here
    // (analyze's consumer only reads names, not ranges).
    let wrapped = format!("let {body};");
    let alloc = oxc_allocator::Allocator::default();
    let parsed = svn_parser::parse_script_body(&alloc, &wrapped, svn_parser::ScriptLang::Ts);
    if parsed.panicked {
        return Vec::new();
    }
    use oxc_ast::ast::Statement;
    let Some(Statement::VariableDeclaration(vd)) = parsed.program.body.first() else {
        return Vec::new();
    };
    let Some(d) = vd.declarations.first() else {
        return Vec::new();
    };
    let pb = collect_pattern_bindings(&d.id, 0);
    pb.bindings.into_iter().map(|b| b.name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxc_allocator::Allocator;
    use svn_parser::{ScriptLang, parse_script_body};

    /// Parse `let <slice> = 0;`, walk the declarator's pattern, and
    /// hand the result to `f`. The closure form keeps the wrapped
    /// source alive for the parse's borrow lifetime — without it the
    /// returned `BindingPattern` would dangle.
    ///
    /// Offset is `-4` to match lint's `declare_each_context`: the
    /// `let ` prefix is 4 bytes and the pattern slice would be at
    /// byte 0 in the notional original source.
    fn with_pattern_bindings<R>(slice: &str, f: impl FnOnce(PatternBindings) -> R) -> R {
        let wrapped = format!("let {slice} = 0;");
        let alloc = Allocator::default();
        let parsed = parse_script_body(&alloc, &wrapped, ScriptLang::Ts);
        let stmt = parsed
            .program
            .body
            .first()
            .expect("expected at least one statement");
        let oxc_ast::ast::Statement::VariableDeclaration(vd) = stmt else {
            panic!("expected VariableDeclaration");
        };
        let d = vd.declarations.first().expect("one declarator");
        let pb = collect_pattern_bindings(&d.id, -4);
        f(pb)
    }

    fn names(pb: &PatternBindings) -> Vec<&str> {
        pb.bindings.iter().map(|b| b.name.as_str()).collect()
    }

    #[test]
    fn simple_identifier_emits_one_binding() {
        with_pattern_bindings("x", |pb| {
            assert_eq!(names(&pb), vec!["x"]);
            assert!(!pb.bindings[0].inside_rest);
            assert!(pb.default_value_ranges.is_empty());
        });
    }

    #[test]
    fn object_destructure_emits_each_property() {
        with_pattern_bindings("{ a, b, c }", |pb| {
            assert_eq!(names(&pb), vec!["a", "b", "c"]);
        });
    }

    #[test]
    fn object_rest_marks_rest_binding() {
        with_pattern_bindings("{ a, ...rest }", |pb| {
            assert_eq!(names(&pb), vec!["a", "rest"]);
            assert!(!pb.bindings[0].inside_rest);
            assert!(pb.bindings[1].inside_rest);
        });
    }

    #[test]
    fn array_rest_emits_tail_with_inside_rest_flag() {
        with_pattern_bindings("[head, ...tail]", |pb| {
            assert_eq!(names(&pb), vec!["head", "tail"]);
            assert!(!pb.bindings[0].inside_rest);
            assert!(pb.bindings[1].inside_rest);
        });
    }

    #[test]
    fn nested_object_inside_array_recurses() {
        with_pattern_bindings("[{ a, b }, c]", |pb| {
            assert_eq!(names(&pb), vec!["a", "b", "c"]);
        });
    }

    #[test]
    fn assignment_pattern_emits_binding_and_default_range() {
        with_pattern_bindings("{ a = 1 }", |pb| {
            assert_eq!(names(&pb), vec!["a"]);
            assert_eq!(pb.default_value_ranges.len(), 1);
        });
    }

    #[test]
    fn multiple_defaults_in_one_pattern_emit_in_order() {
        with_pattern_bindings("{ a = 1, b = 2, c }", |pb| {
            assert_eq!(names(&pb), vec!["a", "b", "c"]);
            assert_eq!(pb.default_value_ranges.len(), 2);
            assert!(pb.default_value_ranges[0].start < pb.default_value_ranges[1].start);
        });
    }

    #[test]
    fn ranges_translated_through_offset() {
        // Manual offset test — `let foo = 0;` puts `foo` at bytes
        // 4..7. With offset = 96, expect range 100..103 (mimics lint's
        // pattern slice starting at byte 100 in the original source).
        let wrapped = "let foo = 0;";
        let alloc = Allocator::default();
        let parsed = parse_script_body(&alloc, wrapped, ScriptLang::Ts);
        let oxc_ast::ast::Statement::VariableDeclaration(vd) = parsed.program.body.first().unwrap()
        else {
            panic!()
        };
        let d = vd.declarations.first().unwrap();
        let pb = collect_pattern_bindings(&d.id, 96);
        assert_eq!(pb.bindings[0].range, Range::new(100, 103));
    }

    #[test]
    fn rest_inside_nested_object_carries_flag() {
        // `{ outer: { inner, ...inner_rest } }` — `inner_rest` should
        // get inside_rest=true; `inner` should not.
        with_pattern_bindings("{ outer: { inner, ...inner_rest } }", |pb| {
            assert_eq!(names(&pb), vec!["inner", "inner_rest"]);
            assert!(!pb.bindings[0].inside_rest);
            assert!(pb.bindings[1].inside_rest);
        });
    }
}
