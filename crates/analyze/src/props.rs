//! Props analysis — central source of truth for the component's Props
//! bag.
//!
//! Mirrors upstream's
//! `svelte2tsx/src/svelte2tsx/nodes/ExportedNames.ts` structurally:
//! one analyze-time pass produces every decision emit later makes
//! about the component's Props. The result lives on [`PropsInfo`],
//! built once by [`PropsInfo::build`] and consumed read-only by emit.
//!
//! ### What's in PropsInfo
//!
//! - `source` — where the Props type text came from
//!   ([`PropsSource`]). Drives decisions like SvelteKit route auto-
//!   typing (only fires when `source == PropsSource::None`).
//! - `type_text` — the raw Props type as a source slice or
//!   synthesised string. `None` when no annotation / no `$$Props` /
//!   no `export let` was found.
//! - `type_root_name` — the leading named-type reference in
//!   `type_text`, if any. Script-split's hoisting decision reads this.
//! - `destructures` — every local introduced by `let { ... } =
//!   $props()` at top-level, in source order. Feeds `void <name>;`
//!   emission so `noUnusedLocals` doesn't fire on props only consumed
//!   via `bind:` / spread / template.
//!
//! ### Destructuring patterns handled
//!
//! - `let { foo } = $props()`                          → local = `foo`
//! - `let { foo = defaultVal } = $props()`             → local = `foo`
//! - `let { class: classValue } = $props()`            → local = `classValue`
//! - `let { foo, ...rest } = $props()`                 → locals = `foo`, `rest`
//! - `let { foo }: FooProps = $props()`                → local = `foo`
//! - `let { foo } = $props<Props>()`                   → local = `foo`
//!   (the type argument is not a type source — `$props` takes none)
//!
//! Nested destructuring (`let { foo: { bar } } = $props()`) is walked
//! recursively; every leaf identifier is recorded.
//!
//! ### Type-source priority
//!
//! First match wins:
//!
//! 1. `let { ... }: PropType = $props()` → PropType source slice.
//! 2. `interface $$Props { ... }` or `type $$Props = ...`, exported or
//!    not, at the top of the instance script → the literal string
//!    `"$$Props"`.
//! 3. `export let foo: T; export let bar = 42;` (Svelte-4) →
//!    synthesize `{ foo: T; bar?: any; ... }` from each top-level
//!    `export let`/`export const` declaration (plus `export { alias }`
//!    specifiers).
//! 4. None of the above → `PropsSource::None`; emit falls back to
//!    `any`.

use oxc_ast::ast::{
    BindingPattern, BindingProperty, Declaration, Expression, ModuleExportName, PropertyKey,
    Statement, VariableDeclaration,
};
use oxc_span::GetSpan;
use smol_str::SmolStr;
use svn_core::Range;

/// One destructured prop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropInfo {
    /// The local name introduced by the destructuring — what later code
    /// in the script refers to. For a rename `{ class: classValue }` this
    /// is `classValue`, not `class`.
    pub local_name: SmolStr,
    /// The original prop key — what the parent passes when instantiating
    /// the component. For rename `{ class: classValue }` this is `class`;
    /// for shorthand `{ foo }` this equals `local_name`.
    pub prop_key: SmolStr,
    /// Byte range of the local identifier in the source.
    pub range: Range,
    /// True for `...rest` elements.
    pub is_rest: bool,
    /// True when the leaf is a script local only, NOT part of the
    /// component's top-level prop surface: a leaf inside a nested
    /// pattern (`{ user: { name } }`), under a non-identifier key
    /// (`{ 'a-b': x }`, `{ [k]: v }`), or a non-object-pattern
    /// `$props()` binding (`let props = $props()`). Mirrors upstream
    /// handle$propsRune's hard-mode loop, which only pushes prop keys
    /// for simple identifier elements — everything else flips
    /// `withUnknown` instead (see [`PropsInfo::props_with_unknown`]).
    /// Excluded from the synthesised `$$ComponentProps` literal and
    /// from the `__svn_$$bindings` list.
    pub local_only: bool,
    /// True when the destructure entry has a default value (`= …`)
    /// or is wrapped in `$bindable(...)`. JS-overlay Props synthesis
    /// uses this to mark the prop as optional in the typedef.
    pub has_default: bool,
    /// True when the destructure entry's default is `$bindable(...)`
    /// — the Svelte 5 marker that the prop participates in two-way
    /// binding. Excluded from the divergence check that decides
    /// whether to synthesise `$$ComponentProps` vs use the user's
    /// Props typedef: bindable-only extras like `element = $bindable()`
    /// are typically not declared in Props by convention, but
    /// upstream svelte2tsx still keeps Props (the destructure is
    /// effectively a subset of "real" props).
    pub is_bindable: bool,
    /// Type text inferred from the default-value literal — used by
    /// the JS-overlay `$$ComponentProps` synthesis when the prop has
    /// a default. `None` when no default is present, or when the
    /// default's expression doesn't match a recognised literal form
    /// (caller falls back to `any`).
    ///
    /// Mirrors upstream svelte2tsx's per-default inference:
    ///   `= ''`            → "string"
    ///   `= 0`             → "number"
    ///   `= true|false`    → "boolean"
    ///   `= null`          → "null"
    ///   `= {}`            → "Record<string, any>"
    ///   `= []`            → "any[]"
    ///   `= () => {…}`     → "Function"
    ///   `= function(){…}` → "Function"
    ///   `= $bindable(x)`  → recurse on `x`
    ///   anything else     → `None`
    pub default_type_text: Option<SmolStr>,
}

/// Where the Props type text in [`PropsInfo::type_text`] came from.
///
/// Downstream emit branches on this rather than re-deriving the shape
/// from `type_text`. Keeps the "how did we get here" decision in one
/// place and makes it trivial to test the chosen branch per fixture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PropsSource {
    /// No props-shape detected at all. `type_text` is `None`.
    /// Emit may still synthesise a SvelteKit route shape before
    /// falling back to `any`.
    #[default]
    None,
    /// `let { ... }: PropType = $props()` — annotation on the
    /// destructure binding.
    RuneAnnotation,
    /// Svelte-4 `interface $$Props { ... }` at module scope.
    LegacyInterface,
    /// Synthesised from `export let` / `export const` declarations
    /// and `export { local as alias }` specifiers.
    SynthesisedFromExports,
    /// Synthesised `{ k: T, k?: U, … }` literal from the `$props()`
    /// destructure defaults — mirrors upstream svelte2tsx's "Hard mode"
    /// best-effort synthesis for TS-source files with no annotation.
    /// Populated post-hoc by emit (not `PropsInfo::build`) because it
    /// depends on the source script's lang, which analyze does not
    /// consult. See `synthesise_destructure_props_literal` in emit.
    SynthesisedFromDestructure,
}

/// Everything emit needs to know about a component's Props, resolved
/// once by [`PropsInfo::build`]. Replaces the scattered
/// `find_props_type_source` / `find_props` / `root_type_name` calls
/// the emit hot path used to make.
#[derive(Debug, Clone, Default)]
pub struct PropsInfo {
    /// Where the Props type text came from.
    pub source: PropsSource,
    /// Raw Props type text — a source slice for rune/$$Props shapes,
    /// or a freshly-synthesised object type for Svelte-4 export-let.
    /// `None` when `source == PropsSource::None`.
    pub type_text: Option<String>,
    /// Byte span of `type_text` in the script content, when it is the
    /// user's own `$props()` annotation or type argument.
    pub type_span: Option<(u32, u32)>,
    /// Byte span of the name in `interface $$Props` / `type $$Props`
    /// (script content), for a `$$Props` component: where svelte2tsx's
    /// span map puts the check that `$$Props` fits the exports.
    pub dollar_props_name_span: Option<(u32, u32)>,
    /// Leading named-type reference in `type_text`, if any. Populated
    /// only when `type_text` starts with an identifier-ish token
    /// (e.g. `Props`, `Props<T>`, `ChannelMessageProps`). `None` for
    /// literal shapes (`{ ... }`), tuples, unions, intersections, or
    /// when `type_text` is `None`.
    pub type_root_name: Option<SmolStr>,
    /// Every local name introduced by `let { ... } = $props()` at
    /// top-level, in source order. Empty for Svelte-4 components and
    /// for components with no `$props()` call.
    pub destructures: Vec<PropInfo>,
    /// How many leading entries of `destructures` the first `$props()`
    /// declarator introduced. Upstream synthesises the props type from
    /// each `$props()` declaration in turn, but only the first alias
    /// declaration takes effect, so the component's props are the first
    /// destructure's.
    pub first_props_call_len: usize,
    /// Where in `destructures` the deciding `$props()` declarator's
    /// entries start: 0, unless the last one decides (see
    /// [`PropsInfo::build_with`]).
    pub props_call_start: usize,
    /// Upstream handle$propsRune's `withUnknown`: true when the
    /// `$props()` object pattern has any non-simple element (nested
    /// pattern, non-identifier key, or `...rest`). The synthesised
    /// `$$ComponentProps` then widens with `& Record<string, any>`
    /// (bare `Record<string, any>` when no simple elements remain) so
    /// consumers passing extra props don't fire a false
    /// excess-property error.
    pub props_with_unknown: bool,
    /// A `$props()` call initialises a top-level declarator. With no
    /// destructure and no annotation (`let props = $props()`), upstream
    /// types the component's props as `Record<string, any>`.
    pub props_rune: bool,
    /// The first `$props()` call binds an object pattern
    /// (`let { … } = $props()`), the only shape upstream's best-effort
    /// synthesis reads — `let props = $props()` has no prop surface.
    pub props_object_pattern: bool,
    /// The leading comment mentioning `@type` on the first `$props()`
    /// declaration — the last such comment before the declarator, else
    /// the last one before its statement — which is how a JS component
    /// types its props. Upstream then uses that comment as the props
    /// type and skips its synthesis from the destructure entirely.
    pub props_type_comment: Option<String>,
    /// Script-relative byte where upstream anchors the text it inserts
    /// for the first `$props()` declarator: the end of the token before
    /// it (the `let` / `const` keyword, or the separating comma).
    pub props_decl_anchor: Option<u32>,
}

impl PropsInfo {
    /// Build [`PropsInfo`] from a parsed instance-script program.
    ///
    /// Single pass through `program.body`: walks variable
    /// declarations for a `$props()` call (Shape 1/2), scans for an
    /// `interface $$Props` at module scope (Shape 3), and — only
    /// when neither is found — walks top-level `export let` /
    /// `export const` / `export { alias }` to synthesise a Svelte-4
    /// Props shape (Shape 4).
    ///
    /// `program` MUST be the instance-script program. Module-script
    /// `export let`s are module-scope exports, not component props.
    /// `runes_mode` is the component-level verdict (see
    /// [`crate::RunesProbe`]); in runes mode props come only from
    /// `$props()`, never from the export list.
    pub fn build(program: &oxc_ast::ast::Program<'_>, source: &str, runes_mode: bool) -> Self {
        Self::build_with(program, source, runes_mode, false)
    }

    /// The entries of `destructures` the deciding `$props()` declarator
    /// introduced: the component's props.
    pub fn props_call(&self) -> &[PropInfo] {
        &self.destructures[self.props_call_start..self.first_props_call_len]
    }

    /// [`Self::build`]. With `last_call_decides`, a component that
    /// calls `$props()` more than once (the compiler rejects it) takes
    /// its props from the last call, not the first: svelte2tsx keeps
    /// one pending alias for the content mapper, which each call
    /// overwrites.
    pub fn build_with(
        program: &oxc_ast::ast::Program<'_>,
        source: &str,
        runes_mode: bool,
        last_call_decides: bool,
    ) -> Self {
        let mut destructures: Vec<PropInfo> = Vec::new();
        let mut type_text: Option<String> = None;
        let mut type_span: Option<(u32, u32)> = None;
        let mut dollar_props_name_span: Option<(u32, u32)> = None;
        let mut props_source = PropsSource::None;
        let mut props_with_unknown = false;
        let mut first_props_call_len = 0usize;
        let mut props_call_start = 0usize;
        let mut props_rune = false;
        let mut props_object_pattern = false;
        let mut props_type_comment: Option<String> = None;
        let mut props_decl_anchor: Option<u32> = None;

        // Shape 1 / Shape 2: explicit `$props()` annotation wins over
        // everything else. Collect the destructured names from the
        // same call while we're here.
        let mut prev_stmt_end = 0usize;
        for stmt in &program.body {
            let stmt_trivia_start = prev_stmt_end;
            prev_stmt_end = stmt.span().end as usize;
            let Statement::VariableDeclaration(decl) = stmt else {
                continue;
            };
            let mut declarator_trivia_start = decl.span.start as usize + decl.kind.as_str().len();
            for declarator in &decl.declarations {
                let trivia_start = declarator_trivia_start;
                // The next declarator's leading trivia starts after the
                // comma that separates it from this one.
                declarator_trivia_start = source
                    .get(declarator.span.end as usize..)
                    .and_then(|rest| rest.find(','))
                    .map_or(declarator.span.end as usize, |i| {
                        declarator.span.end as usize + i + 1
                    });
                let Some(init) = declarator.init.as_ref() else {
                    continue;
                };
                if !is_props_call_like(init) {
                    continue;
                }
                if !props_rune || last_call_decides {
                    props_decl_anchor = u32::try_from(trivia_start).ok();
                    props_object_pattern =
                        matches!(declarator.id, BindingPattern::ObjectPattern(_));
                    props_type_comment = leading_comments_mention_type(
                        source,
                        &program.comments,
                        trivia_start,
                        declarator.span.start as usize,
                    )
                    .or_else(|| {
                        leading_comments_mention_type(
                            source,
                            &program.comments,
                            stmt_trivia_start,
                            decl.span.start as usize,
                        )
                    });
                }
                let deciding_call = !props_rune || last_call_decides;
                props_rune = true;
                let before = destructures.len();
                let with_unknown =
                    collect_props_destructure(&declarator.id, source, &mut destructures);
                if deciding_call {
                    props_with_unknown = with_unknown;
                    props_call_start = before;
                    first_props_call_len = destructures.len();
                }
                if last_call_decides {
                    type_text = None;
                    type_span = None;
                    props_source = PropsSource::None;
                }
                if type_text.is_some() {
                    continue;
                }
                if let Some(ty) = declarator.type_annotation.as_ref() {
                    let span = ty.type_annotation.span();
                    if let Some(slice) = source.get(span.start as usize..span.end as usize) {
                        type_text = Some(slice.to_string());
                        type_span = Some((span.start, span.end));
                        props_source = PropsSource::RuneAnnotation;
                        continue;
                    }
                }
            }
        }

        if type_text.is_none() {
            // Shape 3: Svelte-4 `interface $$Props { ... }`.
            if let Some(span) = dollar_props_decl_name_span(program) {
                type_text = Some("$$Props".to_string());
                props_source = PropsSource::LegacyInterface;
                dollar_props_name_span = Some((span.start, span.end));
            }
        }

        if type_text.is_none()
            && !runes_mode
            && let Some(synth) = synthesize_props_type_from_export_let(program, source)
        {
            // Shape 4: export-let fallback. Only synthesises when the
            // component is Svelte-4-style (no runes markers in source).
            // Runes-mode components carry their props via `$props()` —
            // `export let` is illegal in runes mode, and `export
            // function NAME` is exposed via Exports, NOT props
            // (`runes-only-export.v5`'s expected shape: `props:
            // Record<string, never>`, `exports: { foo: typeof foo }`).
            type_text = Some(synth);
            props_source = PropsSource::SynthesisedFromExports;
        }

        let type_root_name = type_text.as_deref().and_then(root_type_name_of);

        Self {
            source: props_source,
            type_text,
            type_span,
            dollar_props_name_span,
            type_root_name,
            destructures,
            first_props_call_len,
            props_call_start,
            props_with_unknown,
            props_rune,
            props_object_pattern,
            props_type_comment,
            props_decl_anchor,
        }
    }
}

/// The name span of the instance script's top-level `$$Props`
/// declaration — an interface or a type alias, exported or not, as
/// upstream's `isInterfaceOrTypeDeclaration` accepts.
fn dollar_props_decl_name_span(program: &oxc_ast::ast::Program<'_>) -> Option<oxc_span::Span> {
    program.body.iter().find_map(|stmt| {
        let decl = match stmt {
            Statement::ExportDeclaration(e) => &e.declaration,
            other => other.as_declaration()?,
        };
        let id = match decl {
            Declaration::TSInterfaceDeclaration(i) => &i.id,
            Declaration::TSTypeAliasDeclaration(t) => &t.id,
            _ => return None,
        };
        (id.name == "$$Props").then_some(id.span)
    })
}

/// The last comment TypeScript treats as leading trivia of the node
/// starting at `node_start` that mentions the `@type` tag. `trivia_start` is
/// the end of the token before the node (0 at the start of the script),
/// so everything between the two is whitespace and `comments`.
///
/// TypeScript only counts a comment as leading once a line break has
/// been crossed outside any comment — a comment on the previous token's
/// line trails that token instead — unless the run starts at the very
/// beginning of the text. Mirrors `ts.getLeadingCommentRanges`, which
/// upstream uses to find a JSDoc props annotation on a `$props()`
/// declaration.
fn leading_comments_mention_type(
    source: &str,
    comments: &[oxc_ast::Comment],
    trivia_start: usize,
    node_start: usize,
) -> Option<String> {
    let mut collecting = trivia_start == 0;
    let mut gap_start = trivia_start;
    let mut found = None;
    for comment in comments {
        let (start, end) = (comment.span.start as usize, comment.span.end as usize);
        if start < trivia_start || end > node_start {
            continue;
        }
        let gap = source.get(gap_start..start).unwrap_or("");
        collecting |= gap.contains(['\n', '\r']);
        if collecting
            && let Some(text) = source.get(start..end)
            && mentions_type_tag(text)
        {
            found = Some(text.to_string());
        }
        gap_start = end;
    }
    found
}

/// `/@type\b/` — `@type` not followed by an identifier character, so
/// `@typedef` does not count.
fn mentions_type_tag(comment: &str) -> bool {
    comment.match_indices("@type").any(|(i, m)| {
        !comment[i + m.len()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// Compute the leading named-type reference of `ty`, if any. Returns
/// `None` for literal shapes (`{ ... }`), tuple/array (`[...]`), and
/// other non-reference starts. Used by script_split's hoisting
/// decision: a named-type Props can be mentioned at module scope
/// (script_split hoists its declaration); a literal shape stays
/// inline.
pub fn root_type_name_of(ty: &str) -> Option<SmolStr> {
    let ty = ty.trim_start();
    let mut chars = ty.char_indices();
    let (_, first) = chars.next()?;
    if !(first.is_alphabetic() || first == '_' || first == '$') {
        return None;
    }
    let mut end = ty.len();
    for (idx, c) in chars {
        if !(c.is_alphanumeric() || c == '_' || c == '$') {
            end = idx;
            break;
        }
    }
    Some(SmolStr::from(&ty[..end]))
}

/// Build an inline object type literal from top-level `export let` /
/// `export const` declarations in an instance script. Returns `None`
/// when there are no such declarations.
///
/// `program` here is the instance script AST. Module-script `export
/// let`s are NOT component props — those are module-scope exports.
/// Callers must pass the instance-script program, not the module
/// script's.
///
/// Each declarator becomes one property on the synthesized type:
///
/// - `export let foo: T;` → `foo: T;` (required)
/// - `export let foo: T = v;` → `foo?: T;` (optional — has default)
/// - `export let foo = v;` → `foo?: any;` (no type; inference is
///   nontrivial without tsgo, so we pick `any` over mislabeling)
/// - `export let foo;` → `foo: any;` (no type, no default), or
///   `foo: typeof foo;` under a JSDoc `@type`
/// - `export const foo: T = v;` → `foo?: T;` (has initializer; `const`
///   always has one, so always optional for defaulting)
///
/// Non-identifier patterns (e.g. `export let { a } = obj;`) are skipped:
/// destructured exports are not valid Svelte prop declarations.
fn synthesize_props_type_from_export_let(
    program: &oxc_ast::ast::Program<'_>,
    source: &str,
) -> Option<String> {
    // In runes mode this never runs: component props come solely from
    // the `$props()` binding pattern, and every named / const /
    // function / class export is exposed through the Exports type,
    // never Props (upstream `ExportedNames.createPropsStr`). The
    // caller gates on the component's runes verdict.
    let mut parts: Vec<String> = Vec::new();
    for stmt in &program.body {
        // `export { name as alias, ... }` specifier form. Svelte 4
        // components use this to expose a local under a JS reserved
        // name, most commonly `export { className as class }` so
        // consumers can pass `class={...}` without hitting `class`
        // being a keyword in the source. Each specifier contributes
        // one prop; the local's declared type (if any) is preserved.
        if let Statement::ExportNamedDeclaration(export_decl) = stmt {
            for spec in &export_decl.specifiers {
                append_prop_from_export_specifier(spec, program, source, &mut parts);
            }
            continue;
        }
        let Statement::ExportDeclaration(export_decl) = stmt else {
            continue;
        };
        if let Declaration::VariableDeclaration(var_decl) = &export_decl.declaration {
            // A JSDoc `@type` on the statement declares the variable's
            // type, which svelte2tsx's `name: name` props entry carries.
            let trivia_start = program
                .body
                .iter()
                .take_while(|other| !std::ptr::eq(*other, stmt))
                .last()
                .map_or(0, |prev| prev.span().end as usize);
            let jsdoc_typed = leading_comments_mention_type(
                source,
                &program.comments,
                trivia_start,
                stmt.span().start as usize,
            )
            .is_some();
            append_props_from_var_decl(var_decl, source, jsdoc_typed, &mut parts);
        }
        // SVELTE-4-COMPAT: `export function NAME(...)` / `export class
        // NAME` are bindable props in Svelte 4 — `<Foo
        // bind:NAME={target}>` aliases the function/class reference
        // through `target`. Mirrors upstream svelte2tsx's
        // `addExport(node.name, false)` route in
        // `handleExportFunctionOrClass`: both let-exports and
        // function/class exports end up in the synthesized Props
        // shape (`createReturnElements(names, …)` enumerates ALL
        // exports for the non-`$$Props` path), with optional `?:`
        // markers since the consumer may omit them.
        if let Declaration::FunctionDeclaration(f) = &export_decl.declaration
            && let Some(id) = &f.id
        {
            parts.push(format!(
                "{}?: typeof {};",
                id.name.as_str(),
                id.name.as_str()
            ));
        }
        if let Declaration::ClassDeclaration(c) = &export_decl.declaration
            && let Some(id) = &c.id
        {
            parts.push(format!(
                "{}?: typeof {};",
                id.name.as_str(),
                id.name.as_str()
            ));
        }
    }
    if parts.is_empty() {
        return None;
    }
    // A name exported twice (a redeclared `export let`) is one prop:
    // upstream keeps its exports in a map keyed by name, so the last
    // declaration's entry stands, at the first one's position.
    let mut deduped: Vec<(&str, &String)> = Vec::with_capacity(parts.len());
    for part in &parts {
        let key = part
            .split(':')
            .next()
            .unwrap_or(part)
            .trim_end_matches('?')
            .trim();
        match deduped.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = part,
            None => deduped.push((key, part)),
        }
    }
    let parts: Vec<&String> = deduped.into_iter().map(|(_, part)| part).collect();
    let mut out = String::with_capacity(parts.iter().map(|p| p.len() + 2).sum::<usize>() + 4);
    out.push_str("{ ");
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(part);
    }
    out.push_str(" }");
    Some(out)
}

/// Extract a single property from `export { local as alias }`. Looks up
/// `local` in the program's top-level `let`/`const`/`var` declarations
/// to pick up its type annotation and initializer (which decides the
/// optional marker). When `local` has no annotation but does have an
/// annotation, the prop is typed `typeof <local>` — for a `let`, a
/// `function`, a `class` or an import alike. It is required when
/// `local` is a variable declared without an initializer, optional
/// otherwise (upstream's `addExport` takes `required` from the
/// declaration). The alias
/// becomes the public key so consumers write `<Foo {alias}=...>`.
fn append_prop_from_export_specifier(
    spec: &oxc_ast::ast::ExportSpecifier<'_>,
    program: &oxc_ast::ast::Program<'_>,
    source: &str,
    out: &mut Vec<String>,
) {
    // Re-export `export { X } from 'mod'` (source specifier on the
    // parent statement) and namespace re-exports don't declare a
    // component prop — the parent's `source` field catches re-exports;
    // here we only care about local-to-alias renames.
    let Some(alias) = module_export_name_str(&spec.exported) else {
        return;
    };
    let Some(local) = module_export_name_str(&spec.local) else {
        return;
    };
    let declarator = find_local_declarator(program, local);
    let ty_src = declarator
        .and_then(|d| d.type_annotation.as_ref())
        .map(|ty| ty.type_annotation.span())
        .and_then(|span| source.get(span.start as usize..span.end as usize))
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("typeof {local}"));
    // A variable declared without an initializer (`let name;`) is a
    // required prop, as upstream records `required: !initializer` for
    // every top-level declaration it may later see exported.
    let optional = if declarator.is_some_and(|d| d.init.is_none()) {
        ""
    } else {
        "?"
    };
    out.push(format!("{alias}{optional}: {ty_src};"));
}

/// Readable `str` from a `ModuleExportName` variant. Returns `None` for
/// `StringLiteral` — a string-literal alias like `export { foo as 'a-b' }`
/// isn't usable as an object-type key here (we'd have to quote it, and
/// the Svelte idiom doesn't produce them).
fn module_export_name_str<'a>(name: &'a ModuleExportName<'_>) -> Option<&'a str> {
    match name {
        ModuleExportName::IdentifierName(id) => Some(id.name.as_str()),
        ModuleExportName::IdentifierReference(id) => Some(id.name.as_str()),
        ModuleExportName::StringLiteral(_) => None,
    }
}

/// The top-level `let`/`const`/`var` declarator that binds `name` by
/// itself (not through a destructuring).
fn find_local_declarator<'p, 'a>(
    program: &'p oxc_ast::ast::Program<'a>,
    name: &str,
) -> Option<&'p oxc_ast::ast::VariableDeclarator<'a>> {
    program.body.iter().find_map(|stmt| {
        let Statement::VariableDeclaration(decl) = stmt else {
            return None;
        };
        decl.declarations.iter().find(|declarator| {
            matches!(&declarator.id, BindingPattern::BindingIdentifier(id) if id.name.as_str() == name)
        })
    })
}

fn append_props_from_var_decl(
    var_decl: &VariableDeclaration<'_>,
    source: &str,
    jsdoc_typed: bool,
    out: &mut Vec<String>,
) {
    for declarator in &var_decl.declarations {
        let id = match &declarator.id {
            BindingPattern::BindingIdentifier(id) => id,
            // `export let { a, b: [c, ...d] } = obj`: each name the
            // pattern binds, at any depth and rest elements included,
            // becomes an optional prop of its own inferred type
            // (upstream `addExportForBindingPattern`).
            BindingPattern::ObjectPattern(_) | BindingPattern::ArrayPattern(_) => {
                push_pattern_leaf_props(&declarator.id, out);
                continue;
            }
            BindingPattern::AssignmentPattern(_) => continue,
        };
        let name = id.name.as_str();
        let has_init = declarator.init.is_some();
        let ty_text: Option<&str> = declarator
            .type_annotation
            .as_ref()
            .map(|ty| ty.type_annotation.span())
            .and_then(|span| source.get(span.start as usize..span.end as usize));
        // An initializer makes the prop optional (caller can omit and
        // the default kicks in). No initializer + no type → required
        // `any`. No initializer + type → required of that type.
        let optional_marker = if has_init { "?" } else { "" };
        let ty_src = ty_text
            .map(ToOwned::to_owned)
            // Unannotated with an initializer: `typeof <name>` lets
            // TS pick up the initializer-inferred type (e.g.
            // `let translate = writable({x,y})` →
            // `Writable<{x,y}>`) instead of collapsing to `any`.
            // Mirrors upstream svelte2tsx's ExportedNames emit for
            // Svelte-4 prop types (`createReturnElementsType` →
            // `${key}?: typeof ${key}`).
            //
            // Unannotated with NO initializer: `typeof <name>` at
            // a `let <name>;` site narrows to `undefined` under
            // strict mode, rejecting consumer writes. Fall back to
            // `any` for that case — matches the prior behavior for
            // legitimately-uninitialised props.
            //
            // Critical: the `typeof <name>` form is embedded inside
            // `$$render`'s body scope where it resolves. Any
            // module-scope consumer of this type MUST route through
            // the `Awaited<ReturnType<typeof $$render>>['props']`
            // projection instead of naming the literal directly —
            // `contains_typeof_ref` below flags that.
            //
            // A JSDoc `@type` declares the type even without an
            // initializer, so `typeof <name>` reads it there too.
            .unwrap_or_else(|| {
                if has_init || jsdoc_typed {
                    format!("typeof {name}")
                } else {
                    "any".to_string()
                }
            });
        out.push(format!("{name}{optional_marker}: {ty_src};"));
    }
}

/// One prop for each name a destructuring `export let` / `export const`
/// binds, at any depth: upstream's `addExportForBindingPattern` walks
/// nested patterns and rest elements, skipping only array holes.
fn push_pattern_leaf_props(pat: &BindingPattern<'_>, out: &mut Vec<String>) {
    match pat {
        BindingPattern::BindingIdentifier(id) => {
            let name = id.name.as_str();
            out.push(format!("{name}?: typeof {name};"));
        }
        BindingPattern::AssignmentPattern(a) => push_pattern_leaf_props(&a.left, out),
        BindingPattern::ObjectPattern(o) => {
            for prop in &o.properties {
                push_pattern_leaf_props(&prop.value, out);
            }
            if let Some(rest) = &o.rest {
                push_pattern_leaf_props(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(a) => {
            for el in a.elements.iter().flatten() {
                push_pattern_leaf_props(el, out);
            }
            if let Some(rest) = &a.rest {
                push_pattern_leaf_props(&rest.argument, out);
            }
        }
    }
}

/// Cheap substring check: does a Props type-source string reference
/// any body-local via `typeof <name>`? Used by emit to decide whether
/// the literal is safe to name at module scope or must go through the
/// `Awaited<ReturnType<typeof $$render>>['props']` projection.
pub fn contains_typeof_ref(ty: &str) -> bool {
    // Match `typeof ` (with trailing space) — the regular TS grammar
    // form. Comments / string literals with the substring are not a
    // real concern because this synthesis never embeds user comments
    // into the output; it only concatenates structured type text.
    ty.contains("typeof ")
}

/// Does this expression look like a call to the `$props` rune?
///
/// Matches `$props()`, `$props<Type>()`, `$props<{...}>()`. Doesn't match
/// dotted variants (`$props.id()` — that's a different rune).
fn is_props_call_like(expr: &Expression<'_>) -> bool {
    let Expression::CallExpression(call) = expr else {
        return false;
    };
    matches!(&call.callee, Expression::Identifier(id) if id.name == "$props")
}

/// Top-level dispatcher for the `$props()` declarator's binding
/// pattern. Returns upstream's `withUnknown`: true when the object
/// pattern has a `...rest` element or any non-simple element (nested
/// pattern, non-static-identifier key). Only simple elements — a
/// static-identifier key bound to a plain identifier, optionally with
/// a default — contribute prop-surface entries; every other leaf is
/// collected `local_only` (script local, no prop key). A non-object
/// `$props()` binding (`let props = $props()`, array pattern) has no
/// prop surface at all and no widening: upstream's hard mode only
/// reads object binding patterns, and its typedef-emission gate
/// (`props.length > 0 || withUnknown`) stays false.
fn collect_props_destructure(
    pat: &BindingPattern<'_>,
    source: &str,
    out: &mut Vec<PropInfo>,
) -> bool {
    let BindingPattern::ObjectPattern(obj) = pat else {
        collect_from_binding(pat, source, out, true);
        return false;
    };
    let mut with_unknown = obj.rest.is_some();
    for prop in &obj.properties {
        let simple = matches!(&prop.key, PropertyKey::StaticIdentifier(_))
            && binding_value_is_simple(&prop.value);
        if !simple {
            with_unknown = true;
        }
        collect_from_object_property(prop, source, out, !simple);
    }
    if let Some(rest) = &obj.rest {
        collect_rest(&rest.argument, source, out, true, false);
    }
    with_unknown
}

/// True when a binding-property value is a plain identifier, possibly
/// with a default (`x` or `x = expr`). Mirrors upstream's
/// `ts.isIdentifier(element.name)` element test — anything else
/// (nested object/array pattern) is a non-simple element.
fn binding_value_is_simple(value: &BindingPattern<'_>) -> bool {
    match value {
        BindingPattern::BindingIdentifier(_) => true,
        BindingPattern::AssignmentPattern(asn) => {
            matches!(&asn.left, BindingPattern::BindingIdentifier(_))
        }
        _ => false,
    }
}

fn collect_from_binding(
    pat: &BindingPattern<'_>,
    source: &str,
    out: &mut Vec<PropInfo>,
    local_only: bool,
) {
    match pat {
        BindingPattern::ObjectPattern(obj) => {
            for prop in &obj.properties {
                collect_from_object_property(prop, source, out, local_only);
            }
            if let Some(rest) = &obj.rest {
                collect_rest(&rest.argument, source, out, true, local_only);
            }
        }
        // `let [a, b, c] = $props()` isn't a valid Svelte pattern ($props
        // returns an object), but be defensive.
        BindingPattern::ArrayPattern(arr) => {
            for el in arr.elements.iter().flatten() {
                collect_from_binding(el, source, out, local_only);
            }
        }
        BindingPattern::BindingIdentifier(id) => {
            let name = SmolStr::from(id.name.as_str());
            out.push(PropInfo {
                local_name: name.clone(),
                prop_key: name,
                range: Range::new(id.span.start, id.span.end),
                is_rest: false,
                local_only,
                has_default: false,
                is_bindable: false,
                default_type_text: None,
            });
        }
        BindingPattern::AssignmentPattern(asn) => {
            // `name = default` at the top level (no surrounding object
            // pattern key) — the local name is the LHS identifier and
            // `has_default` is true. Mostly hit through nested patterns;
            // top-level entries flow through `collect_from_object_property`
            // which sets has_default itself.
            let before = out.len();
            collect_from_binding(&asn.left, source, out, local_only);
            let inferred = infer_default_type(&asn.right, source);
            let bindable = is_bindable_call(&asn.right);
            for entry in &mut out[before..] {
                entry.has_default = true;
                if bindable && !entry.local_only {
                    entry.is_bindable = true;
                }
                if entry.default_type_text.is_none() {
                    entry.default_type_text = inferred.clone();
                }
            }
        }
    }
}

fn collect_from_object_property(
    prop: &BindingProperty<'_>,
    source: &str,
    out: &mut Vec<PropInfo>,
    local_only: bool,
) {
    // Shorthand `{ foo }` vs rename `{ foo: bar }` vs default-value
    // `{ foo = bar }` vs `{ foo: bar = baz }`. The local name lives in
    // `prop.value`; the prop key is `prop.key` (set when not shorthand);
    // a top-level AssignmentPattern in `prop.value` carries the default.
    let prop_key: Option<SmolStr> = match &prop.key {
        PropertyKey::StaticIdentifier(id) => Some(SmolStr::from(id.name.as_str())),
        PropertyKey::StringLiteral(s) | PropertyKey::StaticStringLiteral(s) => {
            s.value.as_str().map(SmolStr::from)
        }
        _ => None,
    };
    let before = out.len();
    let (has_default, inferred_default, bindable) = match &prop.value {
        BindingPattern::AssignmentPattern(asn) => (
            true,
            infer_default_type(&asn.right, source),
            is_bindable_call(&asn.right),
        ),
        _ => (false, None, false),
    };
    collect_from_binding(&prop.value, source, out, local_only);
    // Patch the entries this property added: their prop_key should
    // reflect the source property key (not the local name) for renames,
    // and `has_default` should propagate when this property carried the
    // default at its own level even if the local was a sub-pattern.
    //
    // Only a simple value (`{ foo: alias }` / `{ foo: alias = d }`)
    // gets the re-key — the single entry it added IS this property.
    // A nested pattern value (`{ user: { name } }`) must NOT re-key
    // its first leaf: `name` is not the component's `user` prop, and
    // the invented key used to surface in the synthesised
    // `$$ComponentProps` literal.
    if let Some(key) = prop_key
        && !prop.shorthand
        && binding_value_is_simple(&prop.value)
        && let Some(first) = out.get_mut(before)
    {
        first.prop_key = key;
    }
    if has_default {
        for entry in &mut out[before..] {
            entry.has_default = true;
            if bindable && !entry.local_only {
                entry.is_bindable = true;
            }
            if entry.default_type_text.is_none() {
                entry.default_type_text = inferred_default.clone();
            }
        }
    }
}

fn collect_rest(
    pat: &BindingPattern<'_>,
    source: &str,
    out: &mut Vec<PropInfo>,
    is_rest: bool,
    local_only: bool,
) {
    match pat {
        BindingPattern::BindingIdentifier(id) => {
            let name = SmolStr::from(id.name.as_str());
            out.push(PropInfo {
                local_name: name.clone(),
                prop_key: name,
                range: Range::new(id.span.start, id.span.end),
                is_rest,
                local_only,
                has_default: false,
                is_bindable: false,
                default_type_text: None,
            });
        }
        // Rest patterns holding further destructuring are allowed but
        // unusual; walk recursively.
        other => collect_from_binding(other, source, out, local_only),
    }
}

/// True when `expr` is a `$bindable(…)` call (with or without args).
/// Walks through parenthesised wrappers so `($bindable())` still
/// matches, and through an `as`-cast so `$bindable('') as string` does
/// too — upstream ExportedNames.ts's `handle$propsRune` unwraps the
/// as-expression before matching `$bindable` (`if (ts.isAsExpression
/// (call)) call = call.expression;`). No unwrap for `satisfies` or
/// non-null `!` — upstream doesn't either.
fn is_bindable_call(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::CallExpression(call) => matches!(
            &call.callee,
            Expression::Identifier(id) if id.name == "$bindable",
        ),
        Expression::ParenthesizedExpression(p) => is_bindable_call(&p.expression),
        Expression::TSAsExpression(a) => is_bindable_call(&a.expression),
        _ => false,
    }
}

/// Infer a TypeScript type from a JS literal default-value expression.
/// Mirrors upstream svelte2tsx's `getTypeForDefault` for the common
/// cases. Returns `None` for unrecognised expressions; callers fall
/// back to `any` in the synthesised typedef.
///
/// Notably `null` and `undefined` default values widen to `None`
/// (caller emits `any`) rather than the literal `null` / `undefined`
/// type — consumers passing real values would otherwise fail. Matches
/// upstream's behaviour for the same reason: `let { x = null } =
/// $props()` is the canonical "no real default" pattern, and binding
/// the prop type to `null` is almost always wrong.
fn infer_default_type(expr: &Expression<'_>, source: &str) -> Option<SmolStr> {
    // `$bindable(default)` / `$bindable()` — upstream runs the ladder on
    // `$bindable`'s first argument (or `any` when absent). Checked on the
    // RAW expression, matching upstream's `ts.isCallExpression` test (no
    // paren unwrap).
    if let Expression::CallExpression(call) = expr
        && matches!(&call.callee, Expression::Identifier(id) if id.name == "$bindable")
    {
        return call
            .arguments
            .first()
            .and_then(|a| a.as_expression())
            .and_then(|e| infer_default_type(e, source));
    }
    // Mirror upstream svelte2tsx's exact default-type ladder
    // (ExportedNames.ts:335-355). ONLY these forms map to a concrete
    // type; everything else widens to `any` (caller emits `any`).
    //
    // We previously recognised MORE than upstream — template literals
    // and bigint as `string`/`number`, function expressions as
    // `Function`, and unwrapped parentheses — which made us STRICTER
    // (e.g. `let { x = `a` } = $props()` typed `x` as `string`, firing a
    // false TS2322 on a non-string value upstream accepts). Those now
    // fall through to `any`, matching upstream.
    match expr {
        // `value as Foo` — upstream's ladder checks the cast first and
        // uses the cast's type annotation verbatim. Listed before the
        // literal arms so a cast around a literal keeps the asserted type.
        Expression::TSAsExpression(t) => source
            .get(t.type_annotation.span().start as usize..t.type_annotation.span().end as usize)
            .map(SmolStr::from),
        Expression::StringLiteral(_) => Some(SmolStr::new_static("string")),
        Expression::NumericLiteral(_) => Some(SmolStr::new_static("number")),
        Expression::BooleanLiteral(_) => Some(SmolStr::new_static("boolean")),
        // Identifier (not `undefined`) → `typeof <name>` (upstream
        // ExportedNames.ts:346-348). `null` / `undefined` are placeholder
        // defaults that widen to `any`.
        Expression::Identifier(id) if id.name != "undefined" => {
            Some(SmolStr::from(format!("typeof {}", id.name)))
        }
        Expression::ArrowFunctionExpression(_) => Some(SmolStr::new_static("Function")),
        Expression::ObjectExpression(_) => Some(SmolStr::new_static("Record<string, any>")),
        Expression::ArrayExpression(_) => Some(SmolStr::new_static("any[]")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxc_allocator::Allocator;
    use svn_parser::{ScriptLang, parse_script_body};

    fn props(src: &str) -> Vec<String> {
        let alloc = Allocator::default();
        let parsed = parse_script_body(&alloc, src, ScriptLang::Ts);
        build_with_probe(&parsed.program, src)
            .destructures
            .into_iter()
            .map(|p| p.local_name.to_string())
            .collect()
    }

    /// default_type_text of the single prop in `let { x = DEFAULT } = $props();`.
    fn default_type(default_expr: &str) -> Option<String> {
        let alloc = Allocator::default();
        let src = format!("let {{ x = {default_expr} }} = $props();");
        let parsed = parse_script_body(&alloc, &src, ScriptLang::Ts);
        build_with_probe(&parsed.program, &src)
            .destructures
            .into_iter()
            .find(|p| p.local_name == "x")
            .and_then(|p| p.default_type_text.map(|t| t.to_string()))
    }

    #[test]
    fn default_type_matches_upstream_ladder() {
        // Concrete-type forms (upstream ExportedNames.ts:335-355).
        assert_eq!(default_type("'s'").as_deref(), Some("string"));
        assert_eq!(default_type("1").as_deref(), Some("number"));
        assert_eq!(default_type("true").as_deref(), Some("boolean"));
        assert_eq!(default_type("{}").as_deref(), Some("Record<string, any>"));
        assert_eq!(default_type("[]").as_deref(), Some("any[]"));
        assert_eq!(default_type("() => {}").as_deref(), Some("Function"));
        // Identifier → `typeof <name>` (matches upstream `g?: typeof foo`).
        assert_eq!(default_type("foo").as_deref(), Some("typeof foo"));
        // $bindable recurses on its arg.
        assert_eq!(default_type("$bindable(1)").as_deref(), Some("number"));
        assert_eq!(default_type("$bindable()"), None);
        // `value as Foo` uses the cast's type annotation verbatim.
        assert_eq!(default_type("v as Foo").as_deref(), Some("Foo"));
    }

    #[test]
    fn default_type_widens_extra_forms_to_any_like_upstream() {
        // Forms upstream does NOT recognise — must widen to `any` (None),
        // not a narrower type (which would be STRICTER → false TS2322).
        assert_eq!(default_type("`tpl`"), None); // template literal
        assert_eq!(default_type("10n"), None); // bigint
        assert_eq!(default_type("function () {}"), None); // function expression
        assert_eq!(default_type("(0)"), None); // parenthesized (no unwrap)
        assert_eq!(default_type("null"), None);
        assert_eq!(default_type("undefined"), None);
    }

    #[test]
    fn empty_script_returns_empty() {
        assert!(props("").is_empty());
    }

    #[test]
    fn no_props_call_returns_empty() {
        assert!(props("const x = 1;").is_empty());
    }

    #[test]
    fn simple_shorthand_prop() {
        assert_eq!(props("let { foo } = $props();"), vec!["foo"]);
    }

    #[test]
    fn multiple_shorthand_props() {
        assert_eq!(props("let { a, b, c } = $props();"), vec!["a", "b", "c"]);
    }

    #[test]
    fn prop_with_default() {
        assert_eq!(props("let { foo = 'bar' } = $props();"), vec!["foo"]);
    }

    #[test]
    fn renamed_prop_returns_local_name() {
        // `{ class: classValue }` — local binding is `classValue`, NOT `class`.
        // Using `class` would produce `void class;` which is a JS reserved-
        // word error. The local_name is what we record.
        assert_eq!(
            props("let { class: classValue } = $props();"),
            vec!["classValue"]
        );
    }

    #[test]
    fn renamed_with_default() {
        assert_eq!(
            props("let { class: classValue = 'default' } = $props();"),
            vec!["classValue"]
        );
    }

    #[test]
    fn rest_prop() {
        let src = "let { foo, ...rest } = $props();";
        assert_eq!(props(src), vec!["foo", "rest"]);
    }

    #[test]
    fn rest_is_flagged_on_info() {
        let src = "let { a, ...rest } = $props();";
        let alloc = Allocator::default();
        let parsed = parse_script_body(&alloc, src, ScriptLang::Ts);
        let info = build_with_probe(&parsed.program, src).destructures;
        assert_eq!(info.len(), 2);
        assert!(!info[0].is_rest);
        assert!(info[1].is_rest);
    }

    #[test]
    fn typed_destructuring() {
        assert_eq!(
            props("let { foo, bar }: { foo: string; bar: number } = $props();"),
            vec!["foo", "bar"]
        );
    }

    #[test]
    fn generic_props_call() {
        assert_eq!(
            props("let { foo } = $props<{ foo: string }>();"),
            vec!["foo"]
        );
    }

    #[test]
    fn props_dot_id_not_recognized_as_props_call() {
        // $props.id() is a different rune; `foo` there isn't a component prop.
        assert!(props("let foo = $props.id();").is_empty());
    }

    #[test]
    fn props_not_at_top_level_ignored() {
        // $props() inside a function isn't valid Svelte; don't extract.
        let src = "function f() { let { foo } = $props(); }";
        assert!(props(src).is_empty());
    }

    #[test]
    fn comment_between_destructured_props() {
        let src = "let {\n  a,\n  /* b comment */\n  b,\n  // c comment\n  c,\n} = $props();";
        assert_eq!(props(src), vec!["a", "b", "c"]);
    }

    #[test]
    fn generics_in_bindable_default() {
        // $bindable<Record<string, number>>({}) — generic args with commas
        // inside < > which trips character-level parsers but not oxc.
        let src = "let { members = $bindable<Record<string, number>>({}), count = 0 } = $props();";
        assert_eq!(props(src), vec!["members", "count"]);
    }

    #[test]
    fn prop_name_with_dollar_suffix() {
        assert_eq!(props("let { parent$ } = $props();"), vec!["parent$"]);
    }

    #[test]
    fn bindable_through_as_cast() {
        // `value = $bindable('') as string` — the as-cast wraps the
        // $bindable call; the prop is still bindable. Upstream
        // ExportedNames.ts's handle$propsRune unwraps the as-expression
        // before matching `$bindable` (`if (ts.isAsExpression(call))
        // call = call.expression;`), so `__sveltets_$$bindings` includes
        // the prop. Without the unwrap, a consumer's `bind:value` fires
        // a false TS2322 against the bindings literal union.
        let alloc = Allocator::default();
        let src = "let { value = $bindable('') as string, other = $bindable(0) } = $props();";
        let parsed = parse_script_body(&alloc, src, ScriptLang::Ts);
        let info = build_with_probe(&parsed.program, src);
        let bindable: Vec<&str> = info
            .destructures
            .iter()
            .filter(|p| p.is_bindable)
            .map(|p| p.prop_key.as_str())
            .collect();
        assert_eq!(bindable, vec!["value", "other"]);
    }

    #[test]
    fn nested_destructuring_recurses() {
        // let { outer: { inner } } = $props() — inner is a leaf binding.
        let src = "let { outer: { inner } } = $props();";
        assert_eq!(props(src), vec!["inner"]);
    }

    /// `(prop-surface keys, with_unknown)` for a $props() destructure.
    fn prop_surface(src: &str) -> (Vec<String>, bool) {
        let alloc = Allocator::default();
        let parsed = parse_script_body(&alloc, src, ScriptLang::Ts);
        let info = build_with_probe(&parsed.program, src);
        let keys = info
            .destructures
            .iter()
            .filter(|p| !p.local_only && !p.is_rest)
            .map(|p| p.prop_key.to_string())
            .collect();
        (keys, info.props_with_unknown)
    }

    #[test]
    fn nested_pattern_widens_and_drops_invented_keys() {
        // Upstream handle$propsRune: a non-identifier element
        // (`user: { name }`) sets withUnknown and contributes NO prop
        // key — `{ age: any } & Record<string, any>`. The nested leaf
        // `name` is a script local, never a top-level prop, and must
        // not be re-keyed to `user`.
        let (keys, unknown) = prop_surface("let { user: { name }, age } = $props();");
        assert_eq!(keys, vec!["age"]);
        assert!(unknown);
    }

    #[test]
    fn all_nested_pattern_leaves_yield_bare_record() {
        // `{ user: { name, age } }` — upstream emits bare
        // `Record<string, any>`: no invented `user` requirement, no
        // `age` key from the second leaf.
        let (keys, unknown) = prop_surface("let { user: { name, age } } = $props();");
        assert!(keys.is_empty());
        assert!(unknown);
    }

    #[test]
    fn rest_element_sets_with_unknown() {
        // `{ a, ...rest }` — the dotDotDotToken element sets
        // withUnknown upstream (`{ a: any } & Record<string, any>`).
        let (keys, unknown) = prop_surface("let { a, ...rest } = $props();");
        assert_eq!(keys, vec!["a"]);
        assert!(unknown);
    }

    #[test]
    fn simple_destructure_stays_closed() {
        let (keys, unknown) = prop_surface("let { a, b = 1, c: renamed } = $props();");
        assert_eq!(keys, vec!["a", "b", "c"]);
        assert!(!unknown);
    }

    #[test]
    fn bare_identifier_props_binding_has_no_prop_surface() {
        // `let props = $props()` — upstream's hard mode only reads
        // object binding patterns; a bare identifier contributes no
        // prop keys and no widening (no typedef is synthesised).
        let (keys, unknown) = prop_surface("let props = $props();");
        assert!(keys.is_empty());
        assert!(!unknown);
    }

    #[test]
    fn ranges_point_at_local_identifier() {
        let src = "let { foo } = $props();";
        let alloc = Allocator::default();
        let parsed = parse_script_body(&alloc, src, ScriptLang::Ts);
        let info = build_with_probe(&parsed.program, src).destructures;
        assert_eq!(info.len(), 1);
        assert_eq!(info[0].range.slice(src), "foo");
    }

    fn props_type(src: &str) -> Option<String> {
        let alloc = Allocator::default();
        let parsed = parse_script_body(&alloc, src, ScriptLang::Ts);
        build_with_probe(&parsed.program, src).type_text
    }

    #[test]
    fn props_type_from_destructure_annotation() {
        let src = "let { foo }: { foo: string } = $props();";
        assert_eq!(props_type(src).as_deref(), Some("{ foo: string }"));
    }

    #[test]
    fn props_type_ignores_type_argument() {
        // `$props` takes no type argument; svelte2tsx types the props
        // from the destructure as for an untyped call, and the compiler
        // reports the argument.
        let src = "let { foo } = $props<{ foo: string }>();";
        assert_eq!(props_type(src), props_type("let { foo } = $props();"));
    }

    #[test]
    fn props_type_none_for_untyped_props_call() {
        assert_eq!(props_type("let { foo } = $props();"), None);
    }

    #[test]
    fn synth_props_type_from_single_export_let_with_type() {
        let src = "export let b: (v: string) => void;";
        assert_eq!(
            props_type(src).as_deref(),
            Some("{ b: (v: string) => void; }")
        );
    }

    #[test]
    fn synth_props_type_makes_default_initialized_optional() {
        let src = "export let count: number = 0;";
        assert_eq!(props_type(src).as_deref(), Some("{ count?: number; }"));
    }

    #[test]
    fn synth_props_type_no_type_no_default_is_any_required() {
        let src = "export let data;";
        assert_eq!(props_type(src).as_deref(), Some("{ data: any; }"));
    }

    #[test]
    fn synth_props_type_no_type_with_default_is_typeof_optional() {
        // Unannotated-with-initializer emits `typeof <name>` so
        // downstream consumers see the initializer-inferred type
        // (number in this case) rather than collapsing to `any`.
        // `has_init = true` path in `append_props_from_var_decl`.
        let src = "export let count = 42;";
        assert_eq!(
            props_type(src).as_deref(),
            Some("{ count?: typeof count; }")
        );
    }

    #[test]
    fn synth_props_type_multiple_export_lets() {
        let src = "export let a: string;\nexport let b: number = 1;";
        assert_eq!(
            props_type(src).as_deref(),
            Some("{ a: string; b?: number; }")
        );
    }

    #[test]
    fn synth_props_type_treats_export_const_like_export_let() {
        // `export const foo: T = v` → read-only prop; still contributes
        // a (optional) property to the synthesized type.
        let src = "export const foo: string = 'x';";
        assert_eq!(props_type(src).as_deref(), Some("{ foo?: string; }"));
    }

    #[test]
    fn props_call_wins_over_export_let() {
        // A script with BOTH `$props()` (annotated) and a stray `export
        // let` should prefer the explicit `$props()` annotation.
        let src = "export let stray: number;\nlet { foo }: { foo: string } = $props();";
        assert_eq!(props_type(src).as_deref(), Some("{ foo: string }"));
    }

    #[test]
    fn export_fn_contributes_svelte4_prop() {
        // In Svelte-4 mode, `export function NAME` is a bindable prop —
        // `<Foo bind:NAME={target}>` aliases the function reference.
        // Mirrors upstream svelte2tsx's `addExport(node.name, false)` path
        // in `handleExportFunctionOrClass`.
        let src = "export function helper() {}";
        assert_eq!(
            props_type(src).as_deref(),
            Some("{ helper?: typeof helper; }")
        );
    }

    #[test]
    fn export_fn_skipped_in_runes_mode() {
        // Runes-mode counterpart: `let x = $state(); export function
        // foo()` keeps `props` empty — `export function` routes
        // through the Exports field, NOT props (matches
        // `runes-only-export.v5`'s `props: Record<string, never>`).
        let src = "let x = $state();\nexport function helper() {}";
        assert_eq!(props_type(src), None);
    }

    #[test]
    fn export_const_skipped_in_runes_mode() {
        // Runes mode: `export const reset = …` is an EXPORT, not a prop.
        // It must not become a settable prop. Mirrors upstream's runes handling
        // (props from $props() only; exports via the Exports type).
        let src = "let count = $state(0);\nexport const reset = () => { count = 0; };";
        assert_eq!(props_type(src), None);
    }

    #[test]
    fn export_const_does_not_shadow_props_destructure_in_runes_mode() {
        // The dangerous case: an untyped `$props()` destructure leaves
        // `type_text` None, so pre-fix Shape 4 synthesised `{ foo?: any }`
        // from the export and overrode the real props. Post-fix the
        // export contributes nothing, so the $props() destructure path
        // owns the props (type_text stays None here).
        let src = "let { a } = $props();\nexport const foo = 1;";
        assert_eq!(props_type(src), None);
    }

    #[test]
    fn export_specifier_skipped_in_runes_mode() {
        // `export { local as alias }` is the Svelte-4 reserved-name
        // idiom; in runes mode it's an export, never a prop.
        let src = "let count = $state(0);\nconst cls = '';\nexport { cls as class };";
        assert_eq!(props_type(src), None);
    }

    #[test]
    fn export_type_alias_does_not_contribute_props() {
        let src = "export type Foo = number;";
        assert_eq!(props_type(src), None);
    }

    #[test]
    fn dollar_dollar_props_fallback_when_no_props_call() {
        // Svelte-4 `interface $$Props { ... }` convention. With no
        // `$props()` call, $$Props is the Props type source.
        let src = "interface $$Props { foo: number }";
        assert_eq!(props_type(src).as_deref(), Some("$$Props"));
    }

    #[test]
    fn props_call_wins_over_dollar_dollar_props() {
        // If both are present, the explicit `$props()` annotation wins.
        let src = "interface $$Props { foo: number }\nlet { bar }: { bar: string } = $props();";
        assert_eq!(props_type(src).as_deref(), Some("{ bar: string }"));
    }

    #[test]
    fn export_let_wins_over_nothing_but_not_over_dollar_dollar_props() {
        // $$Props wins over the export-let fallback (both are Svelte-4
        // conventions, but $$Props is more explicit and newer).
        let src = "interface $$Props { foo: number }\nexport let stray: number;";
        assert_eq!(props_type(src).as_deref(), Some("$$Props"));
    }

    #[test]
    fn export_specifier_rename_contributes_class_prop() {
        // Svelte 4 pattern: rename a local to a JS reserved name so it
        // can be used as a component prop.
        let src = "let className: any = \"\";\nexport { className as class };";
        assert_eq!(props_type(src).as_deref(), Some("{ class?: any; }"));
    }

    #[test]
    fn export_specifier_preserves_local_type() {
        let src = "let n: number = 0;\nexport { n as count };";
        assert_eq!(props_type(src).as_deref(), Some("{ count?: number; }"));
    }

    #[test]
    fn export_specifier_without_init_is_required() {
        // Upstream's named export takes `required` from the variable's
        // declaration, which records `!initializer`.
        let src = "let n: number;\nexport { n as count };";
        assert_eq!(props_type(src).as_deref(), Some("{ count: number; }"));
    }

    #[test]
    fn export_specifier_unannotated_with_init_uses_typeof_local() {
        // `let className = ''; export { className as class };` — no
        // annotation, but the initializer infers `string`. Upstream's
        // createReturnElementsType falls back to `typeof <local>` when
        // no type was recorded, so a consumer passing `class={123}`
        // fires TS2322. Collapsing to `any` here silently accepted it.
        let src = "let className = \"\";\nexport { className as class };";
        assert_eq!(
            props_type(src).as_deref(),
            Some("{ class?: typeof className; }")
        );
    }

    #[test]
    fn export_specifier_unannotated_without_init_uses_typeof_local() {
        // No annotation: upstream types the prop as `typeof <local>`
        // regardless of an initializer.
        let src = "let x;\nexport { x as y };";
        assert_eq!(props_type(src).as_deref(), Some("{ y: typeof x; }"));
    }

    #[test]
    fn export_specifier_of_function_or_missing_local_uses_typeof() {
        // `export { reset }` of a function (or class, import, or an
        // undeclared name) is an optional `typeof reset` prop, so a
        // consumer omitting it is not an error.
        let src = "function reset() {}\nexport { reset };";
        assert_eq!(
            props_type(src).as_deref(),
            Some("{ reset?: typeof reset; }")
        );
        let src = "export { missing as foo };";
        assert_eq!(
            props_type(src).as_deref(),
            Some("{ foo?: typeof missing; }")
        );
    }

    #[test]
    fn export_specifier_combined_with_export_let() {
        let src =
            "export let width = 40;\nlet className: any = \"\";\nexport { className as class };";
        assert_eq!(
            props_type(src).as_deref(),
            Some("{ width?: typeof width; class?: any; }")
        );
    }

    // ---------- PropsInfo::build tests ----------

    fn build_with_probe(program: &oxc_ast::ast::Program<'_>, src: &str) -> PropsInfo {
        let mut bound = std::collections::HashSet::new();
        crate::collect_top_level_bindings(program, &mut bound);
        let mut probe = crate::RunesProbe::new(crate::RunesRule::Svelte2tsx, &bound);
        probe.scan_program(program);
        PropsInfo::build(program, src, probe.found)
    }

    fn build(src: &str) -> PropsInfo {
        let alloc = Allocator::default();
        let parsed = parse_script_body(&alloc, src, ScriptLang::Ts);
        build_with_probe(&parsed.program, src)
    }

    #[test]
    fn props_declaration_shape_and_type_comment() {
        let info = build("\n  let { a } = $props();");
        assert!(info.props_object_pattern);
        assert!(info.props_type_comment.is_none());
        assert_eq!(
            build("type $$Props = { a: 1 };").type_text.as_deref(),
            Some("$$Props")
        );
        assert_eq!(
            build("export interface $$Props { a: 1 }")
                .type_text
                .as_deref(),
            Some("$$Props")
        );
        // Anchored right after the `let` keyword.
        assert_eq!(info.props_decl_anchor, Some(6));

        assert!(!build("let props = $props();").props_object_pattern);

        // A leading `@type` comment, on its own line or at the very start.
        assert!(
            build("/** @type {{ a: 1 }} */\nlet { a } = $props();")
                .props_type_comment
                .is_some()
        );
        assert!(
            build("foo();\n/** @type {P} */ let { a } = $props();")
                .props_type_comment
                .is_some()
        );
        assert!(
            build("let\n /** @type {P} */ { a } = $props();")
                .props_type_comment
                .is_some()
        );
        // Not leading: on the previous token's line, or `@typedef`.
        assert!(
            build("foo(); /** @type {P} */\nlet { a } = $props();")
                .props_type_comment
                .is_none()
        );
        assert!(
            build("/** @typedef {{a: 1}} P */\nlet { a } = $props();")
                .props_type_comment
                .is_none()
        );

        // A later declarator anchors after its comma.
        let info = build("let x = 1, { a } = $props();");
        assert_eq!(info.props_decl_anchor, Some(10));
    }

    #[test]
    fn props_info_default_is_none() {
        let info = build("");
        assert_eq!(info.source, PropsSource::None);
        assert_eq!(info.type_text, None);
        assert_eq!(info.type_root_name, None);
        assert!(info.destructures.is_empty());
    }

    #[test]
    fn props_info_rune_annotation_source() {
        let info = build("let { foo }: { foo: string } = $props();");
        assert_eq!(info.source, PropsSource::RuneAnnotation);
        assert_eq!(info.type_text.as_deref(), Some("{ foo: string }"));
        assert_eq!(info.type_root_name, None); // literal shape
        let names: Vec<&str> = info
            .destructures
            .iter()
            .map(|p| p.local_name.as_str())
            .collect();
        assert_eq!(names, vec!["foo"]);
    }

    #[test]
    fn props_info_type_argument_is_not_a_type_source() {
        let typed = build("let { a, b } = $props<Props>();");
        let untyped = build("let { a, b } = $props();");
        assert_eq!(typed.source, untyped.source);
        assert_eq!(typed.type_text, untyped.type_text);
        assert_eq!(typed.type_root_name, untyped.type_root_name);
        let names: Vec<&str> = typed
            .destructures
            .iter()
            .map(|p| p.local_name.as_str())
            .collect();
        assert_eq!(names, vec!["a", "b"]);
    }

    #[test]
    fn props_info_legacy_interface() {
        let info = build("interface $$Props { foo: number }");
        assert_eq!(info.source, PropsSource::LegacyInterface);
        assert_eq!(info.type_text.as_deref(), Some("$$Props"));
        assert_eq!(info.type_root_name.as_deref(), Some("$$Props"));
        assert!(info.destructures.is_empty());
    }

    #[test]
    fn props_info_synthesised_from_export_let() {
        let info = build("export let width: number;\nexport let count = 0;");
        assert_eq!(info.source, PropsSource::SynthesisedFromExports);
        assert_eq!(
            info.type_text.as_deref(),
            Some("{ width: number; count?: typeof count; }")
        );
        assert_eq!(info.type_root_name, None); // literal shape
        assert!(info.destructures.is_empty());
    }

    #[test]
    fn props_info_rune_annotation_wins_over_export_let() {
        // Priority order: explicit $props() annotation beats a stray
        // export let (pathological but possible in migration code).
        let info = build("export let stray: number;\nlet { foo }: { foo: string } = $props();");
        assert_eq!(info.source, PropsSource::RuneAnnotation);
        assert_eq!(info.type_text.as_deref(), Some("{ foo: string }"));
    }

    #[test]
    fn props_info_rune_annotation_wins_over_legacy_interface() {
        let info =
            build("interface $$Props { foo: number }\nlet { bar }: { bar: string } = $props();");
        assert_eq!(info.source, PropsSource::RuneAnnotation);
        assert_eq!(info.type_text.as_deref(), Some("{ bar: string }"));
    }

    #[test]
    fn props_info_legacy_interface_wins_over_export_let() {
        let info = build("interface $$Props { foo: number }\nexport let stray: number;");
        assert_eq!(info.source, PropsSource::LegacyInterface);
        assert_eq!(info.type_text.as_deref(), Some("$$Props"));
    }

    #[test]
    fn props_info_untyped_props_call_has_destructures_but_no_type() {
        let info = build("let { foo, bar } = $props();");
        assert_eq!(info.source, PropsSource::None);
        assert_eq!(info.type_text, None);
        let names: Vec<&str> = info
            .destructures
            .iter()
            .map(|p| p.local_name.as_str())
            .collect();
        assert_eq!(names, vec!["foo", "bar"]);
    }

    #[test]
    fn root_type_name_of_handles_common_shapes() {
        assert_eq!(root_type_name_of("Props").as_deref(), Some("Props"));
        assert_eq!(root_type_name_of("Props<T>").as_deref(), Some("Props"));
        assert_eq!(
            root_type_name_of("ChannelMessageProps").as_deref(),
            Some("ChannelMessageProps")
        );
        assert_eq!(root_type_name_of("  Props").as_deref(), Some("Props"));
        assert_eq!(root_type_name_of("$$Props").as_deref(), Some("$$Props"));
        assert_eq!(root_type_name_of("_Private").as_deref(), Some("_Private"));
        // Literal shapes / tuples / unions start with non-identifier chars.
        assert_eq!(root_type_name_of("{ foo: string }"), None);
        assert_eq!(root_type_name_of("[string, number]"), None);
        assert_eq!(root_type_name_of(""), None);
        // Non-ASCII identifier characters are part of the name, too.
        assert_eq!(root_type_name_of("Über<T>").as_deref(), Some("Über"));
    }
}
