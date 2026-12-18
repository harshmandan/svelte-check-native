//! `export default __svn_component_default;` declaration emission.
//!
//! Pulled out of `lib.rs` so the (large) TS path and the (small) JS
//! path can be read together. Two entry points used by the main flow:
//!
//! - [`emit_default_export_declarations_js`] — the JS-overlay shape:
//!   a JSDoc-typed const (`Component<…>` or the shim's
//!   `__SvnIsomorphicComponent<…>`) + `export default`. No interfaces,
//!   no class declarations (TS-only constructs would abort tsgo's
//!   whole-program check on JS overlays).
//! - [`emit_default_export_declarations_ts`] — the TS-overlay shape:
//!   a `__svn_isomorphic_component(…)` call for a non-generic component,
//!   `interface $$IsomorphicComponent` (plus an optional class wrapper
//!   for the Props case) for a generic one, and the Svelte-4 widening
//!   intersections.
//!

use std::fmt::Write;

use smol_str::SmolStr;
use svn_parser::Fragment;

use crate::emit_buffer::EmitBuffer;
// SVELTE-4-COMPAT: `<slot>` detection.
use crate::svelte4::compat::{fragment_contains_default_slot, fragment_contains_slot};
use crate::util::{generic_arg_names, render_class_name};
use svn_analyze::AmbientRefs;

/// JS-overlay default-export shape — upstream's
/// `addSimpleComponentExport` for a JS file under `emitJsDoc`, written
/// with JSDoc types because a JS overlay cannot hold TS syntax.
///
/// Same choice as the TS path: a runes component without slots or
/// events is a plain Svelte 5 `Component<Props, Exports, Bindings>`
/// (upstream's `__sveltets_2_fn_component`); anything else is the
/// isomorphic component (`__sveltets_2_isomorphic_component[_slots]`),
/// constructible and callable, whose instance carries the component's
/// events and slots.
///
/// For a legacy (non-runes) component the props and slots go through
/// upstream's `__sveltets_2_partial` treatment: an `undefined`-typed
/// entry becomes `any`. A reference to `$$props` / `$$restProps` adds
/// the any-prop index signature (`__sveltets_2_partial_with_any`).
///
/// The const is exported and paired with a same-named `@typedef`, so
/// `import C from './C.svelte'` gives `C` both a value and a type
/// meaning (the instance type), as upstream's declaration merge does.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_default_export_declarations_js(
    buf: &mut EmitBuffer,
    fragment: &Fragment,
    source: &str,
    render_name: &SmolStr,
    runes_mode: bool,
    has_events: bool,
    ambients: AmbientRefs,
    annotation: Option<&StaticAnnotation>,
    optional_props: &[SmolStr],
) {
    let render = format!("Awaited<ReturnType<typeof {render_name}>>");
    // For a project with `isolatedDeclarations` (content mapper only)
    // the export is typed either by an annotation written from the
    // source, or, where there is none to write, from the render
    // function's result as a value: read off `typeof` the render
    // function, TypeScript would have to write that function into the
    // declarations and report it instead of this const.
    if crate::util::isolated_declarations() {
        let fn_component = runes_mode && !fragment_contains_slot(fragment) && !has_events;
        let instance = if fn_component {
            "ReturnType"
        } else {
            "InstanceType"
        };
        match annotation {
            Some(StaticAnnotation::Simple { annotation, .. }) => {
                let _ = writeln!(buf, "/** @type {{{annotation}}} */");
                let _ = writeln!(
                    buf,
                    "export const __svn_component_default = /** @type {{any}} */ (null);"
                );
            }
            _ if fn_component => {
                let _ = writeln!(
                    buf,
                    "export const __svn_component_default = __svn_fn_component(__svn_rendered({render_name}()));"
                );
            }
            _ => {
                // svelte2tsx's own chain: a legacy component's props
                // through `__sveltets_2_partial`, which makes the ones
                // with a default optional.
                let mut rendered = format!("__svn_rendered({render_name}())");
                if !runes_mode {
                    let partial = if ambients.props || ambients.rest_props {
                        "__svn_partial_with_any"
                    } else {
                        "__svn_partial"
                    };
                    rendered = if optional_props.is_empty() {
                        format!("{partial}({rendered})")
                    } else {
                        let names: Vec<String> = optional_props
                            .iter()
                            .map(|name| format!("'{name}'"))
                            .collect();
                        format!("{partial}([{}], {rendered})", names.join(","))
                    };
                }
                let component = if fragment_contains_slot(fragment) {
                    "__svn_isomorphic_component_slots"
                } else {
                    "__svn_isomorphic_component"
                };
                let _ = writeln!(
                    buf,
                    "export const __svn_component_default = {component}({rendered});"
                );
            }
        }
        let _ = writeln!(
            buf,
            "/** @typedef {{{instance}<typeof __svn_component_default>}} __svn_component_default */"
        );
        buf.push_str("export default __svn_component_default;\n");
        return;
    }
    // SVELTE-4-COMPAT: a template with a `<slot>` keeps the class component shape.
    if runes_mode && !fragment_contains_slot(fragment) && !has_events {
        let _ = writeln!(
            buf,
            "/** @type {{import('svelte').Component<{render}['props'], {render}['exports'], {render}['bindings']>}} */"
        );
        let _ = writeln!(
            buf,
            "export const __svn_component_default = /** @type {{any}} */ (null);"
        );
        let _ = writeln!(
            buf,
            "/** @typedef {{ReturnType<typeof __svn_component_default>}} __svn_component_default */"
        );
        buf.push_str("export default __svn_component_default;\n");
        return;
    }
    let (props, slots) = if runes_mode {
        (format!("{render}['props']"), format!("{render}['slots']"))
    } else {
        (
            format!("__SvnExpand<__SvnPropsAnyFallback<{render}['props']>>"),
            format!("__SvnExpand<__SvnSlotsAnyFallback<{render}['slots']>>"),
        )
    };
    let widened = if ambients.props || ambients.rest_props {
        format!("{props} & __SvnAllProps")
    } else {
        props.clone()
    };
    // SVELTE-4-COMPAT: a default `<slot>` adds the slotted children to the props.
    let props_arg = if fragment_contains_default_slot(fragment, source) {
        format!("__SvnSvelte4SlotedProps<{props}, {widened}>")
    } else {
        widened
    };
    let _ = writeln!(
        buf,
        "/** @type {{__SvnIsomorphicComponent<{props_arg}, {render}['events'], {slots}, {render}['exports'], {render}['bindings']>}} */"
    );
    let _ = writeln!(
        buf,
        "export const __svn_component_default = /** @type {{any}} */ (null);"
    );
    let _ = writeln!(
        buf,
        "/** @typedef {{InstanceType<typeof __svn_component_default>}} __svn_component_default */"
    );
    buf.push_str("export default __svn_component_default;\n");
}

/// The component's type as the source alone states it, which
/// svelte2tsx annotates the default export with for a project that sets
/// `isolatedDeclarations` (`addComponentExport.ts`, content mapper
/// only).
pub(crate) enum StaticAnnotation {
    /// The annotation of a component without generics:
    /// `import("svelte").Component<…>` or the isomorphic component,
    /// and the events it was written with (none for the former).
    Simple {
        annotation: String,
        events: Option<String>,
    },
    /// The surfaces of a generic component, written into its
    /// `$$IsomorphicComponent` interface in place of projections of the
    /// render function.
    Generic {
        props: String,
        events: String,
        slots: String,
        exports: String,
        bindings: String,
    },
}

/// What svelte2tsx annotates the default export with, or `None` where
/// a surface is not statically known and the export stays inferred.
pub(crate) fn static_annotation(
    inputs: &crate::svelte2tsx_nodes::static_component_type::StaticInputs<'_>,
    generic: bool,
) -> Option<StaticAnnotation> {
    if generic {
        let strict = inputs.events.strict || inputs.runes_mode;
        let surfaces = inputs.surfaces(strict, inputs.generic_names)?;
        return Some(StaticAnnotation::Generic {
            props: surfaces.props,
            events: surfaces.events?,
            slots: surfaces.slots?,
            exports: surfaces.exports,
            bindings: surfaces.bindings,
        });
    }
    let surfaces = inputs.surfaces(inputs.events.strict, &[])?;
    if inputs.runes_mode && !inputs.uses_slots && !inputs.events.has_events {
        // A `$bindable()` on a name the props type does not have is
        // reported where it is written. Named here it would fail
        // `Component`'s own constraint a second time, so the list is
        // fenced off, as svelte2tsx fences it.
        let bindings = if inputs.bindings.is_empty() {
            surfaces.bindings
        } else {
            format!(
                "/*svn:ignore_start*/{}/*svn:ignore_end*/",
                surfaces.bindings
            )
        };
        return Some(StaticAnnotation::Simple {
            annotation: format!(
                "import(\"svelte\").Component<{}, {}, {bindings}>",
                surfaces.props, surfaces.exports
            ),
            events: None,
        });
    }
    let (events, slots) = (surfaces.events?, surfaces.slots?);
    let props = if inputs.uses_slots {
        format!(
            "__sveltets_2_PropsWithChildren<{}, {slots}>",
            surfaces.props
        )
    } else {
        surfaces.props
    };
    Some(StaticAnnotation::Simple {
        annotation: format!(
            "__sveltets_2_IsomorphicComponent<{props}, {events}, {slots}, {}, {}>",
            surfaces.exports, surfaces.bindings
        ),
        events: Some(events),
    })
}

/// TS-overlay default-export shape. A non-generic component's const is
/// the result of the shim's `__svn_isomorphic_component(…)` (upstream's
/// `__sveltets_2_isomorphic_component`); a generic one gets an
/// `$$IsomorphicComponent` interface, the matching value/type alias,
/// and (optionally) a class wrapper for Props-typed components
/// (upstream `addComponentExport.ts:170-179`). Every
/// surface (Props, Events, Slots, Bindings, Exports) flows through
/// either the class wrapper (when `use_class_wrapper` is true) or
/// `Awaited<ReturnType<typeof $$render>>` projections so body-local
/// `typeof X` references resolve inside the render function's scope.
///
/// Class-wrapper: when Props + generics are both present, a
/// `declare class __svn_Render_<hash><T> { props(): Awaited<…>; }` is
/// emitted first. Body-scoped type refs in `$$Props` resolve through
/// the render function's scope without module-scope sanitisation.
#[allow(clippy::too_many_arguments)]
pub(crate) fn emit_default_export_declarations_ts(
    buf: &mut EmitBuffer,
    fragment: &Fragment,
    source: &str,
    render_name: &SmolStr,
    generics: Option<&str>,
    prop_type_source: Option<&str>,
    has_dispatcher_call: bool,
    has_events: bool,
    has_synth_events_alias: bool,
    has_strict_events_decl: bool,
    runes_mode: bool,
    has_no_props: bool,
    ambients: AmbientRefs,
    annotation: Option<&StaticAnnotation>,
) {
    // The annotation of a component without generics, when its type is
    // statically known.
    let simple_annotation = match annotation {
        Some(StaticAnnotation::Simple { annotation, .. }) => Some(annotation.as_str()),
        _ => None,
    };
    // The events an annotation was written with. An annotated export
    // must not read anything off the render function, whose return type
    // is inferred, so the events marker is written from these too.
    let static_events = match annotation {
        Some(StaticAnnotation::Simple { events, .. }) => events.as_deref(),
        Some(StaticAnnotation::Generic { events, .. }) => Some(events.as_str()),
        None => None,
    };
    // Upstream's `addComponentExport.ts:343` selects between three
    // default-export shapes. For the **non-generic, runes, no-slots,
    // no-events** profile, upstream emits `__sveltets_2_fn_component`
    // which returns `Component<P, X, B>` — Svelte's actual `Component`
    // interface, callable-only (no `new` ctor). User code that does
    // `Parameters<typeof Comp>` or `(typeof Comp)[]` works cleanly
    // against this shape but breaks against an iso interface (whose
    // `new(...)` ctor sig the inner arrow can't satisfy).
    //
    // Threlte's instancing pattern is the canonical example.
    if should_emit_fn_component_shape(fragment, generics, has_events, runes_mode) {
        // The fn-shape doesn't carry the typed-events marker (upstream's
        // `__sveltets_2_fn_component` is a plain `Component<P, X, B>` with
        // no events channel). For type-ref-only typed dispatchers — which
        // stay on fn-shape — this means consumer-side `<Comp on:foo>`
        // resolves through `__svn_ensure_component`'s lax untyped
        // overload, matching upstream.
        emit_fn_component_default_export(buf, render_name, simple_annotation);
        return;
    }
    // A generic component whose surfaces are statically known reads
    // none of them off the render function, so it needs no class to
    // read them through.
    let static_generic = match annotation {
        Some(StaticAnnotation::Generic {
            props,
            events,
            slots,
            exports,
            bindings,
        }) => Some((props, events, slots, exports, bindings)),
        _ => None,
    };
    let use_class_wrapper =
        generics.is_some() && prop_type_source.is_some() && static_generic.is_none();
    // Class-wrapper declaration at module scope. Its `props()` method's
    // return type is resolved THROUGH the render function, which is
    // where body-local `typeof X` refs are in scope. `Awaited<…>`
    // handles the `async` wrapper on $$render — the body is wrapped
    // in an async function so top-level `await` in user code compiles.
    if use_class_wrapper && let Some(g) = generics {
        let class_name = render_class_name(render_name);
        let g_args = generic_arg_names(g);
        let _ = writeln!(buf, "declare class {class_name}<{g}> {{");
        for field in ["props", "events", "slots", "bindings", "exports"] {
            let _ = writeln!(
                buf,
                "    {field}(): Awaited<ReturnType<typeof {render_name}<{g_args}>>>['{field}'];"
            );
        }
        let _ = writeln!(buf, "}}");
    }

    let prop_ty_root_name = prop_type_source.and_then(svn_analyze::root_type_name_of);
    // Carry the typed event surface as `& { readonly __svn_events:
    // <Events> }` on the default export so `__svn_ensure_component`'s
    // marker branch resolves and narrows `$on(K, cb)` per declared
    // event. It fires for an explicit `interface`/`type $$Events`, for
    // events synthesised from `createEventDispatcher` / `dispatch(…)`
    // calls, and for bubbled DOM events. Every one of those types lives
    // in the render function (a declared `$$Events` stays there, as
    // upstream leaves it), so the surface is projected back out of the
    // render function's return, like props and exports.
    let typed_events_intersection: String = if has_strict_events_decl
        || has_dispatcher_call
        || has_synth_events_alias
    {
        match static_events {
            Some(events) => format!(" & {{ readonly __svn_events: {events} }}"),
            None => format!(
                " & {{ readonly __svn_events: Awaited<ReturnType<typeof {render_name}>>['events'] }}"
            ),
        }
    } else {
        String::new()
    };
    // Conditional index-signature widen mirrors upstream's
    // `__sveltets_2_with_any(…)` factory: adds `SvelteAllProps =
    // {[index: string]: any}` ONLY when the child component refers to
    // `$$props` / `$$restProps` — an identifier reference in a script
    // or a template expression, as upstream's `uses$$props` /
    // `uses$$restProps`. Upstream gates this on
    // `!uses$$Props && (uses$$props || uses$$restProps)` (index.ts:253):
    // a declared `interface/type $$Props` is authoritative, so the
    // AllProps index-signature widen is suppressed. Dropping the
    // `!uses$$Props` term made us accept excess props upstream rejects.
    let uses_any_props =
        (ambients.props || ambients.rest_props) && prop_ty_root_name.as_deref() != Some("$$Props");
    let widen_for = |_base: &str| -> String {
        if uses_any_props {
            " & __SvnAllProps".to_string()
        } else {
            String::new()
        }
    };
    // SVELTE-4-COMPAT: default `<slot>` detection.
    // Upstream's `__sveltets_2_PropsWithChildren<Props, Slots>` adds
    // `children?: any` only when the slots type has a `default` key.
    let has_default_slot = fragment_contains_default_slot(fragment, source);
    // Every shape types both `new C({props})` (Svelte-4 class form) and
    // `C(anchor, props)` (Svelte-5 function form) through one isomorphic
    // interface, with `InstanceType<typeof VALUE>` as the type alias, so
    // target and value shapes are identical by construction.
    let class_name = render_class_name(render_name);
    let (props_src, events_src, slots_src, bindings_src, exports_src) =
        if use_class_wrapper && let Some(g) = generics {
            let g_args = generic_arg_names(g);
            (
                format!("ReturnType<{class_name}<{g_args}>['props']>"),
                format!("ReturnType<{class_name}<{g_args}>['events']>"),
                format!("ReturnType<{class_name}<{g_args}>['slots']>"),
                format!("ReturnType<{class_name}<{g_args}>['bindings']>"),
                format!("ReturnType<{class_name}<{g_args}>['exports']>"),
            )
        } else {
            let awaited = format!("Awaited<ReturnType<typeof {render_name}>>");
            (
                format!("{awaited}['props']"),
                format!("{awaited}['events']"),
                format!("{awaited}['slots']"),
                format!("{awaited}['bindings']"),
                format!("{awaited}['exports']"),
            )
        };

    let (props_src, events_src, slots_src, bindings_src, exports_src) = match static_generic {
        Some((props, events, slots, exports, bindings)) => (
            props.clone(),
            events.clone(),
            slots.clone(),
            bindings.clone(),
            exports.clone(),
        ),
        None => (props_src, events_src, slots_src, bindings_src, exports_src),
    };

    // Upstream widens the render projection itself
    // (`addComponentExport.ts`), never a user-named Props type. A
    // statically known props type has the widening in it already.
    let widen = if static_generic.is_some() {
        String::new()
    } else {
        widen_for(&props_src)
    };
    let props_typed = format!("{props_src}{widen}");

    // `z_$$bindings` can't reference the interface's own free `<G>`
    // binder — TS interface members aren't under a generic binder.
    // Fill the class/projection's type params with `any` (matches
    // upstream's `toReferencesAnyString()` in Generics.ts).
    let bindings_any_src = if let Some(g) = generics
        && use_class_wrapper
    {
        let g_args = generic_arg_names(g);
        let g_param_count = g_args
            .split(',')
            .filter(|p| !p.trim().is_empty())
            .count()
            .max(1);
        let g_args_any: String = std::iter::repeat_n("any", g_param_count)
            .collect::<Vec<_>>()
            .join(", ");
        format!("ReturnType<{class_name}<{g_args_any}>['bindings']>")
    } else {
        bindings_src.clone()
    };

    // `props_arg` is the Props type seen by consumer-side
    // construction: upstream's `__sveltets_2_PropsWithChildren`
    // shape, mirrored by `__SvnSvelte4SlotedProps<P, Widened>`, when
    // the component has a default slot. It widens to `any` when P is
    // `Record<string, never>` (upstream's own index-signature
    // workaround) and otherwise adds `children?: any`.
    let props_arg: String = if has_default_slot {
        format!("__SvnSvelte4SlotedProps<{props_src}, {props_typed}>")
    } else {
        props_typed.clone()
    };
    // A non-generic component is typed by calling a global helper on the
    // render result, as upstream's `__sveltets_2_isomorphic_component(…)`
    // is: the const's type is then built from the shim's global
    // interface, so a `declaration` project can name it from any module
    // that re-exports the component. The surfaces sit in an assertion
    // inside the call's argument, where the declaration writer never
    // reads them; written as an annotation or a type argument they would
    // make it serialise `typeof $$render` and report the render
    // function. A prop typed by a component-local interface then fails
    // on this const, a position that maps to no source, as upstream's
    // does.
    let Some(g) = generics else {
        let typed_events_member = if typed_events_intersection.is_empty() {
            String::new()
        } else {
            format!("; typedEvents: {events_src}")
        };
        // Annotated, the const no longer takes the events marker from
        // the call's result, so the annotation carries it.
        let annotation = match simple_annotation {
            Some(annotation) if typed_events_intersection.is_empty() => {
                format!(": {annotation}")
            }
            Some(annotation) => format!(": {annotation}{typed_events_intersection}"),
            None => String::new(),
        };
        if simple_annotation.is_none() && crate::util::isolated_declarations() {
            // Unannotated under `isolatedDeclarations`, the surfaces
            // come from the render function's result itself, as in
            // svelte2tsx's `…component(…($$render()))`: TypeScript then
            // reports the missing annotation on this const. Read off
            // `typeof $$render`, it would have to write the render
            // function into the declarations and report that instead.
            let mut rendered = format!("__svn_rendered({render_name}())");
            if has_default_slot {
                rendered = if uses_any_props {
                    format!("__svn_with_slot_children_any({rendered})")
                } else {
                    format!("__svn_with_slot_children({rendered})")
                };
            } else if uses_any_props {
                rendered = format!("__svn_with_any_props({rendered})");
            }
            if !typed_events_intersection.is_empty() {
                rendered = format!("__svn_with_typed_events({rendered})");
            }
            let _ = writeln!(
                buf,
                "const __svn_component_default = __svn_isomorphic_component({rendered});"
            );
        } else {
            let _ = writeln!(
                buf,
                "const __svn_component_default{annotation} = __svn_isomorphic_component(null as any as {{ props: {props_arg}; events: {events_src}; slots: {slots_src}; exports: {exports_src}; bindings: {bindings_src}{typed_events_member} }});"
            );
        }
        let _ = writeln!(
            buf,
            "type __svn_component_default = InstanceType<typeof __svn_component_default>;"
        );
        buf.push_str("export default __svn_component_default;\n");
        return;
    };
    let g_prefix = format!("<{g}>");
    let _ = writeln!(buf, "interface $$IsomorphicComponent {{");
    emit_generic_signatures(
        buf,
        &g_prefix,
        &props_typed,
        &events_src,
        &slots_src,
        &bindings_src,
        &exports_src,
        GenericSurface {
            // SVELTE-4-COMPAT: `<slot>` detection.
            uses_slots: fragment_contains_slot(fragment),
            has_events,
            runes_mode,
            no_props: !uses_any_props && has_no_props,
        },
    );
    let _ = writeln!(buf, "    z_$$bindings?: {bindings_any_src};");
    let _ = writeln!(buf, "}}");
    // `__svn_events` marker keeps the typed-events overload in
    // `__svn_ensure_component` dispatching correctly for children
    // declaring `interface $$Events`.
    if static_generic.is_some() {
        // svelte2tsx's `const Name: $$IsomorphicComponent =
        // __sveltets_2_any($$render);` for an interface that is written
        // out in full.
        let _ = writeln!(
            buf,
            "const __svn_component_default: $$IsomorphicComponent{typed_events_intersection} = __sveltets_2_any({render_name});"
        );
    } else if crate::util::content_mapper_mode() {
        // svelte2tsx's `const Name = …;`: no annotation between the
        // name and the `=` (see `svelte2tsx_layout`).
        let _ = writeln!(
            buf,
            "const __svn_component_default = null as any as $$IsomorphicComponent{typed_events_intersection};"
        );
    } else {
        let _ = writeln!(
            buf,
            "const __svn_component_default: $$IsomorphicComponent{typed_events_intersection} = null as any;"
        );
    }
    let g_args = generic_arg_names(g);
    let g_alias = crate::util::generic_alias_params(g);
    let _ = writeln!(
        buf,
        "type __svn_component_default<{g_alias}> = InstanceType<typeof __svn_component_default<{g_args}>>;"
    );

    buf.push_str("export default __svn_component_default;\n");
}

/// Should the TS-overlay default export use upstream's
/// `__sveltets_2_fn_component` shape (returns Svelte's `Component<P,
/// X, B>` interface, callable-only) instead of the per-component
/// `$$IsomorphicComponent` interface?
///
/// Mirrors upstream `addComponentExport.ts:343`:
///
/// ```text
/// exportedNames.isRunesMode() && !usesSlots && !events.hasEvents()
/// ```
///
/// `has_events` is upstream's `events.hasEvents()` — whether the
/// component's event map has any entry. A declared `$$Events` is the
/// only source when present and contributes the events it names (an
/// empty interface or a `type $$Events = Base` alias names none);
/// otherwise the entries come from typed dispatchers with inline
/// members, untyped dispatchers called with a literal name, and
/// bubbled events. A dispatcher that is created but never produces a
/// name contributes nothing.
///
/// Runes mode alone decides the rest: `<svelte:options strictEvents>`,
/// `$$props`, `export let` and exported locals do not affect the gate.
///
/// The Component<> shape's lack of a `new(...)` ctor is what makes
/// `Parameters<typeof Comp>` and `(typeof Comp)[]` user patterns work
/// — the inner arrow type satisfies the call signature but cannot
/// satisfy a `new` ctor, so the iso interface fires false-positive
/// TS2322s on those patterns.
fn should_emit_fn_component_shape(
    fragment: &Fragment,
    generics: Option<&str>,
    has_events: bool,
    runes_mode: bool,
) -> bool {
    if generics.is_some() {
        return false;
    }
    if !runes_mode {
        return false;
    }
    // SVELTE-4-COMPAT: a template with a `<slot>` keeps the class component shape.
    if fragment_contains_slot(fragment) {
        return false;
    }
    !has_events
}

/// Emit `Component<P, X, B>` default export — the
/// `__sveltets_2_fn_component`-equivalent shape.
///
/// `Bindings` is the render function's `bindings` field, projected the
/// same way as props and exports. In runes mode that field is the
/// literal union of the `$bindable()` prop names, so a consumer's
/// `bind:` on a prop that is not bindable is rejected.
///
/// The fn-shape NEVER carries an `__svn_events` marker. Upstream's
/// `__sveltets_2_fn_component` returns a plain `Component<P, X, B>` with
/// no events channel — consumer-side `$on` resolves through the lax
/// `(event: string, handler) => any` overload. A marker here would narrow
/// `$on` more strictly than upstream for a component whose only typed
/// dispatcher takes a type reference, which stays on fn-shape. Bubbled-DOM
/// events disqualify fn-shape entirely and go to the iso shape, which
/// emits its own marker.
fn emit_fn_component_default_export(
    buf: &mut EmitBuffer,
    render_name: &SmolStr,
    annotation: Option<&str>,
) {
    // Upstream's `__sveltets_2_fn_component($$render())`. The call builds
    // the const's type, so a `declaration` project can name it from any
    // module, and a prop typed by a component-local interface fails on
    // this unmapped const as upstream's does; an annotation reading
    // `typeof $$render` would report the render function instead
    // (TS4060 at the `<script>` tag). `bindings` is the render function's
    // `__svn_$$bindings('a', 'b')` union of `$bindable()` prop names,
    // which consumers' `inst.$$bindings = 'NAME'` checks read.
    let render = format!("Awaited<ReturnType<typeof {render_name}>>");
    if annotation.is_none() && crate::util::isolated_declarations() {
        // See the isomorphic shape: the render function's result, not
        // its type.
        let _ = writeln!(
            buf,
            "const __svn_component_default = __svn_fn_component(__svn_rendered({render_name}()));"
        );
    } else {
        let annotation = annotation.map_or(String::new(), |annotation| format!(": {annotation}"));
        let _ = writeln!(
            buf,
            "const __svn_component_default{annotation} = __svn_fn_component(null as any as {{ props: {render}['props']; exports: {render}['exports']; bindings: {render}['bindings'] }});"
        );
    }
    let _ = writeln!(
        buf,
        "type __svn_component_default = ReturnType<typeof __svn_component_default>;"
    );
    buf.push_str("export default __svn_component_default;\n");
}

/// What upstream's generic default export reads off the component when
/// it writes the call signature.
struct GenericSurface {
    /// The template has a `<slot>` (svelte2tsx `usesSlots`).
    uses_slots: bool,
    /// svelte2tsx `events.hasEvents()`.
    has_events: bool,
    runes_mode: bool,
    /// svelte2tsx `!canHaveAnyProp && exportedNames.hasNoProps()`.
    no_props: bool,
}

/// Constructor and call signatures of a generic component, as
/// svelte2tsx's `addGenericsComponentExport` writes them. Unlike the
/// non-generic shape (the shim's `__sveltets_2_IsomorphicComponent`),
/// every choice here is made while emitting, not with a conditional
/// type: `P extends Record<string, never> ? …` on a concrete props
/// type sends props that resolve to `never` to the no-props branch.
#[allow(clippy::too_many_arguments)]
fn emit_generic_signatures(
    buf: &mut EmitBuffer,
    g_prefix: &str,
    props: &str,
    events: &str,
    slots: &str,
    bindings: &str,
    exports: &str,
    surface: GenericSurface,
) {
    let children = if surface.uses_slots {
        " & { children?: any }"
    } else {
        ""
    };
    let _ = writeln!(
        buf,
        "    new {g_prefix}(options: import('svelte').ComponentConstructorOptions<{props}{children}>): import('svelte').SvelteComponent<{props}, {events}, {slots}> & {{ $$bindings?: {bindings} }} & {exports};"
    );
    let mut carriers: Vec<String> = Vec::new();
    if surface.has_events || !surface.runes_mode {
        carriers.push(format!("$$events?: {events}"));
    }
    if surface.uses_slots {
        carriers.push(format!("$$slots?: {slots}"));
        carriers.push("children?: any".to_string());
    }
    let carriers = format!("{{{}}}", carriers.join(", "));
    let props_param = if surface.no_props {
        carriers
    } else {
        format!("{props} & {carriers}")
    };
    let _ = writeln!(
        buf,
        "    {g_prefix}(internal: unknown, props: {props_param}): {exports};"
    );
}
