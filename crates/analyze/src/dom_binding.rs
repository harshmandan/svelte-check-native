//! Per-DOM-binding type table for one-way `bind:` directives.
//!
//! Two families of one-way binding are modeled here:
//!
//! 1. **Not-on-element**: ResizeObserver / HTMLMediaElement lists
//!    whose type lives on a SEPARATE browser API rather than on the
//!    bound element. `<div bind:contentRect={rect}>` doesn't assign
//!    `div.contentRect` — Svelte wires up a ResizeObserver behind
//!    the scenes and delivers `DOMRectReadOnly` into `rect`.
//!
//! 2. **Element-native** (v0.3 Item 4 — partial port of upstream's
//!    `oneWayBindingAttributes` table): properties that live
//!    directly on a DOM element type. Upstream emits `var =
//!    element.NAME` to run the assignment through tag-specific
//!    ambient types. We use tag-specific indexed access
//!    (`HTMLMediaElement['duration']`, `HTMLImageElement[
//!    'naturalWidth']`) so tsgo resolves the indexed access to
//!    the right primitive type without needing a per-tag dispatch
//!    table. The HTMLElement-layout subset (clientWidth etc.) is
//!    deferred — see the `type_for` body for the reason.
//!
//! For BOTH families, emit writes an assignment of a `TYPE`-typed
//! value to the bound expression (`EXPR = null as any as TYPE`, or
//! `EXPR = /** @type {TYPE} */ (null)` in a JavaScript overlay), which
//! checks the target's declared type against what the binding writes.
//!
//! Bidirectional bindings (`bind:value`, `bind:checked`, etc.) are
//! NOT here — those need read-AND-write flow and are emitted with the
//! element's attributes.

/// Upstream's `oneWayBindingAttributes` set (Binding.ts:18-29) — the
/// element-native one-way bindings whose property lives directly on the
/// DOM element. Upstream emits `EXPR = element.NAME`, resolving against
/// the element's tag-specific type, so a binding on the WRONG element
/// (`bind:naturalWidth` on `<div>`) fires TS2339. Emit routes these
/// through the tag-resolved createElement return rather than a hardcoded
/// indexed-access type — see `crates/emit/src/nodes/binding.rs`.
pub fn is_element_native_oneway(binding_name: &str) -> bool {
    matches!(
        binding_name,
        "clientWidth"
            | "clientHeight"
            | "offsetWidth"
            | "offsetHeight"
            | "duration"
            | "seeking"
            | "ended"
            | "readyState"
            | "naturalWidth"
            | "naturalHeight"
    )
}

/// Return the TS type to assert for `bind:NAME`. `None` means the
/// binding isn't one we model (a typo like `bind:foo`, or the
/// bidirectional family we don't yet type-check).
///
/// Names taken verbatim from upstream svelte2tsx's
/// `oneWayBindingAttributesNotOnElement` map (not-on-element family)
/// and `oneWayBindingAttributes` set (element-native family) so
/// parity with upstream's type-check behavior is preserved.
pub fn type_for(binding_name: &str) -> Option<&'static str> {
    match binding_name {
        // --- Not-on-element family (shipped in v0.2) ----------------
        "contentRect" => Some("DOMRectReadOnly"),
        "contentBoxSize" => Some("ResizeObserverSize[]"),
        "borderBoxSize" => Some("ResizeObserverSize[]"),
        "devicePixelContentBoxSize" => Some("ResizeObserverSize[]"),
        // Media element lists — available on the element at runtime
        // but with a different type than what Svelte surfaces via
        // bind:. The Svelte-package-provided type is authoritative.
        "buffered" => Some("import('svelte/elements').SvelteMediaTimeRange[]"),
        "played" => Some("import('svelte/elements').SvelteMediaTimeRange[]"),
        "seekable" => Some("import('svelte/elements').SvelteMediaTimeRange[]"),

        // --- Element-native one-way family (v0.3 Item 4 + 6) --------
        //
        // Image dimensions — HTMLImageElement-specific.
        "naturalWidth" => Some("HTMLImageElement['naturalWidth']"),
        "naturalHeight" => Some("HTMLImageElement['naturalHeight']"),
        // Media playback — HTMLMediaElement (<audio>, <video>).
        "duration" => Some("HTMLMediaElement['duration']"),
        "seeking" => Some("HTMLMediaElement['seeking']"),
        "ended" => Some("HTMLMediaElement['ended']"),
        "readyState" => Some("HTMLMediaElement['readyState']"),
        // Layout measurements — on every HTMLElement. v0.3 Item 6
        // re-added these after moving the type-check assignment
        // INLINE at the bind-site inside the template walker
        // (see `emit_dom_binding_checks_inline` in
        // `emit_template_node`'s Node::Element arm). The top-of-
        // tpl_check batch placement surfaced `Cannot find name 'i'`
        // TS2304 noise whenever the expression referenced a
        // block-scoped iterator (`bind:clientWidth={items[i].width}`
        // inside `{#each as item, i}`); inline emit resolves those
        // bindings against the enclosing block's scope.
        "clientWidth" => Some("HTMLElement['clientWidth']"),
        "clientHeight" => Some("HTMLElement['clientHeight']"),
        "offsetWidth" => Some("HTMLElement['offsetWidth']"),
        "offsetHeight" => Some("HTMLElement['offsetHeight']"),

        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_observer_family() {
        assert_eq!(type_for("contentRect"), Some("DOMRectReadOnly"));
        assert_eq!(type_for("contentBoxSize"), Some("ResizeObserverSize[]"));
        assert_eq!(type_for("borderBoxSize"), Some("ResizeObserverSize[]"));
        assert_eq!(
            type_for("devicePixelContentBoxSize"),
            Some("ResizeObserverSize[]"),
        );
    }

    #[test]
    fn media_time_range_family() {
        assert!(
            type_for("buffered")
                .unwrap()
                .contains("SvelteMediaTimeRange")
        );
        assert!(type_for("played").unwrap().contains("SvelteMediaTimeRange"));
        assert!(
            type_for("seekable")
                .unwrap()
                .contains("SvelteMediaTimeRange")
        );
    }

    #[test]
    fn layout_measurements_use_html_element() {
        // v0.3 Item 6: re-added after moving the emit of the
        // type-check assignment inline at the
        // bind-site, so block-scoped iterator names resolve.
        assert_eq!(type_for("clientWidth"), Some("HTMLElement['clientWidth']"));
        assert_eq!(
            type_for("clientHeight"),
            Some("HTMLElement['clientHeight']")
        );
        assert_eq!(type_for("offsetWidth"), Some("HTMLElement['offsetWidth']"));
        assert_eq!(
            type_for("offsetHeight"),
            Some("HTMLElement['offsetHeight']")
        );
    }

    #[test]
    fn image_dimensions_use_html_image_element() {
        // naturalWidth/Height are HTMLImageElement-specific.
        assert_eq!(
            type_for("naturalWidth"),
            Some("HTMLImageElement['naturalWidth']")
        );
        assert_eq!(
            type_for("naturalHeight"),
            Some("HTMLImageElement['naturalHeight']")
        );
    }

    #[test]
    fn media_props_use_html_media_element() {
        // duration/seeking/ended/readyState live on HTMLMediaElement.
        assert_eq!(type_for("duration"), Some("HTMLMediaElement['duration']"));
        assert_eq!(type_for("seeking"), Some("HTMLMediaElement['seeking']"));
        assert_eq!(type_for("ended"), Some("HTMLMediaElement['ended']"));
        assert_eq!(
            type_for("readyState"),
            Some("HTMLMediaElement['readyState']")
        );
    }

    #[test]
    fn bidirectional_bindings_partial_coverage() {
        // v0.3 Item 8 (narrow): bind:checked and bind:files have
        // fixed HTMLInputElement types, so they ARE in the table now.
        // `checked` / `files` are attributes of the element upstream, not
        // one-way bindings.
        assert_eq!(type_for("checked"), None);
        assert_eq!(type_for("files"), None);
        // bind:value is an attribute of the element upstream, typed by
        // `svelte/elements`; the one-way table has no entry for it.
        assert_eq!(type_for("value"), None);
        // bind:group is intentionally skipped — upstream widens to any
        // (`__sveltets_2_any(null)`); we mirror by staying silent.
        assert_eq!(type_for("group"), None);
        // `bind:this` is handled via a different path entirely
        // (`collect_bind_this_checks` + inline emit at Item 7).
        assert_eq!(type_for("this"), None);
    }

    #[test]
    fn unknown_names_return_none() {
        assert_eq!(type_for("foo"), None);
        assert_eq!(type_for(""), None);
    }
}
