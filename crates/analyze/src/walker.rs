//! Template walker — produces the `TemplateSummary` from a parsed Fragment.
//!
//! Single AST walk that visits every node and dispatches to the relevant
//! collectors:
//!
//! - `use:` directives → register `__svn_action_attrs_N` in
//!   [`VoidRefRegistry`] (one per directive, counter shared workspace-wide
//!   per component).
//! - `bind:foo={getter, setter}` → register `__svn_bind_pair_N`.
//! - `bind:this={x}` where `x` is a simple identifier → record `x` as a
//!   bind-target. Emit later rewrites the matching `let x: T;` declaration
//!   in the script to `let x!: T;` so TypeScript's definite-assignment
//!   analysis doesn't flag closure reads (Svelte assigns asynchronously).
//! - Each block — counted; emit needs the count to generate unique loop
//!   binding names.
//!
//! This should ideally fuse with rune detection in a single visitor.
//! For now rune detection runs over the script AST (oxc) while template
//! walking is structural — different inputs, two passes. When we add a
//! `Visit` trait that bridges both, we'll fuse.

use smallvec::SmallVec;
use smol_str::SmolStr;
use svn_core::Range;
use svn_parser::{AttrValuePart, Fragment, Node};

use crate::void_refs::VoidRefRegistry;

/// Per-template summary populated during the walk.
#[derive(Debug, Default, Clone)]
pub struct TemplateSummary {
    /// Names (registered upstream) that need void-references emitted.
    pub void_refs: VoidRefRegistry,
    /// `bind:this={x}` targets where `x` is a simple identifier — eligible
    /// for the definite-assignment rewrite.
    pub bind_this_targets: SmallVec<BindThisTarget, 2>,
    /// Number of `{#each}` blocks encountered. Emit uses this to allocate
    /// unique iteration helpers.
    pub each_block_count: usize,
    /// Each `<Component prop1=... prop2=... />` instantiation we found,
    /// with enough info for emit to generate a `satisfies
    /// ComponentProps<typeof Component>` type-check that catches
    /// excess-property errors on the user's prop list.
    ///
    /// Components with directives (`bind:`, `on:`, `use:`, `class:`,
    /// `style:`, transitions, animations) or spreads are excluded — for
    /// those, the satisfies object would be incomplete in a way that
    /// would itself cause false positives. Component-prop checking for
    /// those shapes is a future expansion.
    pub component_instantiations: SmallVec<ComponentInstantiation, 4>,
    /// One entry per `use:ACTION={PARAMS}` directive encountered. Emit
    /// uses this to generate `__svn_ensure_action(ACTION(__svn_map_element_tag('TAG'), (PARAMS)))`
    /// — a real call that forces TypeScript to contextually type the
    /// PARAMS expression against `ACTION`'s declared second parameter.
    /// Without this, the params expression (often a callback whose
    /// destructure we want type-checked, e.g. `use:enhance={({formData}) => …}`)
    /// emits unanchored and every destructure silently passes as
    /// implicit `any`.
    pub action_directives: SmallVec<ActionDirective, 2>,
    /// True when any `<ChildComponent on:EVENT />` bare re-dispatch
    /// directive was seen (the `on:EVENT` form with no `={…}` value —
    /// event bubbling). Drives the default-export Props-widen path
    /// in emit: upstream svelte2tsx's event-handler emit for this
    /// shape produces
    /// `__sveltets_2_bubbleEventDef(__sveltets_2_instanceOf(<Child>).$$events_def, '<event>')`,
    /// which contains a `typeof import('./Child.svelte')` self-
    /// reference in Events-as-return. The circular type chain defeats
    /// generic inference in `__sveltets_2_with_any_event<Props, Events,
    /// …>`, falling back to the `Props = {}` default — effectively
    /// widening the exported component's Props to `{}`. Consumers
    /// then silently accept any object-literal `props`, skipping the
    /// TS2353 excess-prop + TS2322 per-field checks that a strict
    /// Props would fire.
    ///
    /// We mirror the effective behavior by emitting
    /// `Component<Record<string, any>>` for the default export
    /// whenever this flag is set, instead of the strict
    /// `Component<$$ComponentProps>` we'd otherwise use.
    pub has_bubbled_component_event: bool,
    /// `<slot {name}={expr}>` sites encountered, grouped by slot name
    /// (default = unnamed slot). Each entry maps the user's attribute
    /// `name` to the source TEXT of its expression. Emit consumes
    /// these to populate the `slots:` field of `$$render`'s return —
    /// upstream-style scope-resolved literal that flows the
    /// component's slot-prop types into `SvelteComponent<…, …, S>`.
    /// Consumer-side `<Comp let:foo>` then reads typed `foo` from
    /// `inst.$$slot_def[slotName].foo`.
    ///
    /// Identifiers that the walker saw as let-bound or each-bound at
    /// the slot site (i.e. shadowed by a template-scope binding) are
    /// SKIPPED from the attrs map — emitting them at module scope
    /// would resolve them to the wrong (module-scope) declaration.
    /// Skipped names fall through to `any` on the consumer side
    /// (matches the pre-port placeholder behavior). Closing those
    /// cases properly needs the full SlotHandler scope-rewrite port
    /// (see `design/slot_handler/PLAN.md`); this minimal version
    /// targets the Sankey-style case where slot attrs reference
    /// module-scope locals only.
    pub slot_defs: Vec<SlotDef>,
    /// Bare `on:NAME` directives (no `={…}` value) seen on real DOM
    /// elements and on `<svelte:body>` / `<svelte:window>`. At runtime
    /// these forward the native DOM event up to a parent listener; at
    /// type-check time the consumer's `<Child on:NAME={cb}>` should
    /// see the DOM event type (`MouseEvent`, `KeyboardEvent`, …)
    /// rather than `CustomEvent<any>`.
    ///
    /// Emit consumes this list to project a raw DOM-event map
    /// (`{ "click": HTMLElementEventMap["click"], … }`) and
    /// intersects it with the wrapped dispatcher-detail map to form
    /// the FINAL `$$Events` alias. The per-entry `scope` selects the
    /// right event map (`HTMLElementEventMap` / `HTMLBodyElementEventMap`
    /// / `WindowEventMap`) — mirrors upstream svelte2tsx's
    /// `__sveltets_2_mapElementEvent('click')` /
    /// `__sveltets_2_mapBodyEvent` / `__sveltets_2_mapWindowEvent`
    /// dispatch in `event-handler.ts:63-72`.
    ///
    /// Bare `on:NAME` on a `<Component>` does NOT land here — that
    /// path goes through `has_bubbled_component_event` (different
    /// upstream emit, different consumer effect). `<svelte:document>`
    /// is intentionally NOT mapped: upstream svelte2tsx's
    /// `event-handler.ts` only handles Body / Window
    /// (`DocumentEventMap` is omitted there too).
    ///
    /// Names appear in walk order with no dedup — the caller
    /// dedupes when projecting (a duplicate key in a TS object type
    /// is fine but noisy).
    pub bubbled_dom_events: SmallVec<BubbledDomEvent, 2>,
    /// Bare `<Child on:NAME />` directives on components — each
    /// re-dispatches Child's NAME event up to the wrapper's own
    /// consumers. Reviewer follow-up #2: pre-fix the walker only
    /// flagged `has_bubbled_component_event` and recorded the local
    /// `$on(...)` for child-event-name validation, but the wrapper's
    /// own `$$Events` surface didn't carry the bubbled name —
    /// consumers of the wrapper saw nothing.
    ///
    /// Emit projects each entry into `events_alias_body` via
    /// `__SvnComponentEvents<typeof <component_root>>["<name>"]`.
    /// Mirrors upstream svelte2tsx's
    /// `__sveltets_2_bubbleEventDef(__sveltets_2_instanceOf(<Comp>).$$events_def, '<name>')`
    /// projection in `event-handler.ts:55-60`.
    ///
    /// Walk-order preserved; emit dedupes by name.
    pub bubbled_component_events: Vec<BubbledComponentEvent>,
}

/// One bare `<Child on:NAME />` directive — the wrapper's
/// `$$Events` surface should carry NAME with Child's declared event
/// type. Captured in walk order; emit dedupes and projects.
#[derive(Debug, Clone)]
pub struct BubbledComponentEvent {
    pub event_name: SmolStr,
    /// Source-text of the component identifier (or dotted form like
    /// `UI.Dropdown`). Used in emit's `typeof <root>` reference; if
    /// it's a `<svelte:component>` expression (`(<expr>)`), emit falls
    /// back to `Record<string, any>` for the event type (matches
    /// upstream's any-fallback for dynamic components). `<svelte:self>`
    /// never records one: bubbling its own events is a no-op.
    pub component_root: SmolStr,
    /// Source-byte position of the directive (start of the
    /// `on:NAME` token). Used by emit to merge DOM + component
    /// bubbles in source order with last-wins dedup, matching
    /// upstream's `EventHandler.bubbledEvents.set(...)` semantics.
    pub position: u32,
    /// The directive is on a `<svelte:component>`, whose tag name
    /// svelte2tsx writes where the component goes.
    pub on_svelte_component: bool,
}

/// Source-element kind for a bubbled `on:NAME` directive — drives the
/// TS event-map name in the `$$Events` projection. Mirrors upstream
/// svelte2tsx `event-handler.ts:63-72`'s switch on the element node
/// type (`Element` / `Body` / `Window`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BubbledDomEventScope {
    /// Regular DOM element (`<button on:click>`) — emit projects
    /// via `HTMLElementEventMap[NAME]`.
    Element,
    /// `<svelte:body on:click>` — emit projects via
    /// `WindowEventMap[NAME]` (mirrors upstream svelte2tsx's odd
    /// shim convention where `__sveltets_2_mapBodyEvent` returns
    /// `WindowEventMap[K]` — see `svelte-shims.d.ts:185-190`).
    SvelteBody,
    /// `<svelte:window on:resize>` — emit projects via
    /// `HTMLBodyElementEventMap[NAME]` (same upstream-internal
    /// swap as `SvelteBody`).
    SvelteWindow,
}

/// One bare `on:NAME` directive captured for the `$$Events` synth.
#[derive(Debug, Clone)]
pub struct BubbledDomEvent {
    /// Event name without the `on:` prefix (e.g. `click`).
    pub name: SmolStr,
    /// Which event-map the projection draws from.
    pub scope: BubbledDomEventScope,
    /// Source-byte position of the directive (start of the
    /// `on:NAME` token). Used by emit to merge DOM + component
    /// bubbles in source order with last-wins dedup, matching
    /// upstream's `EventHandler.bubbledEvents.set(...)` semantics.
    pub position: u32,
}

/// Expression-text source for one slot attr.
#[derive(Debug, Clone)]
pub enum SlotAttrExpr {
    /// `name={expr}` — emit reads `&source[range]` at splice time
    /// (saves a per-expression heap copy through the analyze
    /// summary).
    Range(Range),
    /// `{name}` shorthand — the bare identifier IS the expression
    /// text. Stored inline as `SmolStr` so we don't recompute the
    /// inner-identifier range from the outer `{name}` range.
    Shorthand(SmolStr),
    /// `name="literal"` quoted text value (no interpolations) —
    /// emits as a TS string literal in the slot-def. Mirrors
    /// upstream svelte2tsx's `SlotHandler` literal-attr branch.
    Literal(String),
    /// Resolved expression — analyze rewrote the user's
    /// scope-shadowed identifier to a scope-independent form (e.g.
    /// `__SvnEachItem<typeof items>` for an `{#each items as item}`
    /// reference). Two flavors:
    ///
    /// - `Value(s)` → emit splices `(s)` — for value expressions.
    /// - `Type(s)` → emit splices `undefined as any as (s)` — for
    ///   type assertions where no value lives in scope.
    ///
    /// Stage 2 of the SlotHandler port — the each/await resolver
    /// uses this for bindings that don't need the upstream
    /// `__svn_instanceOf` shim. Let-forwarded bindings (Stage 4)
    /// emit `Type("__SvnComponentSlots<typeof C>['default']['name']")`.
    Resolved(ResolvedSlotExpr),
}

/// Output form of a resolved slot-attr expression — see the
/// `Resolved` variant of [`SlotAttrExpr`].
#[derive(Debug, Clone)]
pub enum ResolvedSlotExpr {
    /// A real value expression. Emit writes `(s)`.
    Value(String),
    /// A type assertion. Emit writes `undefined as any as (s)`.
    Type(String),
}

/// One `<slot [name="X"] [attr1={expr1}] [attr2]>` site captured for
/// emit-side `slots:` literal generation.
#[derive(Debug, Clone)]
pub struct SlotDef {
    /// Slot name from `name="X"`; `"default"` when omitted.
    pub slot_name: SmolStr,
    /// Slot attributes in walk order. Attrs whose leading identifier
    /// is shadowed AND can't be resolved through the active scope
    /// (no upstream-equivalent rewrite available) are omitted —
    /// emitting them at module scope would resolve to the wrong
    /// declaration, and a value-fallback would propagate `any`
    /// silently. Stage 2+ of the SlotHandler port progressively
    /// reduces what gets dropped.
    pub attrs: Vec<SlotAttr>,
}

/// One `<slot>` attribute — either a named prop or a spread.
#[derive(Debug, Clone)]
pub enum SlotAttr {
    /// `name={expr}` / `{name}` / `name="lit"` / a resolved attr.
    Prop {
        name: SmolStr,
        expr: SlotAttrExpr,
        /// A `{expr}` value as svelte2tsx's `SlotHandler.resolveExpression`
        /// writes it (see
        /// [`crate::slot_attr_rewrite::upstream_resolve_expression`]), for
        /// the content mapper.
        upstream: Option<String>,
    },
    /// `{...expr}` — spread of an object's properties. Stage 3 of
    /// the SlotHandler port wires this through; for now nothing
    /// produces it (`collect_slot_def` skips spreads).
    Spread { expr: SlotAttrExpr },
}

/// One `use:NAME={PARAMS}` directive site. Populated by the template
/// walker; consumed by emit to produce the upstream-shaped call:
///
/// ```ts
/// const __svn_action_<index> = __svn_ensure_action(
///     <action_name>(__svn_map_element_tag('<tag_name>'), (<params_range>))
/// );
/// ```
#[derive(Debug, Clone)]
pub struct ActionDirective {
    /// The N in `__svn_action_<N>` — shared counter with the
    /// `__svn_action_attrs_<N>` void-ref registration so the two
    /// synthesized names stay aligned per directive.
    pub index: usize,
    /// The action's identifier (e.g. `enhance`). Actions in Svelte
    /// must be simple local identifiers — no dotted / computed forms
    /// at the directive site.
    pub action_name: SmolStr,
    /// Parent element's tag (e.g. `form`, `div`). `None` for
    /// `<svelte:element>` where the tag is runtime-dynamic — emit
    /// falls back to the generic `HTMLElement` overload.
    pub tag_name: Option<SmolStr>,
    /// Range of the expression in `use:NAME={EXPR}`. `None` for the
    /// bare `use:NAME` form (no `={…}` value); emit just calls the
    /// action with the element and no params.
    pub params_range: Option<Range>,
}

/// What a component instantiation is constructed from.
#[derive(Debug, Clone)]
pub enum ComponentCtor {
    /// A component value passed through `__svn_ensure_component(root)`
    /// and constructed with `new`: a component tag (`MyButton`,
    /// `ui.MyButton`) or the `this={…}` expression of
    /// `<svelte:component>`. `range` is where `root` was written.
    Ensured { root: SmolStr, range: Range },
    /// `<svelte:self>` (and a `<svelte:component>` without `this`):
    /// svelte2tsx's untyped `__sveltets_2_createComponentAny({ props })`.
    /// A component cannot name its own type inside its render function.
    SelfAny,
}

/// One `<Component ...>` site eligible for excess-property checking.
#[derive(Debug, Clone)]
pub struct ComponentInstantiation {
    /// What the instance is constructed from.
    pub ctor: ComponentCtor,
    /// Source range a diagnostic on the synthesized constructor
    /// reference (`new $$_C(…)`) lands on. svelte2tsx writes that
    /// reference right after the moved component name, so its source
    /// map resolves it to the name's last character — or, after a
    /// `this={…}` expression, to the closing brace.
    pub ctor_anchor: Range,
    /// Plain attributes + translated `bind:NAME={x}` directives (as
    /// `Expression` props) + `{...expr}` spreads. Excludes
    /// `on:event` (tracked separately in `on_events`), `bind:this`,
    /// `use:`, `class:`, transitions.
    pub props: Vec<PropShape>,
    /// True when the user put NON-snippet, non-whitespace template
    /// content between the component's open/close tags. At runtime
    /// this becomes an implicit `children: Snippet` prop. Emit
    /// synthesizes `"children": () => __svn_snippet_return()` in
    /// the props literal when true so a component declaring
    /// `children: Snippet` (required) accepts `<Comp>body</Comp>`
    /// without firing a spurious TS2741 at phase 5's `satisfies`
    /// trailer.
    ///
    /// Pure `{#snippet}` children do NOT count — they hoist as
    /// their own explicit props via emit's snippet-as-arrow-prop
    /// path. Pure whitespace (indentation / newlines between open
    /// and close) also doesn't count.
    pub has_implicit_children: bool,
    /// Source byte range of the expression inside `<Comp
    /// bind:this={EXPR}>`. Covers BOTH simple-identifier
    /// (`bind:this={refs}`) and member-expression
    /// (`bind:this={refs.instance}`) forms. Emit writes `<EXPR> =
    /// $$_inst;` after construction to type-check EXPR's declared
    /// type against the component instance.
    ///
    /// Simple-identifier sites ALSO appear in
    /// `TemplateSummary.bind_this_targets` (populated by
    /// `walk_directive`) for the definite-assign `!` rewrite on the
    /// user's `let x: T` declaration — only simple identifiers have
    /// a declaration to rewrite. Member expressions skip that
    /// path; the assignment emitted here is the only type-check
    /// flow for them.
    pub bind_this_target: Option<Range>,
    /// Source range of the setter in `<Comp bind:this={get, set}>`;
    /// emit calls it with the instance.
    pub bind_this_setter: Option<Range>,
    /// SVELTE-4-COMPAT: `on:event={handler}` directives on this
    /// component. Emit binds each via `$inst.$on("event", handler)`
    /// on the hoisted instance local, mirroring upstream svelte2tsx's
    /// shape. The props object stays free of `on*` keys so we can
    /// drop the `on${string}` union from `__SvnPropsPartial` — which
    /// in turn stops collisions with user props whose names start
    /// with "on" (`oneTouchReaction`, `onVideoMoments`, etc.).
    pub on_events: Vec<OnEventDirective>,
    /// Simple-identifier targets of `bind:NAME={target}` directives
    /// on this component (excluding `bind:this` which lives in
    /// `bind_this_target`). Emit writes
    /// `() => TARGET = __svn_any(null);` as an uncalled-arrow trailer
    /// after the component's `new` expression so TS flow analysis
    /// sees the target as "assigned to any somewhere" — widens its
    /// inferred type enough to model the Svelte runtime's async
    /// prop writeback. Critical for `let target = $state()` with no
    /// initializer: without the trailer, TS binds `$state<T>()`'s
    /// generic to `{}` / `unknown` and downstream reads
    /// (`target.focus()`) fire TS2339 / TS18046. Mirrors upstream
    /// svelte2tsx's `() => x = __sveltets_2_any(null);` shape in
    /// `htmlxtojsx_v2/nodes/InlineComponent.ts`.
    pub component_bind_widen_targets: Vec<SmolStr>,
    /// `bind:NAME={…}` and bare `bind:NAME` directives on this
    /// component (excluding `bind:this`). Each entry pairs the prop
    /// NAME (what gets assigned to `inst.$$bindings`) with the
    /// `bind:NAME` source range so the post-instance check's TS2322
    /// reverse-maps to the directive span. Drives the D-ii bindings
    /// cluster: emit writes `__svn_inst_N.$$bindings = 'NAME';` per
    /// entry, the iso ctor's `$$bindings?: B` (where B is the literal
    /// union of `$bindable()` props) fires TS2322 when NAME isn't
    /// bindable, and upstream LS's `moveBindingErrorMessage` post-
    /// filter rewrites the message into the user-visible "Cannot use
    /// 'bind:' with this property. It is declared as non-bindable
    /// inside the component." form. Mirrors upstream svelte2tsx
    /// `htmlxtojsx_v2/nodes/Binding.ts:192-195`'s
    /// `appendToStartEnd([\`${element.name}.$$bindings = '${attr.name}';\`])`.
    pub bind_directives: Vec<BindDirective>,
    /// In-tag JS comments threaded onto the prop they belong to, keyed
    /// by that prop's [`PropShape::attr_range`]. Emit writes them
    /// around the prop inside the props literal so a
    /// `// @ts-expect-error` / `// @ts-ignore` line applies to it.
    pub prop_comments: Vec<(Range, CommentThread)>,
    /// Source character the synthesized implicit `children` prop maps
    /// to, when [`Self::has_implicit_children`] holds.
    pub implicit_children_anchor: Option<Range>,
    /// `class:` / `style:` / transition / `animate:` directives on the
    /// component, in source order. svelte2tsx writes each after the
    /// constructor call as it would for an element, but with the
    /// component standing in for the element's tag.
    pub element_directives: Vec<svn_parser::Directive>,
    /// Where svelte2tsx's rewrite of the start tag ends: the first
    /// child's start, else the end of a self-closing tag, else just
    /// past the start tag's `>`.
    pub start_tag_end: u32,
    /// Byte offset of the `<Component` token in the source. Emit keys
    /// the prop-check on this to locate the correct enclosing scope
    /// (i.e. inside the right `{#each}` / `{#if}` / `{#snippet}` body)
    /// when re-walking the template fragment.
    pub node_start: u32,
    /// End of the tag name in the start tag (svelte2tsx's `tagNameEnd`):
    /// `node_start + 1 ..tag_name_end` is the name, `svelte:component`
    /// included.
    pub tag_name_end: u32,
    /// SVELTE-4-COMPAT: the component's nearest enclosing element,
    /// component or snippet is a component, so a text `slot="x"` on it
    /// names a slot of that parent (and its `let:` names read that slot)
    /// rather than being a prop of its own.
    pub fills_parent_slot: bool,
    /// The name svelte2tsx gives the instance (`$$_` and the tag name
    /// reversed, then the number of elements and components around it;
    /// its constructor is the same name with `C` after it). Two
    /// instances can share it, each in a block of its own.
    pub svelte2tsx_name: String,
}

/// One `bind:NAME={…}` / bare `bind:NAME` directive on a component
/// instantiation. Excludes `bind:this` (lives in `bind_this_target`).
/// Drives the post-instance `__svn_inst_N.$$bindings = 'NAME';`
/// emission for the D-ii bindings cluster.
#[derive(Debug, Clone)]
pub struct BindDirective {
    /// The prop name being bound (without the `bind:` prefix).
    pub name: SmolStr,
    /// Source byte range of `bind:NAME` — used as the TokenMap entry
    /// for the literal `'NAME'` in the synthesised `inst.$$bindings =
    /// 'NAME';` so TS2322 reverse-maps to the directive's source
    /// position. `start` points at `bind:`, `end` at NAME-end.
    pub range: Range,
}

/// One `on:event={handler}` directive on a component instantiation.
/// Gets emitted as `$inst.$on("event", handler)` after construction.
#[derive(Debug, Clone)]
pub struct OnEventDirective {
    /// The event name without the `on:` prefix (e.g. `click` for
    /// `on:click`). Modifiers are stripped — runtime behavior, no
    /// type signature impact.
    pub event_name: SmolStr,
    /// Source range of the event NAME itself in the directive's
    /// source slice — used by emit to push a TokenMapEntry on the
    /// synthesised `"NAME"` string literal. Reviewer follow-up #1
    /// added this so TS2345 firing on a bubbled-event name the child
    /// doesn't declare maps back to the source `on:NAME` position
    /// rather than getting filtered by the synth-scaffolding source-
    /// map filter.
    pub name_range: Range,
    /// Source range of the handler expression. Empty (start == end)
    /// when the user wrote `on:event` with no `={…}` value — bare
    /// re-dispatch shorthand (event bubbling). Emit substitutes
    /// `() => {}` as the handler so the `$on` overload still
    /// resolves and the event name's `keyof Events` constraint
    /// fires.
    pub handler_range: Range,
    /// In-tag JS comments written around this directive.
    pub comments: CommentThread,
}

/// One JS comment written inside a start tag (`// …` or `/* … */`
/// between attributes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadedComment {
    pub range: Range,
    /// The comment starts its own line (only blanks precede it on it),
    /// so the generated code opens a new line before writing it.
    pub newline: bool,
}

/// The in-tag comments that belong to one attribute: the run written
/// directly before it, and — for the tag's last attribute only — the
/// run written after it up to the tag's `>`.
///
/// Mirrors svelte2tsx's `handleLeadingStartComment` /
/// `handleTrailingEndComment` (`htmlxtojsx_v2/nodes/Comment.ts`),
/// whose output keeps a TS comment directive on the line right above
/// the generated attribute code it annotates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommentThread {
    pub leading: Vec<ThreadedComment>,
    pub trailing: Vec<ThreadedComment>,
}

impl CommentThread {
    pub fn is_empty(&self) -> bool {
        self.leading.is_empty() && self.trailing.is_empty()
    }
}

/// One prop on a component instantiation.
///
/// Each variant carries `attr_range`: the source byte range of the
/// FULL attribute declaration in the user's `<Component …>` site
/// (e.g. `placement="bottom-end"` covers from `p` to the closing
/// `"`). Emit uses this to push a `TokenMapEntry` for the synthetic
/// `"name": value,` text it generates, so tsgo diagnostics on the
/// prop's typed-check (TS2353 "does not exist", TS2322 wrong type)
/// land at the user's source attribute position rather than the
/// nearest preceding component-name token. Closes the per-prop
/// position-drift class on bench files like palacms FieldItem.svelte
/// where errors used to drift to the enclosing component name.
#[derive(Debug, Clone)]
pub enum PropShape {
    /// `name="literal"` — quoted string value with no interpolation.
    Literal {
        name: SmolStr,
        value: String,
        attr_range: Range,
    },
    /// `name={expr}` — emit the expression source verbatim as the value.
    Expression {
        name: SmolStr,
        expr_range: Range,
        attr_range: Range,
    },
    /// `{name}` — shorthand `name={name}`.
    Shorthand { name: SmolStr, attr_range: Range },
    /// `name` (no `=`) — boolean shorthand.
    BoolShorthand { name: SmolStr, attr_range: Range },
    /// `{...expr}` spread — emit as `...(expr)` in the props literal.
    /// TS type-checks the spread's inferred shape against the
    /// destination type; mismatched spreads fire the usual structural
    /// mismatch errors. Unlike named props, spreads can contribute
    /// any subset of the declared Props AND extra keys in a single
    /// expression.
    Spread {
        expr_range: Range,
        attr_range: Range,
    },
    /// `{@attach expr}` — emit as `[Symbol("@attach")]: expr` in the
    /// props literal (svelte2tsx `handleAttachTag`), so the component's
    /// symbol-keyed props type the attachment's parameter.
    Attach {
        expr_range: Range,
        attr_range: Range,
    },
    /// Svelte 5 `bind:NAME={getter, setter}` get/set form. Emit
    /// `name: (getter)()` — calling the getter to obtain the bound
    /// value, whose type is what the target Props declaration
    /// checks against via the `__svn_get_set_binding(get, set)`
    /// helper — `T` flows from getter's return, setter's parameter
    /// is checked against it, return value lands in the prop slot.
    /// Mirrors upstream's `__sveltets_2_get_set_binding`
    /// (svelte2tsx/svelte-shims-v4.d.ts:269).
    ///
    /// Without this variant, the reverted pre-v0.3 behavior would
    /// drop the binding entirely, which v0.3's `satisfies` trailer
    /// surfaces as a spurious "missing required prop" on every
    /// Svelte 5 get/set bind consumer.
    GetSetBinding {
        name: SmolStr,
        getter_range: Range,
        setter_range: Range,
        attr_range: Range,
    },
    /// Opaque value — emit `name: __svn_any()` so TS sees the prop
    /// is present without trying to model its type. Used today for
    /// multi-part interpolated quoted attrs like
    /// `class="a {b} c"`: a quoted attribute value with one or more
    /// interpolations. Emit assembles a TS template literal —
    /// `\`a ${b} c\`` — so the prop's value carries a real string
    /// type (with the embedded expressions type-checked through
    /// contextual typing inside `${…}`). Mirrors upstream
    /// svelte2tsx's `Attribute.ts:233` template-literal branch.
    ///
    /// `parts` is the parser's per-chunk decomposition (text vs
    /// expression). Walk-order preserved so emit's reassembly
    /// matches the source layout.
    TemplateLiteral {
        name: SmolStr,
        parts: Vec<AttrValuePart>,
        attr_range: Range,
    },
}

impl PropShape {
    /// Source range of the user-side attribute (`name="value"`,
    /// `name={expr}`, `{...spread}`, etc.) — used by emit to push
    /// a TokenMapEntry on the synthesized prop literal so tsgo
    /// diagnostics map to the user's source attribute position.
    pub fn attr_range(&self) -> Range {
        match self {
            PropShape::Literal { attr_range, .. }
            | PropShape::Expression { attr_range, .. }
            | PropShape::Shorthand { attr_range, .. }
            | PropShape::BoolShorthand { attr_range, .. }
            | PropShape::Spread { attr_range, .. }
            | PropShape::Attach { attr_range, .. }
            | PropShape::GetSetBinding { attr_range, .. }
            | PropShape::TemplateLiteral { attr_range, .. } => *attr_range,
        }
    }

    /// Prop name for the named variants; `None` for `Spread` and
    /// `Attach`.
    pub fn name(&self) -> Option<&SmolStr> {
        match self {
            PropShape::Literal { name, .. }
            | PropShape::Expression { name, .. }
            | PropShape::Shorthand { name, .. }
            | PropShape::BoolShorthand { name, .. }
            | PropShape::GetSetBinding { name, .. }
            | PropShape::TemplateLiteral { name, .. } => Some(name),
            PropShape::Spread { .. } | PropShape::Attach { .. } => None,
        }
    }
}

/// One `bind:this={x}` site where `x` is a simple identifier. Used
/// for the definite-assignment rewrite on the declaration.
#[derive(Debug, Clone)]
pub struct BindThisTarget {
    /// The identifier name `x`.
    pub name: SmolStr,
}

/// Walk the template fragment, collecting synthesized-name registrations
/// and bind-target metadata.
///
/// `source` is the original component source — needed to extract identifier
/// text from byte ranges (e.g. for `bind:this={x}`).
///
/// Drives an internal [`AnalyzeVisitor`] over the unified
/// [`crate::template_scope::walk_with_visitor`] walker. The visitor
/// owns `TemplateSummary`, `Counters`, and the analyze-side
/// `ShadowStack`; the walker handles recursion + scope bracketing.
pub fn walk_template(fragment: &Fragment, source: &str) -> TemplateSummary {
    let summary = TemplateSummary::default();
    // Note: the template-check wrapper is now an arrow-expression
    // statement (`;(async () => {...});`) rather than a named
    // function declaration, so there's no identifier to void.
    // Kept for narrowing reasons — see emit's render_function.rs.
    let mut visitor = AnalyzeVisitor {
        summary,
        counters: Counters::default(),
        source,
        shadow: ResolverStack::default(),
        scope_marks: Vec::new(),
        handler_depths: handler_depths(fragment),
        pending_each_items_range: None,
        pending_await_promise_range: None,
        pending_let_owner: None,
        slot_let_owners: std::collections::HashMap::new(),
        // SVELTE-4-COMPAT
        components_in_slot_position: crate::svelte4::slot_position::components_in_slot_position(
            fragment,
        ),
    };
    crate::template_scope::walk_with_visitor(fragment, source, &mut visitor);
    visitor.summary
}

/// How many elements, components and special elements enclose each of
/// them, as svelte2tsx counts the parents of its element handlers: a
/// snippet starts over from none, and the doctype is no element.
fn handler_depths(fragment: &Fragment) -> std::collections::HashMap<u32, u32> {
    fn walk(fragment: &Fragment, depth: u32, out: &mut std::collections::HashMap<u32, u32>) {
        for node in &fragment.nodes {
            match node {
                Node::Element(e) => {
                    let counts = !e.name.eq_ignore_ascii_case("!doctype");
                    out.insert(e.range.start, depth);
                    walk(&e.children, depth + u32::from(counts), out);
                }
                Node::Component(c) => {
                    out.insert(c.range.start, depth);
                    walk(&c.children, depth + 1, out);
                }
                Node::SvelteElement(s) => {
                    out.insert(s.range.start, depth);
                    walk(&s.children, depth + 1, out);
                }
                Node::IfBlock(b) => {
                    walk(&b.consequent, depth, out);
                    if let Some(alternate) = &b.alternate {
                        walk(alternate, depth, out);
                    }
                }
                Node::EachBlock(b) => {
                    walk(&b.body, depth, out);
                    if let Some(alternate) = &b.alternate {
                        walk(alternate, depth, out);
                    }
                }
                Node::AwaitBlock(b) => {
                    if let Some(pending) = &b.pending {
                        walk(pending, depth, out);
                    }
                    if let Some(then) = &b.then_branch {
                        walk(&then.body, depth, out);
                    }
                    if let Some(catch) = &b.catch_branch {
                        walk(&catch.body, depth, out);
                    }
                }
                Node::KeyBlock(b) => walk(&b.body, depth, out),
                Node::SnippetBlock(b) => walk(&b.body, 0, out),
                Node::Text(_) | Node::Interpolation(_) | Node::Comment(_) => {}
            }
        }
    }
    let mut out = std::collections::HashMap::new();
    walk(fragment, 0, &mut out);
    out
}

#[derive(Default)]
pub(crate) struct Counters {
    pub(crate) action_attrs: usize,
    pub(crate) bind_pair: usize,
}

/// Per-walk resolver stack — replaces the older shadow-stack-of-
/// names model with one that ALSO carries each binding's
/// `Option<ResolvedSlotExpr>` so slot-attr collection can rewrite
/// bare references to scope-independent forms.
///
/// Three states per name when looked up:
///   - `Some(Some(expr))` — bound and resolvable. Slot attrs
///     splice `expr` directly. Stage-2 each/await bindings use
///     this; Stage-4 let-forwarded bindings will too.
///   - `Some(None)` — bound but NOT safely resolvable (let-
///     directive / snippet param without upstream-equivalent
///     resolution). Slot attrs DROP — emitting at module scope
///     would resolve to the wrong declaration. Closes those
///     properly when the resolver covers the binding kind.
///   - `None` (missing from stack) — module / import / prop
///     identifier. Slot attrs splice source verbatim.
///
/// Walks innermost-first via reverse iteration so a let-binding
/// inside an `{#each}` overrides an outer same-name binding.
///
/// PLAN: design/slot_handler/PLAN.md §3.2.
#[derive(Default)]
pub(crate) struct ResolverStack {
    pub(crate) entries: Vec<(SmolStr, Option<ResolvedSlotExpr>)>,
}

impl ResolverStack {
    fn truncate(&mut self, mark: usize) {
        self.entries.truncate(mark);
    }
    pub(crate) fn lookup(&self, name: &str) -> Option<&Option<ResolvedSlotExpr>> {
        self.entries
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v)
    }
    /// `lookup`, cloned into the shape the slot-attr rewriters want:
    /// `Some(Some(resolution))` for a resolved name, `Some(None)` for
    /// a shadowed-but-unresolvable name, `None` when the name isn't in
    /// scope. The `Type` / `Value` distinction is preserved — the
    /// rewriters splice the two kinds differently (`Type` text goes
    /// behind an `undefined as any as (…)` cast; `Value` text — e.g.
    /// the destructure-default IIFE — is already an expression and a
    /// cast wrap would put it in a type position, which doesn't parse).
    pub(crate) fn lookup_resolved(&self, name: &str) -> Option<Option<ResolvedSlotExpr>> {
        self.lookup(name).cloned()
    }
}

/// Per-walk visitor mapping `TemplateScopeVisitor` calls into
/// analyze-side mutations. Domain-level work (attribute collection,
/// bind-this targets, component instantiations, slot-def capture)
/// happens inside the `visit_*` methods; the unified walker drives
/// recursion and scope bracketing.
pub(crate) struct AnalyzeVisitor<'src> {
    pub(crate) summary: TemplateSummary,
    pub(crate) counters: Counters,
    pub(crate) source: &'src str,
    pub(crate) shadow: ResolverStack,
    /// Stack of entry marks pushed by `enter_scope` / `enter_fragment`.
    /// `leave_scope` / `leave_fragment` pop the matching mark and
    /// truncate the resolver stack back to it.
    pub(crate) scope_marks: Vec<usize>,
    /// For each element, component and special element (by its start),
    /// how many of them enclose it (see [`handler_depths`]).
    pub(crate) handler_depths: std::collections::HashMap<u32, u32>,
    /// Source range of the most recent `{#each EXPR as ...}` outer
    /// expression — stashed by `visit_each_block` and consumed by the
    /// next `enter_scope(Each, …)` call. The walker calls
    /// `visit_each_block` immediately before `enter_scope(Each)` so
    /// they're guaranteed paired (per `template_scope::walk_node_inner`
    /// for `Node::EachBlock`).
    pub(crate) pending_each_items_range: Option<Range>,
    /// Same idea, for `{#await EXPR ...}`. Consumed by the next
    /// `enter_scope(AwaitThen, …)` (or AwaitCatch if there's no
    /// then branch). Reset per await-block so each branch picks up
    /// the same promise range.
    pub(crate) pending_await_promise_range: Option<Range>,
    /// Owner of the `let:` directives on the node being visited, set by
    /// its `visit_*` hook and consumed by the `enter_scope(LetDirective,
    /// …)` that follows for that node's children. `None` when svelte2tsx
    /// does not resolve the node's `let:` names at all (an element that
    /// fills no named slot of a component), so they stay unshadowed.
    pub(crate) pending_let_owner: Option<LetOwnerInfo>,
    /// Owners registered by a component for its direct children that
    /// fill one of its named slots with `let:` directives, keyed by the
    /// child's start offset.
    pub(crate) slot_let_owners: std::collections::HashMap<u32, LetOwnerInfo>,
    /// SVELTE-4-COMPAT: start offsets of the components in a slot
    /// position of a parent component — see
    /// [`crate::svelte4::slot_position`].
    pub(crate) components_in_slot_position: std::collections::HashSet<u32>,
}

/// The component whose slot a set of `let:` directives reads — see
/// `AnalyzeVisitor.pending_let_owner`.
#[derive(Debug, Clone)]
pub(crate) struct LetOwnerInfo {
    /// The component value svelte2tsx takes the instance of: the tag
    /// name as written (dotted names included). `None` for
    /// `<svelte:component>` / `<svelte:self>`, whose instance type
    /// svelte2tsx leaves unresolved (any).
    pub(crate) component: Option<SmolStr>,
    /// The slot the directives read.
    pub(crate) slot_name: SmolStr,
}

impl crate::template_scope::TemplateScopeVisitor for AnalyzeVisitor<'_> {
    fn enter_fragment(&mut self) {
        self.scope_marks.push(self.shadow.entries.len());
    }

    fn leave_fragment(&mut self) {
        if let Some(mark) = self.scope_marks.pop() {
            self.shadow.truncate(mark);
        }
    }

    fn visit_each_block(&mut self, b: &svn_parser::EachBlock) {
        crate::nodes::each_block::visit(self, b);
    }

    fn visit_await_block(&mut self, b: &svn_parser::AwaitBlock) {
        crate::nodes::await_pending_catch_block::visit(self, b);
    }

    fn enter_scope(
        &mut self,
        kind: crate::template_scope::ScopeKind,
        bindings: &[crate::template_scope::BoundIdent],
        _scope_range: svn_core::Range,
    ) {
        let mark = self.shadow.entries.len();
        match kind {
            crate::template_scope::ScopeKind::Each { has_index, .. } => {
                crate::nodes::each_block::enter(self, bindings, has_index);
            }
            crate::template_scope::ScopeKind::AwaitThen => {
                crate::nodes::await_pending_catch_block::enter_then(self, bindings);
            }
            crate::template_scope::ScopeKind::AwaitCatch => {
                crate::nodes::await_pending_catch_block::enter_catch(self, bindings);
            }
            crate::template_scope::ScopeKind::LetDirective => {
                crate::nodes::let_directive::enter(self, bindings);
            }
            // The compiler-scope kinds never reach this visitor (it
            // keeps the default `COMPILER_SCOPES = false` walk).
            // svelte2tsx's slot resolver tracks no other binders: a
            // snippet parameter keeps its name as written.
            crate::template_scope::ScopeKind::Snippet
            | crate::template_scope::ScopeKind::Fragment
            | crate::template_scope::ScopeKind::Block
            | crate::template_scope::ScopeKind::Element
            | crate::template_scope::ScopeKind::ElementFragment
            | crate::template_scope::ScopeKind::ComponentDefault
            | crate::template_scope::ScopeKind::ComponentSlot
            | crate::template_scope::ScopeKind::AwaitValue => {}
        }
        self.scope_marks.push(mark);
    }

    fn leave_scope(&mut self, _kind: crate::template_scope::ScopeKind) {
        if let Some(mark) = self.scope_marks.pop() {
            self.shadow.truncate(mark);
        }
    }

    fn visit_element(&mut self, e: &svn_parser::Element) {
        crate::nodes::element::visit(self, e);
    }

    fn visit_component(&mut self, c: &svn_parser::Component) {
        crate::nodes::inline_component::visit(self, c);
    }

    fn visit_svelte_element(&mut self, s: &svn_parser::SvelteElement) {
        crate::nodes::svelte_element::visit(self, s);
    }

    // `{@const}` names are left untracked: svelte2tsx's slot resolver
    // (`slot.ts`) keeps a `<slot>` attribute naming one as written.
}

#[cfg(test)]
mod tests {
    use super::*;
    use svn_parser::{parse_all_template_runs, parse_sections};

    fn walk_str(src: &str) -> TemplateSummary {
        let (doc, errors) = parse_sections(src);
        assert!(errors.is_empty(), "section parse errors: {errors:?}");
        let (fragment, errors) = parse_all_template_runs(src, &doc.template.text_runs);
        assert!(errors.is_empty(), "template parse errors: {errors:?}");
        walk_template(&fragment, src)
    }

    #[test]
    fn bind_this_simple_identifier_recorded() {
        let s = walk_str("<div bind:this={inputEl} />");
        assert_eq!(s.bind_this_targets.len(), 1);
        assert_eq!(s.bind_this_targets[0].name, "inputEl");
    }

    #[test]
    fn bind_this_complex_expression_not_recorded() {
        // member expressions, calls, etc. shouldn't trigger the rewrite.
        let s = walk_str("<div bind:this={refs[0]} />");
        assert!(s.bind_this_targets.is_empty());
    }

    #[test]
    fn bind_this_with_dollar_identifier_recorded() {
        let s = walk_str("<div bind:this={$el} />");
        assert_eq!(s.bind_this_targets.len(), 1);
        assert_eq!(s.bind_this_targets[0].name, "$el");
    }

    #[test]
    fn no_template_check_void_registration() {
        // Post-Gap-C: template-check is an arrow-expression statement
        // (no name to forward-reference), so the analyze walker no
        // longer pre-registers `__svn_tpl_check` in void_refs.
        let s = walk_str("<p>hi</p>");
        assert!(!s.void_refs.contains("__svn_tpl_check"));
    }

    #[test]
    fn use_directive_registers_action_attrs() {
        // Each `use:foo` directive needs an `__svn_action_attrs_N` holder
        // declared in the template-check function so its inferred attribute
        // type doesn't go unused.
        let s = walk_str(r#"<div use:tooltip={{ text: 'hi' }}>x</div>"#);
        assert!(s.void_refs.contains("__svn_action_attrs_0"));
    }

    #[test]
    fn multiple_use_directives_get_unique_indices() {
        let s = walk_str(r#"<div use:a use:b><span use:c /></div>"#);
        assert!(s.void_refs.contains("__svn_action_attrs_0"));
        assert!(s.void_refs.contains("__svn_action_attrs_1"));
        assert!(s.void_refs.contains("__svn_action_attrs_2"));
    }

    #[test]
    fn bind_pair_registers_bind_pair() {
        // `bind:foo={getter, setter}` declares a tuple holder; without a
        // void-reference, TypeScript flags it as unused.
        let s = walk_str("<input bind:value={() => g(), (v) => s(v)} />");
        assert!(s.void_refs.contains("__svn_bind_pair_0"));
    }

    #[test]
    fn simple_bind_does_not_register_bind_pair() {
        let s = walk_str("<input bind:value={x} />");
        assert!(
            !s.void_refs
                .names()
                .any(|n| n.starts_with("__svn_bind_pair"))
        );
    }

    #[test]
    fn each_block_increments_count() {
        let s = walk_str("{#each items as item}<p>{item}</p>{/each}");
        assert_eq!(s.each_block_count, 1);
    }

    #[test]
    fn nested_each_blocks_counted() {
        let s = walk_str("{#each rows as row}{#each row.items as item}<x />{/each}{/each}");
        assert_eq!(s.each_block_count, 2);
    }

    #[test]
    fn directives_in_nested_elements_are_walked() {
        let s = walk_str("<div><span use:tooltip /></div>");
        assert!(s.void_refs.contains("__svn_action_attrs_0"));
    }

    #[test]
    fn directives_in_block_body_are_walked() {
        let s = walk_str("{#if cond}<div use:focus />{/if}");
        assert!(s.void_refs.contains("__svn_action_attrs_0"));
    }

    #[test]
    fn each_alternate_branch_walked() {
        let s = walk_str("{#each items as i}<x />{:else}<div use:focus />{/each}");
        assert!(s.void_refs.contains("__svn_action_attrs_0"));
    }
}
