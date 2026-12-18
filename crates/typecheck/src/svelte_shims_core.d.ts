/// <reference lib="dom" />
/// <reference lib="dom.iterable" />

// Core Svelte type shims — always shipped into the project cache.
//
// The two reference directives above forcibly include the DOM lib
// regardless of the user's `compilerOptions.lib` setting. Rationale:
// Svelte components always run in a browser-like context (real DOM
// or a minimal polyfill), and the emit references DOM types via
// bind:this handlers, event handlers, `svelteHTML.createElement`
// paths, etc. Projects that narrow `lib` to exotic values like
// `["WebWorker"]` (seen in service-worker-only apps) would otherwise
// lose access to HTMLElement/document/alert/etc. at type-check time,
// firing TS2304 "Cannot find name" on every element binding. Upstream
// svelte-check takes the same approach in svelte-jsx-v4.d.ts; mirror it.
//
//
// Holds the Svelte 5 rune ambients ($state, $derived, $effect, $props,
// $bindable, $inspect, $host) plus the helper types emit references
// (__svn_store_get, __svn_type_ref). These have no equivalent in the
// real `svelte` npm package — runes are compiler macros, and the
// helpers are our private contract with the emit crate — so this file
// is written to the cache on every check, regardless of whether the
// user has `svelte` installed in node_modules.
//
// The `@@FALLBACK_BEGIN@@` … `@@FALLBACK_END@@` block below holds
// the `declare module 'svelte/*'` stand-ins for the real package.
// The runtime (typecheck/src/lib.rs) strips the whole block before
// writing the shim into the cache WHEN a real svelte install is
// reachable from the workspace. Without that strip, the fallback
// declarations would shadow the richer real types (e.g.
// `HTMLAnchorAttributes` from svelte/elements) and produce
// false-positive TS2305 errors on user code that uses names the
// fallback doesn't enumerate.

// Runes are declared at top level (script mode) rather than inside
// `declare global` because this file is a `.d.ts` script (no top-level
// imports/exports), so its declarations are already global.

// ---------- helpers used by emit ----------

/**
 * Value of a store, for the `$store` auto-subscription declaration
 * emit appends after the store's own declaration:
 *   `;let $foo = __svn_store_get(foo);`
 *
 * Same overloads as upstream's `__sveltets_2_store_get`: a store yields
 * its value type; `undefined` / `null` pass through; anything else
 * fails the call — inside the ignore region emit wraps it in, which
 * leaves `$foo` as `any`.
 */
declare function __svn_store_get<T = any>(store: SvelteStore<T>): T;
declare function __svn_store_get<Store extends SvelteStore<any> | undefined | null>(
    store: Store
): Store extends SvelteStore<infer T> ? T : Store;
declare function __sveltets_2_store_get<T = any>(store: SvelteStore<T>): T;
declare function __sveltets_2_store_get<Store extends SvelteStore<any> | undefined | null>(
    store: Store
): Store extends SvelteStore<infer T> ? T : Store;

/**
 * `$$slots`: one `boolean` per slot the template declares, keyed by the
 * slot names passed in (`{ name: '' }`), as upstream's
 * `__sveltets_2_slotsType`.
 */
declare function __svn_slots_type<Slots, Key extends keyof Slots>(slots: Slots): Record<Key, boolean>;
declare function __sveltets_2_slotsType<Slots, Key extends keyof Slots>(slots: Slots): Record<Key, boolean>;

/**
 * Surface a type-only template reference inside the type-check function
 * so TS6196 doesn't fire on `import type { Foo }` that's only used in a
 * `<Component prop={value as Foo} />`-style assertion. The body is a
 * pure type expression — no runtime cost.
 */
declare function __svn_type_ref<T>(): T;

// SVELTE-4-COMPAT: `ConstructorOfATypedSvelteComponent` is the ambient
// name upstream's shims give "any class-form Svelte component". User
// code in mid-migration codebases types props with it
// (`export let icon: ConstructorOfATypedSvelteComponent;`), and it is
// the class-form half of `__svn_ensure_component`'s constraint. Both
// declarations are upstream's, verbatim: the `$$prop_def` /
// `$$events_def` / `$$slot_def` fields are compile-time-only carriers
// of a class component's Props / Events / Slots.
/**
 * Ambient type only used for intellisense, DO NOT USE IN YOUR PROJECT
 */
declare type ATypedSvelteComponent = {
    /**
     * @internal This is for type checking capabilities only
     * and does not exist at runtime. Don't use this property.
     */
    $$prop_def: any;
    /**
     * @internal This is for type checking capabilities only
     * and does not exist at runtime. Don't use this property.
     */
    $$events_def: any;
    /**
     * @internal This is for type checking capabilities only
     * and does not exist at runtime. Don't use this property.
     */
    $$slot_def: any;

    $on(event: string, handler: any): () => void;
};

/**
 * Ambient type only used for intellisense, DO NOT USE IN YOUR PROJECT.
 *
 * If you're looking for the type of a Svelte Component, use `SvelteComponent` and `ComponentType` instead.
 */
declare type ConstructorOfATypedSvelteComponent = new (args: {
    target: any;
    props?: any;
}) => ATypedSvelteComponent;

// The other global types svelte-check's shim file declares without a
// prefix. A project's code can name them without an import (a helper
// type called `Expand` is common), and a second global declaration of
// one of them is a duplicate there; both hold here only if the names
// exist with the same definitions.
type AConstructorTypeOf<T, U extends any[] = any[]> = new (...args: U) => T;
type SvelteActionReturnType = {
    update?: (args: any) => void;
    destroy?: () => void;
} | void;
type SvelteTransitionConfig = {
    delay?: number;
    duration?: number;
    easing?: (t: number) => number;
    css?: (t: number, u: number) => string;
    tick?: (t: number, u: number) => void;
};
type SvelteTransitionReturnType = SvelteTransitionConfig | (() => SvelteTransitionConfig);
type SvelteAnimationReturnType = {
    delay?: number;
    duration?: number;
    easing?: (t: number) => number;
    css?: (t: number, u: number) => string;
    tick?: (t: number, u: number) => void;
};
type SvelteWithOptionalProps<Props, Keys extends keyof Props> = Omit<Props, Keys> & Partial<Pick<Props, Keys>>;
type SvelteAllProps = { [index: string]: any };
type SveltePropsAnyFallback<Props> = {
    [K in keyof Props]: Props[K] extends never ? never : Props[K] extends undefined ? any : Props[K];
};
type SvelteSlotsAnyFallback<Slots> = {
    [K in keyof Slots]: { [S in keyof Slots[K]]: Slots[K][S] extends undefined ? any : Slots[K][S] };
};
type SvelteRestProps = { [index: string]: any };
type SvelteSlots = { [index: string]: any };
type SvelteStore<T> = { subscribe: (run: (value: T) => any, invalidate?: any) => any };
type Expand<T> = T extends infer O ? { [K in keyof O]: O[K] } : never;
type KeysMatching<Obj, V> = { [K in keyof Obj]-?: Obj[K] extends V ? K : never }[keyof Obj];

// SVELTE-4-COMPAT: additive props-type widening for Svelte-4 components.
// A parent's `<Foo on:close={fn}>` is rewritten by our analyze pass to
// `{onclose: fn}` on the child's props object; a parent's
// `<Foo slot="x">` lands as `{slot: "x"}`. Neither key exists on Foo's
// declared Props when Foo uses Svelte-4 `createEventDispatcher` or
// upstream slot syntax. Intersecting `__SvnSvelte4PropsWiden<Props>`
// into the Props type argument of a Svelte-4 component's default
// export silences TS2353 on those keys without opening every
// component to any-prop abuse (only files that trip
// `is_svelte4_component` get the widen).
//
// `Omit<…, keyof P>` is load-bearing: WITHOUT it, a declared prop
// `onChange: (v: string) => void` intersects with the widen's
// `on${string}` signature `(e: CustomEvent<any>) => any`, collapsing
// the union to `never` and rejecting every caller's handler. With
// the Omit, already-declared on* keys pass through unchanged; the
// widen only introduces BRAND-NEW keys (handlers for events the
// component dispatches but doesn't declare as props, like Svelte-4
// `createEventDispatcher` usage).
//
// Handler type is deliberately lax: `CustomEvent<any>` rather than
// `CustomEvent<Detail>` for each specific event name — synthesising
// the exact detail shape from `createEventDispatcher<…>()`
// introspection is a later refinement.
// The handler signature `(e: any) => any` is load-bearing. Narrower
// signatures like `(e: CustomEvent<any>) => any` create an
// index-signature conflict with declared props like
// `onChange: (v: string) => void` — TS reports "Property onChange
// is incompatible with index signature" even when combined via
// `Omit`. Wider values (`any`) avoid the conflict but cause TS7031
// "binding element implicitly has an 'any' type" on destructures
// like `({detail}) => …` because destructuring a raw `any`
// parameter fires implicit-any in strict mode.
//
// `(e: any) => any` threads the needle: the parameter is
// explicitly-`any`-typed, so `({detail})` destructuring
// contextually types `detail: any` (not implicit). And the
// function-to-function assignability check treats `(v: string) =>
// void` as compatible with `(e: any) => any` via bivariance, so the
// index-signature conflict doesn't fire.
// Matches upstream's `__sveltets_2_PropsWithChildren<Props, Slots>`
// shape (svelte-shims-v4.d.ts:258-266) — only adds `children?: any`
// when the component has a default slot. Everything else (class, style,
// slot, on*) must be declared in user Props or users hit TS2353 —
// same strictness as upstream.
//
// Prior version intersected {slot?, class?, style?, children?} +
// {[index: string]: any} unconditionally; ANY non-empty intersection
// contaminated tsgo's assignability check for missing-required-prop
// cases — tsgo reported TS2322 "Type '{}' is not assignable" at the
// top level with the precise TS2741 as a sub-message (observed on
// language-tools/.../test-error/Index.svelte's `<Jsdoc />`). Matching
// upstream's minimal widen lets TS2741 surface directly.
declare type __SvnSvelte4PropsWiden<P> = 'children' extends keyof P
    ? {}
    : { children?: any };

// SVELTE-4-COMPAT: mirrors upstream's `__sveltets_2_PropsWithChildren`
// (svelte-shims-v4.d.ts:258-266) for the consumer-facing constructor /
// callable Props type when a Svelte-4 component has a default slot.
//
// The non-trivial branch: `P extends Record<string, never>` widens to
// `any`. Without that short-circuit, the natural shape
// `Partial<Record<string, never> & { children?: any }> & { children?:
// any }` collapses under TS's intersection rules to a type with a
// `[k: string]?: never` index signature plus an explicit `children?:
// any`. The index signature demands `never` for every string key —
// including `children` after Partial flattens — so a consumer's
// `props: { children: () => …}` fails TS2322 ("not assignable to
// 'Partial<Record<string, never>> & { children?: any }'"). Upstream's
// own comment names this exact trap: "the alternative is non-fixable
// type errors because of the way TypeScript index signatures work
// (they will always take precedence and make an impossible-to-satisfy
// children type)." Hence both upstream and our copy widen to `any`.
//
// `Widened` is the second parameter so emit can pass the
// already-computed `P & __SvnSvelte4PropsWiden<P>` (or, when the child
// uses `$$props`, `P & __SvnSvelte4PropsWiden<P> & __SvnAllProps`)
// directly. Centralising the conditional here keeps emit simple — it
// just emits `__SvnSvelte4SlotedProps<P, P & widen<P>>` for the
// has-default-slot branch.
declare type __SvnSvelte4SlotedProps<P, Widened> = P extends Record<
    string,
    never
>
    ? any
    : Widened & { children?: any };

// Applied CONDITIONALLY at the emit site (intersected into the widen
// only when the child component uses `$$props` / `$$restProps`). Mirror
// of upstream's `SvelteAllProps` (svelte-shims-v4.d.ts:39), which
// upstream applies via `__sveltets_2_with_any(…)` or
// `__sveltets_2_partial_with_any(…)` factory functions when the child's
// `uses$$props` flag is set. Components that DON'T reference those
// identifiers keep strict Props — matching upstream's TS2353 on
// undeclared attrs.
declare type __SvnAllProps = { [index: string]: any };
// `children?: any` mirrors upstream's `__sveltets_2_PropsWithChildren`
// widen (svelte-shims-v4.d.ts:258-266) — lets the consumer-side
// implicit-children emission (`children: () => __svn_snippet_return()`
// on `<Foo>body</Foo>` patterns) type-check against Svelte 4
// components that have `<slot>` usage. Previously we included a
// catch-all `{ [index: string]: any }` which accepted `children` but
// also contaminated tsgo's assignability check — TS2322 top-level
// error fired instead of the precise TS2741 on missing required props
// (observed on language-tools/.../test-error/Index.svelte's
// `<Jsdoc />` vs expected TS2741). Dropping the index sig requires
// users of Svelte 4 components to not pass undeclared attrs — same
// strictness as upstream.

/**
 * Default export of a component that is not a plain Svelte 5
 * `Component`: constructible like a Svelte 4 class and callable like a
 * Svelte 5 function component. Upstream's
 * `__sveltets_2_IsomorphicComponent`, verbatim. The call signature
 * takes the props plus the `$$events` / `$$slots` carriers — only
 * those two when the component declares no props at all.
 */
interface __SvnIsomorphicComponent<
    Props extends Record<string, any> = any,
    Events extends Record<string, any> = any,
    Slots extends Record<string, any> = any,
    Exports = {},
    Bindings = string,
> {
    new (
        options: import('svelte').ComponentConstructorOptions<Props>,
    ): import('svelte').SvelteComponent<Props, Events, Slots> & { $$bindings?: Bindings } & Exports;
    (
        internal: unknown,
        props: Props extends Record<string, never>
            ? { $$events?: Events; $$slots?: Slots }
            : Props & { $$events?: Events; $$slots?: Slots },
    ): Exports & { $set?: any; $on?: any };
    z_$$bindings?: Bindings;
}
/**
 * A runes component's default export when it has no generics, slots or
 * events: upstream's `__sveltets_2_fn_component(render)`. Like
 * `__svn_isomorphic_component`, the call builds the result type, so a
 * `declaration` project can name it outside the component.
 */
declare function __svn_fn_component<
    Props extends Record<string, any>,
    Exports extends Record<string, any>,
    Bindings extends string,
>(klass: {
    props: Props;
    exports?: Exports;
    bindings?: Bindings;
}): import('svelte').Component<Props, Exports, Bindings>;
declare const __sveltets_2_fn_component: typeof __svn_fn_component;
/**
 * A TypeScript component's default export (non-generic): upstream's
 * `__sveltets_2_isomorphic_component(render)`. The result type is built
 * here, from the global interface, so a `declaration` project can name
 * it outside the component. `typedEvents` carries the component's
 * declared or dispatched events for `__svn_ensure_component`'s
 * `$on` narrowing.
 */
declare function __svn_isomorphic_component<
    Props extends Record<string, any>,
    Events extends Record<string, any>,
    Slots extends Record<string, any>,
    Exports,
    Bindings,
    TypedEvents = never,
>(klass: {
    props: Props;
    events: Events;
    slots: Slots;
    exports?: Exports;
    bindings?: Bindings;
    typedEvents?: TypedEvents;
}): __SvnIsomorphicComponent<Props, Events, Slots, Exports, Bindings> &
    ([TypedEvents] extends [never] ? {} : { readonly __svn_events: TypedEvents });
/**
 * The render function's result as a value, for a default export that
 * cannot be annotated in a project with `isolatedDeclarations`: the
 * export is then typed from this value, as upstream types its own from
 * `$$render()`, and never from `typeof` the render function. Awaited,
 * because a script that awaits at its top makes the function async.
 * The wrappers apply what the other export shapes write as types.
 */
declare function __svn_rendered<R>(rendered: R): Awaited<R>;

declare function __svn_with_any_props<R extends { props: any }>(
    rendered: R,
): Omit<R, 'props'> & { props: R['props'] & __SvnAllProps };
declare function __svn_with_slot_children<R extends { props: any }>(
    rendered: R,
): Omit<R, 'props'> & { props: __SvnSvelte4SlotedProps<R['props'], R['props']> };
declare function __svn_with_slot_children_any<R extends { props: any }>(
    rendered: R,
): Omit<R, 'props'> & {
    props: __SvnSvelte4SlotedProps<R['props'], R['props'] & __SvnAllProps>;
};
/**
 * A legacy JavaScript component's props and slots as consumers see
 * them, for the same unannotated export: upstream's
 * `__sveltets_2_partial` and `__sveltets_2_partial_with_any`, verbatim.
 * The props named in `optionalProps` have a default.
 */
type __SvnWithOptionalProps<Props, Keys extends keyof Props> = Omit<Props, Keys> &
    Partial<Pick<Props, Keys>>;
declare function __svn_partial<Props = {}, Events = {}, Slots = {}, Exports = {}, Bindings = string>(
    render: { props: Props; events: Events; slots: Slots; exports?: Exports; bindings?: Bindings },
): {
    props: __SvnExpand<__SvnPropsAnyFallback<Props>>;
    events: Events;
    slots: __SvnExpand<__SvnSlotsAnyFallback<Slots>>;
    exports?: Exports;
    bindings?: Bindings;
};
declare function __svn_partial<
    Props = {},
    Events = {},
    Slots = {},
    Exports = {},
    Bindings = string,
    OptionalProps extends keyof Props = any,
>(
    optionalProps: OptionalProps[],
    render: { props: Props; events: Events; slots: Slots; exports?: Exports; bindings?: Bindings },
): {
    props: __SvnExpand<__SvnWithOptionalProps<__SvnPropsAnyFallback<Props>, OptionalProps>>;
    events: Events;
    slots: __SvnExpand<__SvnSlotsAnyFallback<Slots>>;
    exports?: Exports;
    bindings?: Bindings;
};
declare function __svn_partial_with_any<
    Props = {},
    Events = {},
    Slots = {},
    Exports = {},
    Bindings = string,
>(
    render: { props: Props; events: Events; slots: Slots; exports?: Exports; bindings?: Bindings },
): {
    props: __SvnExpand<__SvnPropsAnyFallback<Props> & __SvnAllProps>;
    events: Events;
    slots: __SvnExpand<__SvnSlotsAnyFallback<Slots>>;
    exports?: Exports;
    bindings?: Bindings;
};
declare function __svn_partial_with_any<
    Props = {},
    Events = {},
    Slots = {},
    Exports = {},
    Bindings = string,
    OptionalProps extends keyof Props = any,
>(
    optionalProps: OptionalProps[],
    render: { props: Props; events: Events; slots: Slots; exports?: Exports; bindings?: Bindings },
): {
    props: __SvnExpand<
        __SvnWithOptionalProps<__SvnPropsAnyFallback<Props>, OptionalProps> & __SvnAllProps
    >;
    events: Events;
    slots: __SvnExpand<__SvnSlotsAnyFallback<Slots>>;
    exports?: Exports;
    bindings?: Bindings;
};
declare const __sveltets_2_partial: typeof __svn_partial;
declare const __sveltets_2_partial_with_any: typeof __svn_partial_with_any;
/** Upstream's `__sveltets_2_isomorphic_component_slots`. */
declare function __svn_isomorphic_component_slots<
    Props extends Record<string, any>,
    Events extends Record<string, any>,
    Slots extends Record<string, any>,
    Exports,
    Bindings,
>(klass: {
    props: Props;
    events: Events;
    slots: Slots;
    exports?: Exports;
    bindings?: Bindings;
}): __SvnIsomorphicComponent<
    __sveltets_2_PropsWithChildren<Props, Slots>,
    Events,
    Slots,
    Exports,
    Bindings
>;
declare const __sveltets_2_isomorphic_component_slots: typeof __svn_isomorphic_component_slots;
declare function __svn_with_typed_events<R extends { events: any }>(
    rendered: R,
): R & { typedEvents: R['events'] };
/**
 * The props of a component with slots as its consumers pass them:
 * upstream's `__sveltets_2_PropsWithChildren`, verbatim. The content
 * mapper writes it into the annotation of a default export.
 */
type __sveltets_2_PropsWithChildren<Props, Slots> = Props &
    (Slots extends { default: any }
        ? Props extends Record<string, never>
            ? any
            : { children?: any }
        : {});
type __sveltets_2_IsomorphicComponent<
    Props extends Record<string, any> = any,
    Events extends Record<string, any> = any,
    Slots extends Record<string, any> = any,
    Exports = {},
    Bindings = string,
> = __SvnIsomorphicComponent<Props, Events, Slots, Exports, Bindings>;

/**
 * Props / slots of a legacy JavaScript component as consumers see them.
 * An untyped `export let x = undefined` has type `undefined`, which
 * upstream (`SveltePropsAnyFallback` / `SvelteSlotsAnyFallback`,
 * applied by `__sveltets_2_partial`) widens to `any` so any value can
 * be passed. `__SvnExpand` is upstream's `Expand`, which flattens the
 * result into a plain object type.
 */
type __SvnExpand<T> = T extends infer O ? { [K in keyof O]: O[K] } : never;
type __SvnPropsAnyFallback<Props> = {
    [K in keyof Props]: Props[K] extends never ? never : Props[K] extends undefined ? any : Props[K];
};
type __SvnSlotsAnyFallback<Slots> = {
    [K in keyof Slots]: { [S in keyof Slots[K]]: Slots[K][S] extends undefined ? any : Slots[K][S] };
};

// SVELTE-4-COMPAT: `$$Generic<T>` is Svelte 4's pre-Svelte-5-generics-attr
// syntax for declaring a generic type parameter on a component — written
// as `type T = $$Generic<any>`. The syntax has no Svelte 5 equivalent;
// we alias to `any` so the reference resolves and the user's type usage
// downstream type-checks (loosely).
declare type $$Generic<T = any> = T;

// SVELTE-4-COMPAT: `__svn_invalidate(() => expr)` wraps the RHS of a
// reactive declaration (`$: NAME = expr`) in a lazy thunk. The
// purpose is purely type-checking: the thunk body is NEVER invoked,
// so TS's control-flow analysis treats any identifier references
// inside as lazy. That matters when `expr` references a `const`
// function declared LATER in the script — e.g.:
//
//     $: foo = helper(x)
//     const helper = (x: X) => …
//
// Without the wrap, TS fires TS2448 "used before its declaration"
// on `helper` because `$: foo = …` becomes `let foo = helper(x)`
// at source position, and the `const helper` at a later position
// triggers TDZ. With the wrap (`let foo = __svn_invalidate(() =>
// helper(x))`), the reference is inside an uncalled arrow; TDZ
// analysis doesn't apply, and the return type still flows out as
// the inferred `T` of the thunk.
//
// Mirrors upstream svelte2tsx's `__sveltets_2_invalidate` helper.
declare function __svn_invalidate<T>(fn: () => T): T;

// @@STATE_AMBIENTS_BEGIN@@
// Rune ambient declarations. Stripped when real Svelte 5 is installed,
// whose own globals declare them: upstream relies on those alone, and
// keeping both turns every rune into a two-overload set, so a mismatch
// reports TS2769 "No overload matches this call" instead of the direct
// assignability diagnostic.
/** `$state<T>(initial?)` declares reactive state. Macro.
 *
 * Two overloads:
 *   - `$state(value)` — normal initial. T inferred from the argument
 *     (or the explicit generic when one is given).
 *   - `$state()` — no initial. Return is `T | undefined`.
 *
 * Calls like `$state<T>(0)` where T is a generic parameter and 0 isn't
 * assignable to T fire TS2345 — matches Svelte's own behavior.
 *
 * Historical note: `$state` and `$state.raw` previously had two
 * additional overloads for `initial: null` and `initial: undefined`
 * literal types, and later an emit-side rewrite injecting the
 * variable's annotation as an explicit generic — both attempts to
 * keep `let el: T | null = $state(null)` from narrowing `el` to
 * `null` at the declaration. The overloads broke contextual typing
 * of explicit generics (`$state<Promise<T>>(new Promise(() => {}))`
 * and `$state.raw<ReadonlySet<string>>(new Set())` → TS2769: when a
 * generic overload set includes literal-type parameters, an explicit
 * `<T>` no longer propagates as the argument's contextual type — on
 * both tsc and tsgo). The rewrite made us LAXER than svelte-check:
 * with Svelte's own declarations the initializer narrows, a
 * top-level `if (el)` guard collapses to `never`, and member access
 * errors — which is also the runtime truth at init time (bind:this
 * assigns during mount, after the script body ran). We now mirror
 * Svelte's declaration shape for both runes and let the same error
 * surface; the fix users apply is the same one upstream users apply:
 * write the explicit generic (`$state<T | null>(null)`).
 */
declare function $state<T>(initial: T): T;
declare function $state<T>(): T | undefined;
declare namespace $state {
    function eager<T>(value: T): T;
    function raw<T>(initial: T): T;
    function raw<T>(): T | undefined;
    function snapshot<T>(value: T): T;
}

/** `$derived(expression)` re-evaluates whenever its dependencies change. */
declare function $derived<T>(expression: T): T;
declare namespace $derived {
    function by<T>(fn: () => T): T;
}

/** `$effect(fn)` runs a side effect after every dependency change. */
declare function $effect(fn: () => void | (() => void)): void;
declare namespace $effect {
    function pre(fn: () => void | (() => void)): void;
    function root(fn: () => void | (() => void)): () => void;
    function tracking(): boolean;
    function pending(): number;
}

/** `$props()` declares the component's prop bag. Like Svelte's own
 * declaration it takes no type argument: the props are typed by
 * annotating the declaration (`let { a }: Props = $props()`). */
declare function $props(): any;
declare namespace $props {
    function id(): string;
}

/** `$bindable<T>(fallback?)` marks a prop as two-way bindable. */
declare function $bindable<T>(fallback?: T): T;

/** `$inspect(...values)` logs values whenever they change in dev.
 *
 * `with` is declared as a property (arrow function type), not a method.
 * Matches real svelte: the property form is contravariant in its
 * parameter type, which matters when the returned object is assigned
 * to a stricter handler shape — method form would be bivariant and
 * silently accept looser callbacks.
 */
declare function $inspect<T extends any[]>(
    ...values: T
): { with: (fn: (type: 'init' | 'update', ...values: T) => void) => void };
declare namespace $inspect {
    function trace(name?: string): void;
}

/** `$host<El>()` returns the host element for a custom-element component.
 *
 * Constraint matches real svelte: the parameter must extend `HTMLElement`.
 */
declare function $host<El extends HTMLElement = HTMLElement>(): El;
// @@STATE_AMBIENTS_END@@

// Internal helpers emitted by svelte-check-native into generated `.svelte.ts`
// files. Declared here so the generated code type-checks. The `__svn_*`
// prefix marks them as ours; user code shouldn't touch them.

/**
 * Iterable wrapper for `{#each}` blocks. Mirrors upstream's
 * `__sveltets_2_ensureArray` parameter exactly: the constraint fires
 * TS2345 on non-arraylike non-iterable expressions (`{#each {}}`,
 * `{#each 1}`). Svelte 5 iterates nothing for `undefined` / `null`, so
 * when the installed `svelte` exports `mount` the parameter widens to
 * accept them, and `Foo[] | undefined` infers `T` as `Foo[]` for item
 * typing. Svelte 4 throws on them, so there the widening is `never` and
 * a possibly undefined value fires TS2345.
 */
declare function __svn_each_items<T extends ArrayLike<unknown> | Iterable<unknown>>(
    value: T | (typeof import('svelte') extends { mount: any } ? (undefined | null) : never),
): Iterable<__SvnEachItem<T>>;

/** Resolved item type for `__svn_each_items`. The `0 extends 1 & T` guard preserves `any` (avoids the conditional-type-distribution-collapses-to-unknown trap). */
type __SvnEachItem<T> = 0 extends 1 & T
    ? any
    : T extends ArrayLike<infer U>
        ? U
        : T extends Iterable<infer U>
            ? U
            : never;

/**
 * Value-level item of an `{#each}` source, used to resolve a binding
 * exposed through a `<slot>`. Same signature as upstream's
 * `__sveltets_2_unwrapArr`: only an array-like source yields its item
 * type; any other source (a `Set`, a `Map`) infers `unknown`, so the
 * slot binding a consumer receives is `unknown` too.
 */
declare function __svn_unwrap_arr<T>(arr: ArrayLike<T>): T;
declare function __sveltets_2_unwrapArr<T>(arr: ArrayLike<T>): T;
/** Value-level result of an `{#await}` source (`__sveltets_2_unwrapPromiseLike`). */
declare function __svn_unwrap_promise_like<T>(promise: PromiseLike<T> | T): T;
declare function __sveltets_2_unwrapPromiseLike<T>(promise: PromiseLike<T> | T): T;
/**
 * The instance a component constructor creates. A slot `let:` name
 * resolves to `__svn_instance_of(Comp).$$slot_def['slot'].name`
 * (`__sveltets_2_instanceOf`); a component that is not a constructor
 * fails the argument check and resolves to `any`, as upstream's does.
 */
declare function __svn_instance_of<T = any>(type: new (...args: any[]) => T): T;
declare function __sveltets_2_instanceOf<T = any>(type: new (...args: any[]) => T): T;

/**
 * svelte2tsx's event-object helpers, verbatim: the TypeScript 7 mode's
 * emit writes a component's events the way svelte2tsx does.
 */
declare function __sveltets_2_mapWindowEvent<K extends keyof HTMLBodyElementEventMap>(
    event: K
): HTMLBodyElementEventMap[K];
declare function __sveltets_2_mapBodyEvent<K extends keyof WindowEventMap>(
    event: K
): WindowEventMap[K];
declare function __sveltets_2_mapElementEvent<K extends keyof HTMLElementEventMap>(
    event: K
): HTMLElementEventMap[K];
declare function __sveltets_2_bubbleEventDef<Events, K extends keyof Events>(
    events: Events, eventKey: K
): Events[K];
declare function __sveltets_2_bubbleEventDef(
    events: any, eventKey: string
): any;
declare const __sveltets_2_customEvent: CustomEvent<any>;
declare function __sveltets_2_toEventTypings<Typings>(): {[Key in keyof Typings]: CustomEvent<Typings[Key]>};
declare function __sveltets_2_unionType<T1, T2>(t1: T1, t2: T2): T1 | T2;
declare function __sveltets_2_unionType<T1, T2, T3>(t1: T1, t2: T2, t3: T3): T1 | T2 | T3;
declare function __sveltets_2_unionType<T1, T2, T3, T4>(t1: T1, t2: T2, t3: T3, t4: T4): T1 | T2 | T3 | T4;
declare function __sveltets_2_unionType(...types: any[]): any;
declare function __sveltets_2_transitionRest<P extends any[]>(fn: ((...args: P) => any) | null | undefined): P extends [any, any, any, ...infer Rest]
    ? Rest extends [any, ...any[]] ? [] : [{ direction: 'in' | 'out' | 'both' }]
    : [];
declare function __sveltets_2_transitionRest(fn: unknown): [];

/**
 * Reviewer follow-up #2: extract a child component's events surface
 * for the parent's bubbled-event projection. When the wrapper has
 * `<Child on:NAME />` (no value, event-bubble shorthand), the
 * wrapper's own `$$Events` carries NAME with Child's declared event
 * type — projected as `__SvnComponentEvents<typeof Child>["NAME"]`.
 *
 * Three branches:
 *   1. `__svn_events` marker present (iso shape with declared
 *      $$Events) → return the marker's E.
 *   2. Plain `Component<P, X, B>` (fn-component shape, no events
 *      surface) → return `Record<string, any>` so the projected
 *      event types as `any` (matches upstream's lax fallback for
 *      runes-only components).
 *   3. Anything else (synthetic dynamic-component root, malformed
 *      input) → `Record<string, any>` lax fallback.
 *
 * Mirrors upstream svelte2tsx's `__sveltets_2_bubbleEventDef(
 * __sveltets_2_instanceOf(<Comp>).$$events_def, '<name>')`
 * semantics at type-level — we project from the typed marker
 * directly, no runtime helper call needed.
 */
/**
 * Reviewer follow-up #3 (round 4): also extract events from
 * legacy / external `SvelteComponentTyped<Props, Events, Slots>`
 * class constructors that don't carry the `__svn_events` marker.
 * Pre-fix only the marker branch fired, so package-installed
 * Svelte-3-style components forwarded their events as `any` when
 * a wrapper bubbled them.
 *
 * Branch order:
 *   1. `__svn_events` marker — our overlay's strict shape.
 *   2. Class constructor returning a `SvelteComponent<P, E, S>`
 *      instance — covers both legacy `SvelteComponentTyped<P, E,
 *      S>` (deprecated alias) and our own iso interface's `new`
 *      sig when the marker is absent. Inferring `E` directly
 *      from `SvelteComponent`'s second type parameter.
 *   3. Callable `Component<P, X, B>` (Svelte-5 fn-component
 *      shape) — no events parameter. Fall through to
 *      `Record<string, any>` for the lax fallback (matches
 *      upstream's behavior for runes-only components).
 */
type __SvnComponentEvents<C> = C extends { readonly __svn_events: infer E }
    ? E
    : C extends new (...args: any[]) => import('svelte').SvelteComponent<any, infer E extends Record<string, any>, any>
      ? E
      : Record<string, any>;

/**
 * SlotHandler PLAN Stage 4: extract a child component's slot
 * surface for the parent's let-forwarded slot projection. When
 * a wrapper has `<Wrapper let:tooltip><slot {tooltip}/></Wrapper>`,
 * the slot-def's `tooltip` entry projects as
 * `__SvnComponentSlots<typeof Wrapper>['default']['tooltip']`.
 *
 * Branch order:
 *   1. `__svn_slots` marker — reserved for a future strict-shape
 *      opt-in (no current emit path produces it).
 *   2. Class constructor returning a `SvelteComponent<P, E, S>`
 *      instance — extracts `S` directly. Covers our iso interface's
 *      `new` signature AND legacy `SvelteComponentTyped<P, E, S>`
 *      class components.
 *   3. Anything else (callable `Component<P, X, B>` /
 *      synthetic root) → `Record<string, Record<string, any>>` so
 *      `[slotName][propName]` indexing falls through to `any`
 *      without a TS lookup error.
 */
type __SvnComponentSlots<C> = C extends { readonly __svn_slots: infer S }
    ? S
    : C extends new (...args: any[]) => import('svelte').SvelteComponent<any, any, infer S extends Record<string, any>>
      ? S
      : Record<string, Record<string, any>>;

/**
 * Reviewer follow-up #3b: convert a wrapped `$$Events` map back to
 * the DETAIL form for `createEventDispatcher`'s type argument. The
 * wrapped form `{ name: CustomEvent<T> }` is what the user declares
 * in `interface $$Events`; the dispatcher's `<T>` wants the inner
 * detail type for each entry, so unwrap each `CustomEvent<…>`
 * back to `…`.
 *
 * Mirrors upstream `__sveltets_2_CustomEvents` in
 * `svelte2tsx/svelte-shims.d.ts`. Used in the synthesised
 * `createEventDispatcher<__SvnCustomEvents<$$Events>>()` rewrite —
 * after the rewrite, `dispatch('name', detail)` calls type-check
 * `detail` against the original `$$Events.name` payload type.
 */
/**
 * Reviewer follow-up #4 (round 4): filter to keys whose declared
 * value is `CustomEvent<…>` so non-CustomEvent declared events
 * don't leak into the dispatcher's signature. Pre-fix the helper
 * kept every key of `$$Events` and merely unwrapped CustomEvent —
 * so an `interface $$Events { click: MouseEvent }` would
 * incorrectly permit `dispatch('click', …)` on an event that's
 * actually a native DOM event (which Svelte's runtime can't
 * dispatch via `createEventDispatcher`).
 *
 * Mirrors upstream `__sveltets_2_CustomEvents` byte-for-byte
 * (`svelte-shims.d.ts:139-141`): `KeysMatching<T, CustomEvent>`
 * narrows to dispatchable entries; the inner conditional
 * unwraps the detail type per entry.
 */
type __SvnKeysMatching<Obj, V> = {
    [K in keyof Obj]-?: Obj[K] extends V ? K : never;
}[keyof Obj];

type __SvnCustomEvents<T> = {
    [K in __SvnKeysMatching<T, CustomEvent>]: T[K] extends CustomEvent ? T[K]['detail'] : T[K];
};

/**
 * Fresh `any` placeholder. Used as the anchor / target argument in the
 * emitted `new Comp({ target: __svn_any(), props: {...} })` call.
 *
 * Declared generic with `T = any` so callers can narrow the return at
 * the call site when needed; default usage gets plain `any`.
 */
declare function __svn_any<T = any>(): T;

/**
 * `<svelte:self>`: an untyped instance. A component cannot name its own
 * type inside its render function, so svelte2tsx constructs it with
 * `__sveltets_2_createComponentAny({ props })` (InlineComponent.ts):
 * any props, any events and slots. Upstream's declaration, verbatim;
 * our emit uses the `__svn_` alias.
 */
declare function __sveltets_2_createComponentAny(
    props: Record<string, any>,
): import('svelte').SvelteComponent<any, any, any>;
declare const __svn_create_component_any: typeof __sveltets_2_createComponentAny;

/**
 * JS-overlay definite-assign: `let b; b = __svn_any(b);` is the JS
 * equivalent of the TS-overlay `let b!: T;` splice — a self-assign
 * through an any-cast helper that satisfies TS flow analysis without
 * emitting TS-only syntax (`!:`, `as`) that would fire TS8010 in a
 * `.svelte.svn.js` file. Mirrors upstream svelte2tsx's
 * `__sveltets_2_any(name)` self-assignment pattern (see
 * ExportedNames.ts; produces `b = __sveltets_2_any(b)` after each
 * Svelte-4 `export let` declaration).
 *
 * Return type is `any` unconditionally — the purpose is to widen,
 * not preserve, so downstream reads aren't flow-narrowed back to
 * the original (possibly uninitialised-shaped) type.
 */
declare function __svn_any(x: any): any;
/**
 * svelte2tsx's own name. The content mapper's `$:` comma-list rewrite
 * (`$: a, b, update()` → `__sveltets_2_any(a), …`) calls it.
 */
declare function __sveltets_2_any(...dummy: any[]): any;

/**
 * Type-erasing wrapper that returns `{}` regardless of its inputs.
 * Mirrors upstream svelte2tsx's `__sveltets_2_empty` (svelte-shims-v4.d.ts:139).
 *
 * Used to wrap `data-*` attribute pairs in DOM-element createElement
 * calls so TS sees the value expression as a real read (suppressing
 * TS6133 on identifiers used only there) without polluting the
 * strict typed-attribute interface with the dynamic key. Emit
 * pattern (matches upstream Attribute.ts:86-94):
 *
 *     svelteHTML.createElement("div", {
 *         ...__svn_empty({"data-tid": tid}),
 *     });
 *
 * The spread of `{}` injects nothing into the resulting object,
 * so per-element strict typing still works; the inner `{...}`
 * literal is type-checked normally so `tid` counts as referenced.
 */
declare function __svn_empty(...dummy: any[]): {};

/**
 * `interface $$Props` cross-check shim. When the component declares a
 * Svelte-4 `$$Props` interface AND a sibling `export let X: T`, the
 * render fn returns its props as
 *
 *     { ...__svn_ensure_right_props<{ X: T; ... }>(__svn_any("") as $$Props) } as $$Props
 *
 * (mirrors upstream svelte2tsx's `__sveltets_2_ensureRightProps` —
 * `svelte-shims-v4.d.ts:62`). The type-arg constraint fires TS2345
 * when `$$Props['X']` is wider than `T` (optional vs required) or
 * missing a let-declared name. The `: {}` return is intentionally
 * empty so the spread leaves the surrounding `as $$Props` cast as
 * the props' final type — no inference leak from the assertion.
 */
declare function __svn_ensure_right_props<Props>(props: Props): {};

/**
 * Svelte 5 `bind:X={getter, setter}` helper. Mirrors upstream
 * `__sveltets_2_get_set_binding` (svelte2tsx/svelte-shims-v4.d.ts:269)
 * with the `__svn_*` prefix mandated by CLAUDE.md architecture rule #6.
 *
 * `T` is inferred once per call site. The getter's return and the
 * setter's parameter are BOTH checked against `T`, and the return
 * flows to the prop slot — so a mismatched setter (e.g. `bind:value={
 * () => s, (n: number) => …}` where the child expects `string`) fires
 * TS2322/TS2345 at the call site. Without this helper, emit would
 * invoke just the getter (`(getter)()`) and the setter would go
 * type-unchecked.
 */
declare function __svn_get_set_binding<T>(
    get: (() => T) | null | undefined,
    set: (t: T) => void,
): T;
declare const __sveltets_2_get_set_binding: typeof __svn_get_set_binding;

/**
 * Slot-prop type-checker factory. Mirrors upstream
 * `__sveltets_2_createCreateSlot<Slots>` (svelte2tsx/svelte-shims-
 * v4.d.ts:135) with the `__svn_*` prefix mandated by CLAUDE.md rule
 * #6.
 *
 * Emit calls this once per render fn (gated on the presence of
 * `<slot>` elements) and stashes the result in
 * `const __svn_create_slot = __svn_create_create_slot<$$Slots>();`.
 * Each `<slot name="X" prop1={…} prop2={…}>` then emits as
 * `__svn_create_slot("X", { prop1: …, prop2: … });` — the inner
 * call's signature checks the slot name against `keyof $$Slots`
 * (TS2345 on unknown names) and the attrs object against
 * `$$Slots[Name]` (TS2322 on prop type mismatches, TS2353 on excess
 * props).
 *
 * When no `interface $$Slots` is declared, the default
 * `Record<string, Record<string, any>>` keeps every slot+attr pair
 * silent — Svelte-4 components that opt out of strict slot typing
 * pay no false-positive cost.
 */
declare function __svn_create_create_slot<
    Slots = Record<string, Record<string, any>>,
>(): <SlotName extends keyof Slots>(
    slotName: SlotName,
    attrs: Slots[SlotName],
) => Record<string, any>;

/**
 * Carries the literal-string union of bindable prop names through
 * the render-fn's `bindings:` field for runes-mode components.
 * Mirrors upstream `__sveltets_$$bindings` (svelte2tsx/svelte-shims-
 * v4.d.ts:271) with the `__svn_*` prefix mandated by CLAUDE.md rule
 * #6.
 *
 * Each `bind:NAME={target}` site on a component instantiation emits
 * `__svn_inst_N.$$bindings = 'NAME';` post-`new`. The instance's
 * `$$bindings?: B` field is `?: 'a' | 'b'` for runes-mode components
 * with `let { a = $bindable(), b = $bindable() } = $props()`, so
 * assigning a non-bindable name fires TS2322 with the upstream
 * "Cannot use 'bind:' with this property" message after LS post-
 * filter. Svelte-4 components route through `bindings: string` (lax
 * — every `export let` / `export function` is bindable) so this
 * helper never fires there.
 */
declare function __svn_$$bindings<Bindings extends string[]>(
    ...bindings: Bindings
): Bindings[number];

/**
 * Normalize a component value to a constructor, so every instantiation
 * is emitted the same way:
 *
 *     { const $$_CN = __svn_ensure_component(Comp);
 *       new $$_CN({ target: __svn_any(), props: { ... } }); }
 *
 * Same declaration as upstream's `__sveltets_2_ensureComponent`:
 *
 *   - A class-form component (anything constructible into a value with
 *     the `$$prop_def` / `$$events_def` / `$$slot_def` carriers — our
 *     own `$$IsomorphicComponent` defaults included) passes through, so
 *     a generic class keeps its type parameters for the `new` site.
 *   - A Svelte 5 `Component<Props, Exports, Bindings>` becomes a
 *     constructor whose instance is `SvelteComponent<Props,
 *     Props['$$events'], Props['$$slots']>`. Props that do not declare
 *     `$$events` / `$$slots` leave the instance's events and slots
 *     `unknown`, so `on:` handlers, `slot="…"` children and `let:`
 *     bindings on such a component are not typed.
 *   - Anything else fails the constraint (a plain class: TS2345 at the
 *     component name) or, when it is callable like a `Component` (a
 *     helper function, `Date`), maps to `never`, which the `new`
 *     reports (TS2351).
 *
 * The intermediate local is what makes generic inference work: TS binds
 * the construct signature's generics at the `new` site, where the
 * concrete prop values are visible.
 */
declare function __svn_ensure_component<
    T extends
        | ConstructorOfATypedSvelteComponent
        | (typeof import('svelte') extends { mount: any }
              ? // @ts-ignore svelte.Component doesn't exist in Svelte 4
                import('svelte').Component<any, any, any>
              : never)
        | null
        | undefined,
>(
    type: T,
): NonNullable<
    T extends ConstructorOfATypedSvelteComponent
        ? T
        : typeof import('svelte') extends { mount: any }
          ? // @ts-ignore svelte.Component doesn't exist in Svelte 4
            T extends import('svelte').Component<
                infer Props extends Record<string, any>,
                infer Exports extends Record<string, any>,
                infer Bindings extends string
            >
              ? new (
                    options: import('svelte').ComponentConstructorOptions<Props>,
                ) => import('svelte').SvelteComponent<Props, Props['$$events'], Props['$$slots']> &
                    Exports & { $$bindings: Bindings }
              : never
          : never
>;
declare function __sveltets_2_ensureComponent<
    T extends
        | ConstructorOfATypedSvelteComponent
        | (typeof import('svelte') extends { mount: any }
              ? // @ts-ignore svelte.Component doesn't exist in Svelte 4
                import('svelte').Component<any, any, any>
              : never)
        | null
        | undefined,
>(
    type: T,
): NonNullable<
    T extends ConstructorOfATypedSvelteComponent
        ? T
        : typeof import('svelte') extends { mount: any }
          ? // @ts-ignore svelte.Component doesn't exist in Svelte 4
            T extends import('svelte').Component<
                infer Props extends Record<string, any>,
                infer Exports extends Record<string, any>,
                infer Bindings extends string
            >
              ? new (
                    options: import('svelte').ComponentConstructorOptions<Props>,
                ) => import('svelte').SvelteComponent<Props, Props['$$events'], Props['$$slots']> &
                    Exports & { $$bindings: Bindings }
              : never
          : never
>;

/**
 * Partial<> variant that widens each prop with `| null`. Required
 * props become optional (same as `Partial<>` — bind:, spread, and
 * implicit children absorb the "missing" case), AND variables the
 * user typed `T | null` (common with `bind:this` stored in `$state<T
 * | null>(null)`) can be passed in without a TS2322 "`HTMLElement |
 * null` not assignable to `HTMLElement | undefined`" mismatch.
 * Excess-property checks (typo'd prop names) and contextual-typing
 * flow (callback destructures, snippet params) are preserved.
 */
type __SvnPropsPartial<P> = { [K in keyof P]?: P[K] | null };

// v0.3 Item 7: the `__svn_bind_this_check<El>(target)` shim that
// previously lived here was removed. Its `target: El | null |
// undefined` signature rejected legitimate broader-type declarations
// (`let el: HTMLElement | null` on a `<div>`) because `HTMLElement`
// is a SUPERTYPE of `HTMLDivElement`. Current Item 7 emit uses the
// assignment-direction shape (matches upstream's Binding.ts:85-93):
//     void /* bind:this */ ((): void => {
//         EXPR = null as any as HTMLElementTagNameMap['tag'];
//     });
// where the LHS-accepts-RHS check correctly admits broader
// declared types while still flagging truly-wrong element types
// (e.g. `HTMLSpanElement` declared, bound on `<input>`).

/**
 * Branded-`any` return for snippet arrow-callback bodies. Svelte's
 * `Snippet<[...]>` type brands its return shape so a bare
 * `(args) => void` can't structurally satisfy it. The arrow emits a
 * `return __svn_snippet_return();` tail so the callback assigns
 * cleanly into a `Snippet<[...]>` prop slot while contextual typing
 * still flows from the slot's signature into the parameters.
 */
declare function __svn_snippet_return(): any;

/**
 * CSS-custom-property prop on a component — Svelte 5 accepts
 * `<Foo --accent-color="red">` as a CSS variable passthrough to
 * the component's wrapper, NOT as a typed prop. Emit spreads the
 * value through this helper so the key contributes `{}` (nothing)
 * to the component's Props object — no TS2353 "does not exist in
 * type" against the component's declared Props. Mirrors upstream
 * svelte2tsx's `__sveltets_2_cssProp`.
 */
declare function __svn_css_prop(prop: Record<string, any>): {};

/**
 * Action-directive return shape — matches Svelte's `ActionReturn` plus
 * the `$$_attributes` hook svelte2tsx uses to forward action-declared
 * attributes back onto the element.
 */
type __SvnActionReturnType =
    | {
          update?: (args: any) => void;
          destroy?: () => void;
          $$_attributes?: Record<string, any>;
      }
    | void;

/**
 * Wraps an action invocation — `action(element, params)` — so its
 * return value type-checks against `ActionReturn` and any
 * `$$_attributes` the action advertises can be picked up by the
 * enclosing element's attribute pass.
 *
 * The important half for us is the ARGUMENT side: `action(element,
 * params)` is a real function call, so TypeScript contextually types
 * `params` against the action's declared second parameter. For
 * `use:enhance={({formData}) => ...}` that flows `SubmitFunction`'s
 * parameter shape into the arrow's destructure — and fires TS2339 on
 * any property name that isn't on that shape (the user-reported
 * `{form, data, submit}` miss).
 */
declare function __svn_ensure_action<T extends __SvnActionReturnType>(
    actionCall: T,
): T extends { $$_attributes?: any } ? T['$$_attributes'] : {};

/**
 * Transition-directive return shape — matches Svelte's
 * `TransitionConfig` (or a thunk producing one). Mirrors upstream's
 * `__sveltets_2_SvelteTransitionReturnType` at
 * `language-tools/packages/svelte2tsx/svelte-shims-v4.d.ts:175-176`.
 */
type __SvnTransitionConfig = {
    delay?: number;
    duration?: number;
    easing?: (t: number) => number;
    css?: (t: number, u: number) => string;
    tick?: (t: number, u: number) => void;
};
type __SvnTransitionReturnType = __SvnTransitionConfig | (() => __SvnTransitionConfig);

/**
 * Wraps a `transition:` / `in:` / `out:` directive invocation —
 * `transitionFn(element, params)` — so its return value type-checks
 * against `TransitionConfig`. The wrapper is also the syntactic
 * anchor the diagnostic post-filter
 * (`crates/typecheck/src/filters.rs::is_overlay_in_ensure_transition_call`)
 * uses to drop TS2554 "Expected 3 arguments" — Svelte's transition
 * runtime supplies the optional 3rd `_context` parameter, but tsgo
 * fires 2554 when the user's transition function declares it as
 * required and we only pass 2 args at the synthetic call site. Mirrors
 * upstream's `__sveltets_2_ensureTransition` + the
 * `expectedTransitionThirdArgument` filter at
 * `language-server/src/plugins/typescript/features/DiagnosticsProvider.ts:663-700`.
 */
declare function __svn_ensure_transition(transitionCall: __SvnTransitionReturnType): {};

/**
 * Intersect up to N action-return-attributes types so they flow
 * through `svelteHTML.createElement("tag", actions, attrs)`'s 3-arg
 * overload. Upstream `svelte2tsx` emits this as `__sveltets_2_union`;
 * the signature is the same — return type is `T1 & T2 & T3 & …`.
 *
 * Called as `__svn_union(__svn_action_0, __svn_action_1, …)` when an
 * element has `use:` directives. The intersection is the second arg
 * to `svelteHTML.createElement` (the `attrsEnhancers: T` slot); the
 * attrs literal's type becomes `Elements[Key] & T` which tsgo
 * eagerly expands (unlike the 2-arg overload's `Elements[Key]` alias
 * form). This gives TS2353 diagnostic messages against the expanded
 * `Omit<HTMLAttributes<HTMLDivElement>, never> & HTMLAttributes<any>`
 * form that matches upstream byte-for-byte.
 */
declare function __svn_union<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10>(
    t1: T1,
    t2?: T2,
    t3?: T3,
    t4?: T4,
    t5?: T5,
    t6?: T6,
    t7?: T7,
    t8?: T8,
    t9?: T9,
    t10?: T10,
): T1 & T2 & T3 & T4 & T5 & T6 & T7 & T8 & T9 & T10;

/**
 * Map an HTML/SVG tag name back to the real element type so action
 * directives emit `action(__svn_map_element_tag('form'), params)` with
 * a proper `HTMLFormElement` in the first slot. Actions that declare a
 * specific element type (e.g. `Action<HTMLFormElement, P>`) are checked
 * against the concrete type.
 *
 * Same overloads as upstream's `svelteHTML.mapElementTag`: any other
 * tag — a custom element, `svelte:window`, `svelte:element` — maps to
 * `any`, so the directive's element parameter is unconstrained there.
 */
declare function __svn_map_element_tag<K extends keyof ElementTagNameMap>(
    tag: K,
): ElementTagNameMap[K];
declare function __svn_map_element_tag<K extends keyof SVGElementTagNameMap>(
    tag: K,
): SVGElementTagNameMap[K];
declare function __svn_map_element_tag(tag: any): any;

/**
 * Phantom value used as the second argument to animate-directive call
 * emissions. Svelte's `Animation` typing declares
 *
 *     (node: Element, animation: { from: DOMRect; to: DOMRect }, params?: P) => AnimationConfig
 *
 * — the middle slot has a fixed structural shape we don't synthesize
 * at the call site. Mirrors upstream svelte2tsx's
 * `__sveltets_2_AnimationMove`. See the `animate:` directive emit
 * (`crates/emit/src/nodes/animation.rs`).
 */
declare const __svn_AnimationMove: { from: DOMRect; to: DOMRect };
declare var __sveltets_2_AnimationMove: { from: DOMRect; to: DOMRect };

/**
 * Result shape an `animate:` function must return. Mirrors upstream's
 * `__sveltets_2_SvelteAnimationReturnType`: an all-optional object
 * type, so a function returning anything with no property in common
 * (a cleanup thunk, a number) fails as a weak-type mismatch (TS2559).
 */
type __SvnAnimationReturnType = {
    delay?: number;
    duration?: number;
    easing?: (t: number) => number;
    css?: (t: number, u: number) => string;
    tick?: (t: number, u: number) => void;
};
type __sveltets_2_SvelteAnimationReturnType = __SvnAnimationReturnType;
/** Wraps an `animate:NAME(...)` call so its result is checked as an animation config. */
declare function __svn_ensure_animation(animationCall: __SvnAnimationReturnType): {};
declare function __sveltets_2_ensureAnimation(animationCall: __SvnAnimationReturnType): {};

/**
 * Wraps the call of a `{@render EXPR}` tag. The parameter is the value
 * a Svelte snippet returns — a branded type no ordinary function
 * produces — so rendering something that is not a snippet (a function
 * returning `void` or `string`) fails the argument check (TS2345).
 * `undefined` / `null` pass, for optional-chained `{@render s?.()}`.
 */
declare function __svn_ensure_snippet(
    val: ReturnType<import('svelte').Snippet> | undefined | null,
): any;
declare function __sveltets_2_ensureSnippet(
    val: ReturnType<import('svelte').Snippet> | undefined | null,
): any;

/**
 * Validate that a style-directive value expression type-checks
 * against the set of legal CSS-value runtime types. Emitted for
 * each `style:prop={value}` as
 *   `__svn_ensure_type(String, Number, value);`
 * and for each text+mustache quoted form as
 *   `__svn_ensure_type(String, Number, \`…${expr}…\`);`
 *
 * The single-type form accepts `T | undefined | null`; the two-type
 * form accepts `T1 | T2 | undefined | null`. Passing an `unknown`
 * binding fires TS2345 "Argument of type 'unknown' is not
 * assignable…", mirroring upstream svelte2tsx's
 * `__sveltets_2_ensureType` behavior
 * (`language-tools/packages/svelte2tsx/svelte-shims-v4.d.ts:180-181`).
 *
 * Historical note: previously the 3rd param was loose `unknown`.
 * That was a workaround for charting-lib-style Canvas/Html/Svg
 * TS7034/7005 false-positives on Svelte-4 `export let zIndex =
 * undefined` props. The JS-overlay flip (`.svelte.svn.js` for
 * lang=js sources) routes those files through `noImplicitAny:false`,
 * so the strict constraint is safe now. The stricter form is
 * load-bearing for CMS-style component-preview / style-directive
 * TS2345/TS18046 diagnostics.
 */
declare function __svn_ensure_type<T>(
    type: new (...args: any[]) => T,
    el: T | undefined | null,
): {};
declare function __svn_ensure_type<T1, T2>(
    type1: new (...args: any[]) => T1,
    type2: new (...args: any[]) => T2,
    el: T1 | T2 | undefined | null,
): {};

// Ambient `svelteHTML` namespace — VENDORED from Svelte's own
// `svelte-html.d.ts` (svelte@5.55.4, MIT-licensed). svelte-check
// loads that file from the installed `svelte` package (falling back
// to svelte2tsx's `svelte-jsx-v4.d.ts` only when the package has
// none), so DOM-element emit (`svelteHTML.createElement("tag",
// { …attrs })`) is typed from `svelte/elements`: every key of
// `SvelteHTMLElements`, including `<svelte:boundary>` and the user's
// own augmentations of that interface, reaches
// `IntrinsicElements` through the `extends` clause.
//
// The runtime (typecheck/src/lib.rs) does the same: when the
// workspace's svelte ships `svelte-html.d.ts`, the block between the
// `SVELTE_HTML` begin/end markers below is blanked and that file
// goes into the overlay's `files` instead, so the element typings
// track the user's Svelte version exactly (5.19 still lists the
// `svelte:*` keys itself; 5.55 inherits them). This copy is what a
// workspace without such a file gets.
// @@SVELTE_HTML_BEGIN@@

type __svn_SvelteHTMLElements = import('svelte/elements').SvelteHTMLElements;

declare namespace svelteHTML {
    function mapElementTag<K extends keyof ElementTagNameMap>(
        tag: K
    ): ElementTagNameMap[K];
    function mapElementTag<K extends keyof SVGElementTagNameMap>(
        tag: K
    ): SVGElementTagNameMap[K];
    function mapElementTag(tag: any): any;

    function createElement<Elements extends IntrinsicElements, Key extends keyof Elements>(
        element: Key | undefined | null,
        attrs: string extends Key ? import('svelte/elements').HTMLAttributes<any> : Elements[Key]
    ): Key extends keyof ElementTagNameMap
        ? ElementTagNameMap[Key]
        : Key extends keyof SVGElementTagNameMap
            ? SVGElementTagNameMap[Key]
            : any;
    function createElement<Elements extends IntrinsicElements, Key extends keyof Elements, T>(
        element: Key | undefined | null,
        attrsEnhancers: T,
        attrs: (string extends Key ? import('svelte/elements').HTMLAttributes<any> : Elements[Key]) & T
    ): Key extends keyof ElementTagNameMap
        ? ElementTagNameMap[Key]
        : Key extends keyof SVGElementTagNameMap
            ? SVGElementTagNameMap[Key]
            : any;

    interface HTMLAttributes<T extends EventTarget = any> {}
    interface SVGAttributes<T extends EventTarget = any> {}

    type HTMLProps<Property extends keyof import('svelte/elements').SvelteHTMLElements, Override> =
        Omit<import('svelte/elements').SvelteHTMLElements[Property], keyof Override> & Override;

    interface IntrinsicElements extends __svn_SvelteHTMLElements {
        a: HTMLProps<'a', HTMLAttributes>;
        abbr: HTMLProps<'abbr', HTMLAttributes>;
        address: HTMLProps<'address', HTMLAttributes>;
        area: HTMLProps<'area', HTMLAttributes>;
        article: HTMLProps<'article', HTMLAttributes>;
        aside: HTMLProps<'aside', HTMLAttributes>;
        audio: HTMLProps<'audio', HTMLAttributes>;
        b: HTMLProps<'b', HTMLAttributes>;
        base: HTMLProps<'base', HTMLAttributes>;
        bdi: HTMLProps<'bdi', HTMLAttributes>;
        bdo: HTMLProps<'bdo', HTMLAttributes>;
        big: HTMLProps<'big', HTMLAttributes>;
        blockquote: HTMLProps<'blockquote', HTMLAttributes>;
        body: HTMLProps<'body', HTMLAttributes>;
        br: HTMLProps<'br', HTMLAttributes>;
        button: HTMLProps<'button', HTMLAttributes>;
        canvas: HTMLProps<'canvas', HTMLAttributes>;
        caption: HTMLProps<'caption', HTMLAttributes>;
        cite: HTMLProps<'cite', HTMLAttributes>;
        code: HTMLProps<'code', HTMLAttributes>;
        col: HTMLProps<'col', HTMLAttributes>;
        colgroup: HTMLProps<'colgroup', HTMLAttributes>;
        data: HTMLProps<'data', HTMLAttributes>;
        datalist: HTMLProps<'datalist', HTMLAttributes>;
        dd: HTMLProps<'dd', HTMLAttributes>;
        del: HTMLProps<'del', HTMLAttributes>;
        details: HTMLProps<'details', HTMLAttributes>;
        dfn: HTMLProps<'dfn', HTMLAttributes>;
        dialog: HTMLProps<'dialog', HTMLAttributes>;
        div: HTMLProps<'div', HTMLAttributes>;
        dl: HTMLProps<'dl', HTMLAttributes>;
        dt: HTMLProps<'dt', HTMLAttributes>;
        em: HTMLProps<'em', HTMLAttributes>;
        embed: HTMLProps<'embed', HTMLAttributes>;
        fieldset: HTMLProps<'fieldset', HTMLAttributes>;
        figcaption: HTMLProps<'figcaption', HTMLAttributes>;
        figure: HTMLProps<'figure', HTMLAttributes>;
        footer: HTMLProps<'footer', HTMLAttributes>;
        form: HTMLProps<'form', HTMLAttributes>;
        h1: HTMLProps<'h1', HTMLAttributes>;
        h2: HTMLProps<'h2', HTMLAttributes>;
        h3: HTMLProps<'h3', HTMLAttributes>;
        h4: HTMLProps<'h4', HTMLAttributes>;
        h5: HTMLProps<'h5', HTMLAttributes>;
        h6: HTMLProps<'h6', HTMLAttributes>;
        head: HTMLProps<'head', HTMLAttributes>;
        header: HTMLProps<'header', HTMLAttributes>;
        hgroup: HTMLProps<'hgroup', HTMLAttributes>;
        hr: HTMLProps<'hr', HTMLAttributes>;
        html: HTMLProps<'html', HTMLAttributes>;
        i: HTMLProps<'i', HTMLAttributes>;
        iframe: HTMLProps<'iframe', HTMLAttributes>;
        img: HTMLProps<'img', HTMLAttributes>;
        input: HTMLProps<'input', HTMLAttributes>;
        ins: HTMLProps<'ins', HTMLAttributes>;
        kbd: HTMLProps<'kbd', HTMLAttributes>;
        keygen: HTMLProps<'keygen', HTMLAttributes>;
        label: HTMLProps<'label', HTMLAttributes>;
        legend: HTMLProps<'legend', HTMLAttributes>;
        li: HTMLProps<'li', HTMLAttributes>;
        link: HTMLProps<'link', HTMLAttributes>;
        main: HTMLProps<'main', HTMLAttributes>;
        map: HTMLProps<'map', HTMLAttributes>;
        mark: HTMLProps<'mark', HTMLAttributes>;
        menu: HTMLProps<'menu', HTMLAttributes>;
        menuitem: HTMLProps<'menuitem', HTMLAttributes>;
        meta: HTMLProps<'meta', HTMLAttributes>;
        meter: HTMLProps<'meter', HTMLAttributes>;
        nav: HTMLProps<'nav', HTMLAttributes>;
        noscript: HTMLProps<'noscript', HTMLAttributes>;
        object: HTMLProps<'object', HTMLAttributes>;
        ol: HTMLProps<'ol', HTMLAttributes>;
        optgroup: HTMLProps<'optgroup', HTMLAttributes>;
        option: HTMLProps<'option', HTMLAttributes>;
        output: HTMLProps<'output', HTMLAttributes>;
        p: HTMLProps<'p', HTMLAttributes>;
        param: HTMLProps<'param', HTMLAttributes>;
        picture: HTMLProps<'picture', HTMLAttributes>;
        pre: HTMLProps<'pre', HTMLAttributes>;
        progress: HTMLProps<'progress', HTMLAttributes>;
        q: HTMLProps<'q', HTMLAttributes>;
        rp: HTMLProps<'rp', HTMLAttributes>;
        rt: HTMLProps<'rt', HTMLAttributes>;
        ruby: HTMLProps<'ruby', HTMLAttributes>;
        s: HTMLProps<'s', HTMLAttributes>;
        samp: HTMLProps<'samp', HTMLAttributes>;
        slot: HTMLProps<'slot', HTMLAttributes>;
        script: HTMLProps<'script', HTMLAttributes>;
        section: HTMLProps<'section', HTMLAttributes>;
        select: HTMLProps<'select', HTMLAttributes>;
        small: HTMLProps<'small', HTMLAttributes>;
        source: HTMLProps<'source', HTMLAttributes>;
        span: HTMLProps<'span', HTMLAttributes>;
        strong: HTMLProps<'strong', HTMLAttributes>;
        style: HTMLProps<'style', HTMLAttributes>;
        sub: HTMLProps<'sub', HTMLAttributes>;
        summary: HTMLProps<'summary', HTMLAttributes>;
        sup: HTMLProps<'sup', HTMLAttributes>;
        table: HTMLProps<'table', HTMLAttributes>;
        template: HTMLProps<'template', HTMLAttributes>;
        tbody: HTMLProps<'tbody', HTMLAttributes>;
        td: HTMLProps<'td', HTMLAttributes>;
        textarea: HTMLProps<'textarea', HTMLAttributes>;
        tfoot: HTMLProps<'tfoot', HTMLAttributes>;
        th: HTMLProps<'th', HTMLAttributes>;
        thead: HTMLProps<'thead', HTMLAttributes>;
        time: HTMLProps<'time', HTMLAttributes>;
        title: HTMLProps<'title', HTMLAttributes>;
        tr: HTMLProps<'tr', HTMLAttributes>;
        track: HTMLProps<'track', HTMLAttributes>;
        u: HTMLProps<'u', HTMLAttributes>;
        ul: HTMLProps<'ul', HTMLAttributes>;
        var: HTMLProps<'var', HTMLAttributes>;
        video: HTMLProps<'video', HTMLAttributes>;
        wbr: HTMLProps<'wbr', HTMLAttributes>;
        webview: HTMLProps<'webview', HTMLAttributes>;
        // SVG
        svg: HTMLProps<'svg', SVGAttributes>;

        animate: HTMLProps<'animate', SVGAttributes>;
        animateMotion: HTMLProps<'animateMotion', SVGAttributes>;
        animateTransform: HTMLProps<'animateTransform', SVGAttributes>;
        circle: HTMLProps<'circle', SVGAttributes>;
        clipPath: HTMLProps<'clipPath', SVGAttributes>;
        defs: HTMLProps<'defs', SVGAttributes>;
        desc: HTMLProps<'desc', SVGAttributes>;
        ellipse: HTMLProps<'ellipse', SVGAttributes>;
        feBlend: HTMLProps<'feBlend', SVGAttributes>;
        feColorMatrix: HTMLProps<'feColorMatrix', SVGAttributes>;
        feComponentTransfer: HTMLProps<'feComponentTransfer', SVGAttributes>;
        feComposite: HTMLProps<'feComposite', SVGAttributes>;
        feConvolveMatrix: HTMLProps<'feConvolveMatrix', SVGAttributes>;
        feDiffuseLighting: HTMLProps<'feDiffuseLighting', SVGAttributes>;
        feDisplacementMap: HTMLProps<'feDisplacementMap', SVGAttributes>;
        feDistantLight: HTMLProps<'feDistantLight', SVGAttributes>;
        feDropShadow: HTMLProps<'feDropShadow', SVGAttributes>;
        feFlood: HTMLProps<'feFlood', SVGAttributes>;
        feFuncA: HTMLProps<'feFuncA', SVGAttributes>;
        feFuncB: HTMLProps<'feFuncB', SVGAttributes>;
        feFuncG: HTMLProps<'feFuncG', SVGAttributes>;
        feFuncR: HTMLProps<'feFuncR', SVGAttributes>;
        feGaussianBlur: HTMLProps<'feGaussianBlur', SVGAttributes>;
        feImage: HTMLProps<'feImage', SVGAttributes>;
        feMerge: HTMLProps<'feMerge', SVGAttributes>;
        feMergeNode: HTMLProps<'feMergeNode', SVGAttributes>;
        feMorphology: HTMLProps<'feMorphology', SVGAttributes>;
        feOffset: HTMLProps<'feOffset', SVGAttributes>;
        fePointLight: HTMLProps<'fePointLight', SVGAttributes>;
        feSpecularLighting: HTMLProps<'feSpecularLighting', SVGAttributes>;
        feSpotLight: HTMLProps<'feSpotLight', SVGAttributes>;
        feTile: HTMLProps<'feTile', SVGAttributes>;
        feTurbulence: HTMLProps<'feTurbulence', SVGAttributes>;
        filter: HTMLProps<'filter', SVGAttributes>;
        foreignObject: HTMLProps<'foreignObject', SVGAttributes>;
        g: HTMLProps<'g', SVGAttributes>;
        image: HTMLProps<'image', SVGAttributes>;
        line: HTMLProps<'line', SVGAttributes>;
        linearGradient: HTMLProps<'linearGradient', SVGAttributes>;
        marker: HTMLProps<'marker', SVGAttributes>;
        mask: HTMLProps<'mask', SVGAttributes>;
        metadata: HTMLProps<'metadata', SVGAttributes>;
        mpath: HTMLProps<'mpath', SVGAttributes>;
        path: HTMLProps<'path', SVGAttributes>;
        pattern: HTMLProps<'pattern', SVGAttributes>;
        polygon: HTMLProps<'polygon', SVGAttributes>;
        polyline: HTMLProps<'polyline', SVGAttributes>;
        radialGradient: HTMLProps<'radialGradient', SVGAttributes>;
        rect: HTMLProps<'rect', SVGAttributes>;
        stop: HTMLProps<'stop', SVGAttributes>;
        switch: HTMLProps<'switch', SVGAttributes>;
        symbol: HTMLProps<'symbol', SVGAttributes>;
        text: HTMLProps<'text', SVGAttributes>;
        textPath: HTMLProps<'textPath', SVGAttributes>;
        tspan: HTMLProps<'tspan', SVGAttributes>;
        use: HTMLProps<'use', SVGAttributes>;
        view: HTMLProps<'view', SVGAttributes>;

        [name: string]: { [name: string]: any };
    }
}
// @@SVELTE_HTML_END@@

//
// We declare only what's needed to make type-checking succeed for code
// that imports from the standard `svelte/*` entry points. When the real
// `svelte` package IS installed, its declarations win because they live
// inside node_modules and are loaded first by tsgo's resolver.
//
// This file is regenerated into the cache directory on every check;
// edits here belong in svn-typecheck's source.

// @@FALLBACK_BEGIN@@
// Fallback Svelte module shims — only reach the cache when no real
// `svelte` package is reachable from the workspace's node_modules
// chain. When real svelte IS installed these shims would shadow the
// richer real types and surface false-positive TS2305 errors
// ("module has no exported member named 'X'") on user code that
// imports names we didn't enumerate, so typecheck/src/lib.rs strips
// the whole @@FALLBACK_BEGIN@@ … @@FALLBACK_END@@ block in that case.

declare module 'svelte' {
    export interface ComponentConstructorOptions<
        Props extends Record<string, any> = Record<string, any>,
    > {
        target: Element | Document | ShadowRoot;
        anchor?: Element;
        props?: Props;
        context?: Map<unknown, unknown>;
        hydrate?: boolean;
        intro?: boolean;
    }

    // Real svelte ships SvelteComponent as a CLASS (not an interface),
    // and our emit's generated default-export extends it. Declaring as
    // a class here so the fallback shim doesn't fire "Cannot extend an
    // interface" on fixtures that don't have the real svelte package
    // installed.
    export class SvelteComponent<
        Props extends Record<string, any> = Record<string, any>,
        Events extends Record<string, any> = Record<string, any>,
        Slots extends Record<string, any> = Record<string, any>,
    > {
        constructor(options: ComponentConstructorOptions<Props>);
        $set(props: Partial<Props>): void;
        $on<K extends Extract<keyof Events, string>>(
            type: K,
            callback: (e: Events[K]) => void,
        ): () => void;
        $destroy(): void;
        // Phantom fields for type inference.
        $$prop_def: Props;
        $$events_def: Events;
        $$slot_def: Slots;
        // R-Conv #19 (D-ii fix #4): real svelte's SvelteComponent
        // declares `$$bindings?: string` (svelte/types/index.d.ts:82)
        // so the post-instance bindings check (`inst.$$bindings =
        // 'NAME'`) compiles against Svelte-4 class components without
        // firing TS2339. The lax `string` type matches Svelte-4
        // semantics: every `export let` is bindable.
        $$bindings?: string;
    }

    export class SvelteComponentTyped<
        Props extends Record<string, any> = Record<string, any>,
        Events extends Record<string, any> = Record<string, any>,
        Slots extends Record<string, any> = Record<string, any>,
    > implements SvelteComponent<Props, Events, Slots>
    {
        constructor(options: ComponentConstructorOptions<Props>);
        $set(props: Partial<Props>): void;
        $on<K extends Extract<keyof Events, string>>(
            type: K,
            callback: (e: Events[K]) => void,
        ): () => void;
        $destroy(): void;
        $$prop_def: Props;
        $$events_def: Events;
        $$slot_def: Slots;
        $$bindings?: string;
    }

    // Svelte 5 `Component` type — interface form. Mirrors real
    // svelte's `Component<P, X, B>` (svelte/types/index.d.ts:140-171)
    // so `ReturnType<typeof Comp>` for a runes-mode default export
    // resolves to `Exports & {$set?, $on?}` — the user-visible
    // instance shape. Pre-fix our shim returned the metadata-bag
    // `{props, exports, bindings}` which leaked to consumer-side
    // `let inst: ReturnType<typeof X>; inst.method()` as TS2339.
    // Inference of P / X / B for the conditional-dispatch in
    // `__svn_ensure_component` works structurally: P from the call
    // sig's `props: P`, X from the call sig's return-intersection,
    // B from the `z_$$bindings?: B` field.
    interface ComponentInternals {}
    export interface Component<
        Props extends Record<string, any> = Record<string, any>,
        Exports extends Record<string, any> = Record<string, any>,
        Bindings extends keyof Props | '' = string,
    > {
        (
            this: void,
            internals: ComponentInternals,
            props: Props,
        ): {
            $set?(props: Partial<Props>): void;
            $on?(type: string, callback: (e: any) => void): () => void;
        } & Exports;
        element?: typeof HTMLElement;
        z_$$bindings?: Bindings;
    }

    // Mirrors real svelte's `Snippet`: calling one yields a branded
    // value no ordinary function returns, which is what lets
    // `{@render x()}` reject a plain function and lets a snippet be
    // told apart from other callbacks.
    const SnippetReturn: unique symbol;
    export interface Snippet<Parameters extends unknown[] = []> {
        (
            this: void,
            ...args: number extends Parameters['length'] ? never : Parameters
        ): {
            '{@render ...} must be called with a Snippet': "import type { Snippet } from 'svelte'";
        } & typeof SnippetReturn;
    }

    // Mirrors svelte's real `ComponentProps<T>` shape closely enough
    // that `satisfies Partial<ComponentProps<typeof X>>` flows the
    // declared prop shape through to arrow-function destructure
    // binding inference. `T = any` (fallback for untyped overlay
    // defaults) degrades to `any`, so satisfies is a no-op there
    // rather than firing false-positive contextual-typing errors.
    export type ComponentProps<T> =
        0 extends 1 & T ? any :
        T extends Component<infer Props, any, any> ? Props :
        T extends SvelteComponent<infer Props, any, any> ? Props :
        any;

    export function onMount(fn: () => void | (() => void)): void;
    export function onDestroy(fn: () => void): void;
    export function beforeUpdate(fn: () => void): void;
    export function afterUpdate(fn: () => void): void;
    export function tick(): Promise<void>;
    export function untrack<T>(fn: () => T): T;
    export function mount<Props extends Record<string, any>>(
        component: Component<Props>,
        options: { target: Element; props?: Props },
    ): { exports: any };
    export function unmount(component: any): Promise<void>;
    export function hydrate<Props extends Record<string, any>>(
        component: Component<Props>,
        options: { target: Element; props?: Props },
    ): { exports: any };
    export function getContext<T = unknown>(key: any): T;
    export function setContext<T>(key: any, value: T): T;
    export function hasContext(key: any): boolean;
    export function getAllContexts<T extends Map<any, any> = Map<any, any>>(): T;
    // Svelte's own dispatcher declarations.
    interface DispatchOptions {
        cancelable?: boolean;
    }
    export interface EventDispatcher<EventMap extends Record<string, any>> {
        <Type extends keyof EventMap>(
            ...args: null extends EventMap[Type]
                ? [type: Type, parameter?: EventMap[Type] | null | undefined, options?: DispatchOptions]
                : undefined extends EventMap[Type]
                  ? [type: Type, parameter?: EventMap[Type] | null | undefined, options?: DispatchOptions]
                  : [type: Type, parameter: EventMap[Type], options?: DispatchOptions]
        ): boolean;
    }
    export function createEventDispatcher<
        EventMap extends Record<string, any> = any,
    >(): EventDispatcher<EventMap>;
}

declare module 'svelte/store' {
    export interface Subscriber<T> {
        (value: T): void;
    }
    export interface Unsubscriber {
        (): void;
    }
    export interface Updater<T> {
        (value: T): T;
    }
    export interface Readable<T> {
        subscribe(run: Subscriber<T>, invalidate?: () => void): Unsubscriber;
    }
    export interface Writable<T> extends Readable<T> {
        set(this: void, value: T): void;
        update(this: void, updater: Updater<T>): void;
    }

    export type StartStopNotifier<T> = (
        set: (value: T) => void,
        update: (fn: Updater<T>) => void,
    ) => void | (() => void);

    export function readable<T>(value?: T, start?: StartStopNotifier<T>): Readable<T>;
    export function writable<T>(value?: T, start?: StartStopNotifier<T>): Writable<T>;
    export function derived<S extends Readable<unknown> | Array<Readable<unknown>>, T>(
        stores: S,
        fn: (values: any, set?: (value: T) => void) => T | void,
        initial_value?: T,
    ): Readable<T>;
    export function get<T>(store: Readable<T>): T;
    export function readonly<T>(store: Writable<T>): Readable<T>;
}

declare module 'svelte/transition' {
    export interface TransitionConfig {
        delay?: number;
        duration?: number;
        easing?: (t: number) => number;
        css?: (t: number, u: number) => string;
        tick?: (t: number, u: number) => void;
    }
    export type TransitionFn<P = any> = (
        node: Element,
        params?: P,
        options?: { direction?: 'in' | 'out' | 'both' },
    ) => TransitionConfig | (() => TransitionConfig);

    export const fade: TransitionFn<{ delay?: number; duration?: number; easing?: (t: number) => number }>;
    export const blur: TransitionFn<any>;
    export const fly: TransitionFn<any>;
    export const slide: TransitionFn<any>;
    export const scale: TransitionFn<any>;
    // `draw` is path-only — its `getTotalLength()` use limits the
    // node parameter to SVGGeometryElement-shaped DOM. Mirrors real
    // svelte/transition's `draw` signature.
    export const draw: (
        node: SVGElement & { getTotalLength(): number },
        params?: any,
        options?: { direction?: 'in' | 'out' | 'both' },
    ) => TransitionConfig | (() => TransitionConfig);
    export const crossfade: (params?: any) => [TransitionFn<any>, TransitionFn<any>];
}

declare module 'svelte/animate' {
    export interface AnimationConfig {
        delay?: number;
        duration?: number;
        easing?: (t: number) => number;
        css?: (t: number, u: number) => string;
        tick?: (t: number, u: number) => void;
    }
    export const flip: (
        node: Element,
        from: { from: DOMRect; to: DOMRect },
        params?: { delay?: number; duration?: number | ((len: number) => number); easing?: (t: number) => number },
    ) => AnimationConfig;
}

declare module 'svelte/easing' {
    export type EasingFunction = (t: number) => number;
    export const linear: EasingFunction;
    export const backIn: EasingFunction;
    export const backOut: EasingFunction;
    export const backInOut: EasingFunction;
    export const bounceIn: EasingFunction;
    export const bounceOut: EasingFunction;
    export const bounceInOut: EasingFunction;
    export const circIn: EasingFunction;
    export const circOut: EasingFunction;
    export const circInOut: EasingFunction;
    export const cubicIn: EasingFunction;
    export const cubicOut: EasingFunction;
    export const cubicInOut: EasingFunction;
    export const elasticIn: EasingFunction;
    export const elasticOut: EasingFunction;
    export const elasticInOut: EasingFunction;
    export const expoIn: EasingFunction;
    export const expoOut: EasingFunction;
    export const expoInOut: EasingFunction;
    export const quadIn: EasingFunction;
    export const quadOut: EasingFunction;
    export const quadInOut: EasingFunction;
    export const quartIn: EasingFunction;
    export const quartOut: EasingFunction;
    export const quartInOut: EasingFunction;
    export const quintIn: EasingFunction;
    export const quintOut: EasingFunction;
    export const quintInOut: EasingFunction;
    export const sineIn: EasingFunction;
    export const sineOut: EasingFunction;
    export const sineInOut: EasingFunction;
}

declare module 'svelte/motion' {
    import type { Readable } from 'svelte/store';
    export interface Spring<T> extends Readable<T> {
        set(value: T, opts?: { hard?: boolean; soft?: boolean | number }): Promise<void>;
        update(fn: (value: T, target: T) => T, opts?: { hard?: boolean; soft?: boolean | number }): Promise<void>;
        stiffness: number;
        damping: number;
        precision: number;
    }
    export interface Tweened<T> extends Readable<T> {
        set(value: T, opts?: { delay?: number; duration?: number; easing?: (t: number) => number }): Promise<void>;
        update(fn: (value: T, target: T) => T, opts?: any): Promise<void>;
    }
    export function spring<T>(value?: T, opts?: any): Spring<T>;
    export function tweened<T>(value?: T, opts?: any): Tweened<T>;
}

declare module 'svelte/action' {
    export interface ActionReturn<P = any, A = any> {
        update?: (parameter: P) => void;
        destroy?: () => void;
        $$_attributes?: A;
    }
    export interface Action<E extends Element = Element, P = any, A = any> {
        (node: E, parameter?: P): void | ActionReturn<P, A>;
    }
}

declare module 'svelte/legacy' {
    export function createBubbler(): any;
    export function nonpassive<T extends Event>(handler: (event: T) => void): (event: T) => void;
    export function passive<T extends Event>(handler: (event: T) => void): (event: T) => void;
    export function once<T extends Event>(handler: (event: T) => void): (event: T) => void;
    export function self<T extends Event>(handler: (event: T) => void): (event: T) => void;
    export function trusted<T extends Event>(handler: (event: T) => void): (event: T) => void;
    export function preventDefault<T extends Event>(handler: (event: T) => void): (event: T) => void;
    export function stopPropagation<T extends Event>(handler: (event: T) => void): (event: T) => void;
    export function stopImmediatePropagation<T extends Event>(handler: (event: T) => void): (event: T) => void;
}

declare module 'svelte/elements' {
    // Closed `HTMLAttributes` shape: standard HTML attrs plus index
    // signatures for `data-*` / `aria-*` and Svelte directive prefixes
    // (`class:*` / `style:*` / `transition:*` /
    // `in:*` / `out:*` / `animate:*` / `use:*`). Our overlay emits
    // directives as object-literal keys (e.g. `{ "on:click": fn }`),
    // so the directive prefixes need explicit allowance to avoid 2353
    // on legitimate sites. Unknown attributes (no prefix match, no
    // declared property) fire 2353 — this is what unblocks the
    // upstream LS `element-attributes` fixture.
    //
    // Real Svelte's `svelte/elements.HTMLAttributes` enumerates per-
    // event handler types with strict event signatures
    // (`'on:click'?: MouseEventHandler<…>`). Our fallback uses a
    // wildcard `[name: \`on:${string}\`]: any` so we don't regress
    // workspaces that rely on the directive being permissive without
    // a real svelte install. Trade: `<div on:wat>` won't fire 2353
    // here (precise event-name parity needs a vendored svelte stub
    // with full `HTMLElementEventMap` integration; not in scope of
    // this round).
    /** A played / buffered / seekable range of a media element. */
    export interface SvelteMediaTimeRange {
        start: number;
        end: number;
    }
    export interface HTMLAttributes<T extends EventTarget = HTMLElement> {
        // Global HTML attributes
        accesskey?: any;
        autocapitalize?: any;
        autofocus?: any;
        class?: any;
        contenteditable?: any;
        contextmenu?: any;
        dir?: any;
        draggable?: any;
        enterkeyhint?: any;
        hidden?: any;
        id?: any;
        inert?: any;
        inputmode?: any;
        is?: any;
        itemid?: any;
        itemprop?: any;
        itemref?: any;
        itemscope?: any;
        itemtype?: any;
        lang?: any;
        nonce?: any;
        part?: any;
        popover?: any;
        role?: any;
        slot?: any;
        spellcheck?: any;
        style?: any;
        tabindex?: any;
        title?: any;
        translate?: any;
        // Common form/media element attributes — kept in the base for
        // permissiveness across input/button/form/img/source/etc. Real
        // Svelte ships per-element subtypes (`HTMLInputAttributes`,
        // etc.) that define these on specific elements; the fallback
        // collapses them into the base shape so `<input type=…>` /
        // `<button type=…>` / `<a href=…>` etc. type-check without
        // per-element narrowing.
        accept?: any;
        action?: any;
        allow?: any;
        alt?: any;
        async?: any;
        autocomplete?: any;
        autoplay?: any;
        capture?: any;
        charset?: any;
        checked?: any;
        cite?: any;
        cols?: any;
        colspan?: any;
        content?: any;
        controls?: any;
        coords?: any;
        crossorigin?: any;
        data?: any;
        datetime?: any;
        decoding?: any;
        default?: any;
        defer?: any;
        disabled?: any;
        download?: any;
        encoding?: any;
        enctype?: any;
        for?: any;
        form?: any;
        formaction?: any;
        formenctype?: any;
        formmethod?: any;
        formnovalidate?: any;
        formtarget?: any;
        headers?: any;
        height?: any;
        high?: any;
        href?: any;
        hreflang?: any;
        httpEquiv?: any;
        icon?: any;
        kind?: any;
        label?: any;
        list?: any;
        loading?: any;
        loop?: any;
        low?: any;
        manifest?: any;
        max?: any;
        maxlength?: any;
        media?: any;
        method?: any;
        min?: any;
        minlength?: any;
        multiple?: any;
        muted?: any;
        name?: any;
        novalidate?: any;
        open?: any;
        optimum?: any;
        pattern?: any;
        ping?: any;
        placeholder?: any;
        playsinline?: any;
        poster?: any;
        preload?: any;
        readonly?: any;
        referrerpolicy?: any;
        rel?: any;
        required?: any;
        reversed?: any;
        rows?: any;
        rowspan?: any;
        sandbox?: any;
        scope?: any;
        selected?: any;
        shape?: any;
        size?: any;
        sizes?: any;
        span?: any;
        src?: any;
        srcdoc?: any;
        srclang?: any;
        srcset?: any;
        start?: any;
        step?: any;
        summary?: any;
        target?: any;
        type?: any;
        usemap?: any;
        value?: any;
        width?: any;
        wrap?: any;
        // Standard prefixed attribute index signatures
        [name: `data-${string}`]: any;
        [name: `aria-${string}`]: any;
        // Per-event entries — mirrors real svelte's
        // `svelte/elements.d.ts:91-465` byte-for-byte. Both forms
        // ship: `'on:NAME'?` (Svelte 4 directive) and `onNAME?` /
        // `onNAMEcapture?` (Svelte 5 native attr). Replacing the
        // earlier `[name: `on${string}`]: any` wildcard fires 2353
        // on unknown event names and 2339 on bad event-shape uses
        // (e.g. `on:click={e => e.asd}` — `e` narrows to MouseEvent).
        // Without this, both diagnostics fall through to the
        // permissive wildcard. `bind:` keys are likewise enumerated
        // (below). The other directive prefixes (`class:`, `style:`,
        // `transition:`, `in:`, `out:`, `animate:`, `use:`) remain
        // wildcard since the overlay generates one key per directive
        // site and we don't pretend to validate action signatures here.
        // Clipboard Events
        'on:copy'?: ClipboardEventHandler<T> | undefined | null;
        oncopy?: ClipboardEventHandler<T> | undefined | null;
        oncopycapture?: ClipboardEventHandler<T> | undefined | null;
        'on:cut'?: ClipboardEventHandler<T> | undefined | null;
        oncut?: ClipboardEventHandler<T> | undefined | null;
        oncutcapture?: ClipboardEventHandler<T> | undefined | null;
        'on:paste'?: ClipboardEventHandler<T> | undefined | null;
        onpaste?: ClipboardEventHandler<T> | undefined | null;
        onpastecapture?: ClipboardEventHandler<T> | undefined | null;
        // Composition Events
        'on:compositionend'?: CompositionEventHandler<T> | undefined | null;
        oncompositionend?: CompositionEventHandler<T> | undefined | null;
        oncompositionendcapture?: CompositionEventHandler<T> | undefined | null;
        'on:compositionstart'?: CompositionEventHandler<T> | undefined | null;
        oncompositionstart?: CompositionEventHandler<T> | undefined | null;
        oncompositionstartcapture?: CompositionEventHandler<T> | undefined | null;
        'on:compositionupdate'?: CompositionEventHandler<T> | undefined | null;
        oncompositionupdate?: CompositionEventHandler<T> | undefined | null;
        oncompositionupdatecapture?: CompositionEventHandler<T> | undefined | null;
        // Focus Events
        'on:focus'?: FocusEventHandler<T> | undefined | null;
        onfocus?: FocusEventHandler<T> | undefined | null;
        onfocuscapture?: FocusEventHandler<T> | undefined | null;
        'on:focusin'?: FocusEventHandler<T> | undefined | null;
        onfocusin?: FocusEventHandler<T> | undefined | null;
        onfocusincapture?: FocusEventHandler<T> | undefined | null;
        'on:focusout'?: FocusEventHandler<T> | undefined | null;
        onfocusout?: FocusEventHandler<T> | undefined | null;
        onfocusoutcapture?: FocusEventHandler<T> | undefined | null;
        'on:blur'?: FocusEventHandler<T> | undefined | null;
        onblur?: FocusEventHandler<T> | undefined | null;
        onblurcapture?: FocusEventHandler<T> | undefined | null;
        // Form Events
        'on:change'?: FormEventHandler<T> | undefined | null;
        onchange?: FormEventHandler<T> | undefined | null;
        onchangecapture?: FormEventHandler<T> | undefined | null;
        'on:beforeinput'?: EventHandler<InputEvent, T> | undefined | null;
        onbeforeinput?: EventHandler<InputEvent, T> | undefined | null;
        onbeforeinputcapture?: EventHandler<InputEvent, T> | undefined | null;
        'on:input'?: FormEventHandler<T> | undefined | null;
        oninput?: FormEventHandler<T> | undefined | null;
        oninputcapture?: FormEventHandler<T> | undefined | null;
        'on:reset'?: FormEventHandler<T> | undefined | null;
        onreset?: FormEventHandler<T> | undefined | null;
        onresetcapture?: FormEventHandler<T> | undefined | null;
        'on:submit'?: EventHandler<SubmitEvent, T> | undefined | null;
        onsubmit?: EventHandler<SubmitEvent, T> | undefined | null;
        onsubmitcapture?: EventHandler<SubmitEvent, T> | undefined | null;
        'on:invalid'?: EventHandler<Event, T> | undefined | null;
        oninvalid?: EventHandler<Event, T> | undefined | null;
        oninvalidcapture?: EventHandler<Event, T> | undefined | null;
        'on:formdata'?: EventHandler<FormDataEvent, T> | undefined | null;
        onformdata?: EventHandler<FormDataEvent, T> | undefined | null;
        onformdatacapture?: EventHandler<FormDataEvent, T> | undefined | null;
        // Image Events
        'on:load'?: EventHandler | undefined | null;
        onload?: EventHandler | undefined | null;
        onloadcapture?: EventHandler | undefined | null;
        'on:error'?: EventHandler | undefined | null;
        onerror?: EventHandler | undefined | null;
        onerrorcapture?: EventHandler | undefined | null;
        // Popover Events
        'on:beforetoggle'?: ToggleEventHandler<T> | undefined | null;
        onbeforetoggle?: ToggleEventHandler<T> | undefined | null;
        onbeforetogglecapture?: ToggleEventHandler<T> | undefined | null;
        'on:toggle'?: ToggleEventHandler<T> | undefined | null;
        ontoggle?: ToggleEventHandler<T> | undefined | null;
        ontogglecapture?: ToggleEventHandler<T> | undefined | null;
        // Content visibility Events
        'on:contentvisibilityautostatechange'?: ContentVisibilityAutoStateChangeEventHandler<T> | undefined | null;
        oncontentvisibilityautostatechange?: ContentVisibilityAutoStateChangeEventHandler<T> | undefined | null;
        oncontentvisibilityautostatechangecapture?: ContentVisibilityAutoStateChangeEventHandler<T> | undefined | null;
        // Keyboard Events
        'on:keydown'?: KeyboardEventHandler<T> | undefined | null;
        onkeydown?: KeyboardEventHandler<T> | undefined | null;
        onkeydowncapture?: KeyboardEventHandler<T> | undefined | null;
        'on:keypress'?: KeyboardEventHandler<T> | undefined | null;
        onkeypress?: KeyboardEventHandler<T> | undefined | null;
        onkeypresscapture?: KeyboardEventHandler<T> | undefined | null;
        'on:keyup'?: KeyboardEventHandler<T> | undefined | null;
        onkeyup?: KeyboardEventHandler<T> | undefined | null;
        onkeyupcapture?: KeyboardEventHandler<T> | undefined | null;
        // Media Events
        'on:abort'?: EventHandler<Event, T> | undefined | null;
        onabort?: EventHandler<Event, T> | undefined | null;
        onabortcapture?: EventHandler<Event, T> | undefined | null;
        'on:canplay'?: EventHandler<Event, T> | undefined | null;
        oncanplay?: EventHandler<Event, T> | undefined | null;
        oncanplaycapture?: EventHandler<Event, T> | undefined | null;
        'on:canplaythrough'?: EventHandler<Event, T> | undefined | null;
        oncanplaythrough?: EventHandler<Event, T> | undefined | null;
        oncanplaythroughcapture?: EventHandler<Event, T> | undefined | null;
        'on:cuechange'?: EventHandler<Event, T> | undefined | null;
        oncuechange?: EventHandler<Event, T> | undefined | null;
        oncuechangecapture?: EventHandler<Event, T> | undefined | null;
        'on:durationchange'?: EventHandler<Event, T> | undefined | null;
        ondurationchange?: EventHandler<Event, T> | undefined | null;
        ondurationchangecapture?: EventHandler<Event, T> | undefined | null;
        'on:emptied'?: EventHandler<Event, T> | undefined | null;
        onemptied?: EventHandler<Event, T> | undefined | null;
        onemptiedcapture?: EventHandler<Event, T> | undefined | null;
        'on:encrypted'?: EventHandler<Event, T> | undefined | null;
        onencrypted?: EventHandler<Event, T> | undefined | null;
        onencryptedcapture?: EventHandler<Event, T> | undefined | null;
        'on:ended'?: EventHandler<Event, T> | undefined | null;
        onended?: EventHandler<Event, T> | undefined | null;
        onendedcapture?: EventHandler<Event, T> | undefined | null;
        'on:loadeddata'?: EventHandler<Event, T> | undefined | null;
        onloadeddata?: EventHandler<Event, T> | undefined | null;
        onloadeddatacapture?: EventHandler<Event, T> | undefined | null;
        'on:loadedmetadata'?: EventHandler<Event, T> | undefined | null;
        onloadedmetadata?: EventHandler<Event, T> | undefined | null;
        onloadedmetadatacapture?: EventHandler<Event, T> | undefined | null;
        'on:loadstart'?: EventHandler<Event, T> | undefined | null;
        onloadstart?: EventHandler<Event, T> | undefined | null;
        onloadstartcapture?: EventHandler<Event, T> | undefined | null;
        'on:pause'?: EventHandler<Event, T> | undefined | null;
        onpause?: EventHandler<Event, T> | undefined | null;
        onpausecapture?: EventHandler<Event, T> | undefined | null;
        'on:play'?: EventHandler<Event, T> | undefined | null;
        onplay?: EventHandler<Event, T> | undefined | null;
        onplaycapture?: EventHandler<Event, T> | undefined | null;
        'on:playing'?: EventHandler<Event, T> | undefined | null;
        onplaying?: EventHandler<Event, T> | undefined | null;
        onplayingcapture?: EventHandler<Event, T> | undefined | null;
        'on:progress'?: EventHandler<Event, T> | undefined | null;
        onprogress?: EventHandler<Event, T> | undefined | null;
        onprogresscapture?: EventHandler<Event, T> | undefined | null;
        'on:ratechange'?: EventHandler<Event, T> | undefined | null;
        onratechange?: EventHandler<Event, T> | undefined | null;
        onratechangecapture?: EventHandler<Event, T> | undefined | null;
        'on:seeked'?: EventHandler<Event, T> | undefined | null;
        onseeked?: EventHandler<Event, T> | undefined | null;
        onseekedcapture?: EventHandler<Event, T> | undefined | null;
        'on:seeking'?: EventHandler<Event, T> | undefined | null;
        onseeking?: EventHandler<Event, T> | undefined | null;
        onseekingcapture?: EventHandler<Event, T> | undefined | null;
        'on:stalled'?: EventHandler<Event, T> | undefined | null;
        onstalled?: EventHandler<Event, T> | undefined | null;
        onstalledcapture?: EventHandler<Event, T> | undefined | null;
        'on:suspend'?: EventHandler<Event, T> | undefined | null;
        onsuspend?: EventHandler<Event, T> | undefined | null;
        onsuspendcapture?: EventHandler<Event, T> | undefined | null;
        'on:timeupdate'?: EventHandler<Event, T> | undefined | null;
        ontimeupdate?: EventHandler<Event, T> | undefined | null;
        ontimeupdatecapture?: EventHandler<Event, T> | undefined | null;
        'on:volumechange'?: EventHandler<Event, T> | undefined | null;
        onvolumechange?: EventHandler<Event, T> | undefined | null;
        onvolumechangecapture?: EventHandler<Event, T> | undefined | null;
        'on:waiting'?: EventHandler<Event, T> | undefined | null;
        onwaiting?: EventHandler<Event, T> | undefined | null;
        onwaitingcapture?: EventHandler<Event, T> | undefined | null;
        // MouseEvents
        'on:auxclick'?: MouseEventHandler<T> | undefined | null;
        onauxclick?: MouseEventHandler<T> | undefined | null;
        onauxclickcapture?: MouseEventHandler<T> | undefined | null;
        'on:click'?: MouseEventHandler<T> | undefined | null;
        onclick?: MouseEventHandler<T> | undefined | null;
        onclickcapture?: MouseEventHandler<T> | undefined | null;
        'on:contextmenu'?: MouseEventHandler<T> | undefined | null;
        oncontextmenu?: MouseEventHandler<T> | undefined | null;
        oncontextmenucapture?: MouseEventHandler<T> | undefined | null;
        'on:dblclick'?: MouseEventHandler<T> | undefined | null;
        ondblclick?: MouseEventHandler<T> | undefined | null;
        ondblclickcapture?: MouseEventHandler<T> | undefined | null;
        'on:drag'?: DragEventHandler<T> | undefined | null;
        ondrag?: DragEventHandler<T> | undefined | null;
        ondragcapture?: DragEventHandler<T> | undefined | null;
        'on:dragend'?: DragEventHandler<T> | undefined | null;
        ondragend?: DragEventHandler<T> | undefined | null;
        ondragendcapture?: DragEventHandler<T> | undefined | null;
        'on:dragenter'?: DragEventHandler<T> | undefined | null;
        ondragenter?: DragEventHandler<T> | undefined | null;
        ondragentercapture?: DragEventHandler<T> | undefined | null;
        'on:dragexit'?: DragEventHandler<T> | undefined | null;
        ondragexit?: DragEventHandler<T> | undefined | null;
        ondragexitcapture?: DragEventHandler<T> | undefined | null;
        'on:dragleave'?: DragEventHandler<T> | undefined | null;
        ondragleave?: DragEventHandler<T> | undefined | null;
        ondragleavecapture?: DragEventHandler<T> | undefined | null;
        'on:dragover'?: DragEventHandler<T> | undefined | null;
        ondragover?: DragEventHandler<T> | undefined | null;
        ondragovercapture?: DragEventHandler<T> | undefined | null;
        'on:dragstart'?: DragEventHandler<T> | undefined | null;
        ondragstart?: DragEventHandler<T> | undefined | null;
        ondragstartcapture?: DragEventHandler<T> | undefined | null;
        'on:drop'?: DragEventHandler<T> | undefined | null;
        ondrop?: DragEventHandler<T> | undefined | null;
        ondropcapture?: DragEventHandler<T> | undefined | null;
        'on:mousedown'?: MouseEventHandler<T> | undefined | null;
        onmousedown?: MouseEventHandler<T> | undefined | null;
        onmousedowncapture?: MouseEventHandler<T> | undefined | null;
        'on:mouseenter'?: MouseEventHandler<T> | undefined | null;
        onmouseenter?: MouseEventHandler<T> | undefined | null;
        'on:mouseleave'?: MouseEventHandler<T> | undefined | null;
        onmouseleave?: MouseEventHandler<T> | undefined | null;
        'on:mousemove'?: MouseEventHandler<T> | undefined | null;
        onmousemove?: MouseEventHandler<T> | undefined | null;
        onmousemovecapture?: MouseEventHandler<T> | undefined | null;
        'on:mouseout'?: MouseEventHandler<T> | undefined | null;
        onmouseout?: MouseEventHandler<T> | undefined | null;
        onmouseoutcapture?: MouseEventHandler<T> | undefined | null;
        'on:mouseover'?: MouseEventHandler<T> | undefined | null;
        onmouseover?: MouseEventHandler<T> | undefined | null;
        onmouseovercapture?: MouseEventHandler<T> | undefined | null;
        'on:mouseup'?: MouseEventHandler<T> | undefined | null;
        onmouseup?: MouseEventHandler<T> | undefined | null;
        onmouseupcapture?: MouseEventHandler<T> | undefined | null;
        // Selection Events
        'on:select'?: EventHandler<Event, T> | undefined | null;
        onselect?: EventHandler<Event, T> | undefined | null;
        onselectcapture?: EventHandler<Event, T> | undefined | null;
        'on:selectionchange'?: EventHandler<Event, T> | undefined | null;
        onselectionchange?: EventHandler<Event, T> | undefined | null;
        onselectionchangecapture?: EventHandler<Event, T> | undefined | null;
        'on:selectstart'?: EventHandler<Event, T> | undefined | null;
        onselectstart?: EventHandler<Event, T> | undefined | null;
        onselectstartcapture?: EventHandler<Event, T> | undefined | null;
        // Touch Events
        'on:touchcancel'?: TouchEventHandler<T> | undefined | null;
        ontouchcancel?: TouchEventHandler<T> | undefined | null;
        ontouchcancelcapture?: TouchEventHandler<T> | undefined | null;
        'on:touchend'?: TouchEventHandler<T> | undefined | null;
        ontouchend?: TouchEventHandler<T> | undefined | null;
        ontouchendcapture?: TouchEventHandler<T> | undefined | null;
        'on:touchmove'?: TouchEventHandler<T> | undefined | null;
        ontouchmove?: TouchEventHandler<T> | undefined | null;
        ontouchmovecapture?: TouchEventHandler<T> | undefined | null;
        'on:touchstart'?: TouchEventHandler<T> | undefined | null;
        ontouchstart?: TouchEventHandler<T> | undefined | null;
        ontouchstartcapture?: TouchEventHandler<T> | undefined | null;
        // Pointer Events
        'on:gotpointercapture'?: PointerEventHandler<T> | undefined | null;
        ongotpointercapture?: PointerEventHandler<T> | undefined | null;
        ongotpointercapturecapture?: PointerEventHandler<T> | undefined | null;
        'on:pointercancel'?: PointerEventHandler<T> | undefined | null;
        onpointercancel?: PointerEventHandler<T> | undefined | null;
        onpointercancelcapture?: PointerEventHandler<T> | undefined | null;
        'on:pointerdown'?: PointerEventHandler<T> | undefined | null;
        onpointerdown?: PointerEventHandler<T> | undefined | null;
        onpointerdowncapture?: PointerEventHandler<T> | undefined | null;
        'on:pointerenter'?: PointerEventHandler<T> | undefined | null;
        onpointerenter?: PointerEventHandler<T> | undefined | null;
        onpointerentercapture?: PointerEventHandler<T> | undefined | null;
        'on:pointerleave'?: PointerEventHandler<T> | undefined | null;
        onpointerleave?: PointerEventHandler<T> | undefined | null;
        onpointerleavecapture?: PointerEventHandler<T> | undefined | null;
        'on:pointermove'?: PointerEventHandler<T> | undefined | null;
        onpointermove?: PointerEventHandler<T> | undefined | null;
        onpointermovecapture?: PointerEventHandler<T> | undefined | null;
        'on:pointerout'?: PointerEventHandler<T> | undefined | null;
        onpointerout?: PointerEventHandler<T> | undefined | null;
        onpointeroutcapture?: PointerEventHandler<T> | undefined | null;
        'on:pointerover'?: PointerEventHandler<T> | undefined | null;
        onpointerover?: PointerEventHandler<T> | undefined | null;
        onpointerovercapture?: PointerEventHandler<T> | undefined | null;
        'on:pointerup'?: PointerEventHandler<T> | undefined | null;
        onpointerup?: PointerEventHandler<T> | undefined | null;
        onpointerupcapture?: PointerEventHandler<T> | undefined | null;
        'on:lostpointercapture'?: PointerEventHandler<T> | undefined | null;
        onlostpointercapture?: PointerEventHandler<T> | undefined | null;
        onlostpointercapturecapture?: PointerEventHandler<T> | undefined | null;
        // Gamepad Events
        'on:gamepadconnected'?: GamepadEventHandler<T> | undefined | null;
        ongamepadconnected?: GamepadEventHandler<T> | undefined | null;
        'on:gamepaddisconnected'?: GamepadEventHandler<T> | undefined | null;
        ongamepaddisconnected?: GamepadEventHandler<T> | undefined | null;
        // UI Events
        'on:scroll'?: UIEventHandler<T> | undefined | null;
        onscroll?: UIEventHandler<T> | undefined | null;
        onscrollcapture?: UIEventHandler<T> | undefined | null;
        'on:scrollend'?: UIEventHandler<T> | undefined | null;
        onscrollend?: UIEventHandler<T> | undefined | null;
        onscrollendcapture?: UIEventHandler<T> | undefined | null;
        'on:resize'?: UIEventHandler<T> | undefined | null;
        onresize?: UIEventHandler<T> | undefined | null;
        onresizecapture?: UIEventHandler<T> | undefined | null;
        // Wheel Events
        'on:wheel'?: WheelEventHandler<T> | undefined | null;
        onwheel?: WheelEventHandler<T> | undefined | null;
        onwheelcapture?: WheelEventHandler<T> | undefined | null;
        // Animation Events
        'on:animationstart'?: AnimationEventHandler<T> | undefined | null;
        onanimationstart?: AnimationEventHandler<T> | undefined | null;
        onanimationstartcapture?: AnimationEventHandler<T> | undefined | null;
        'on:animationend'?: AnimationEventHandler<T> | undefined | null;
        onanimationend?: AnimationEventHandler<T> | undefined | null;
        onanimationendcapture?: AnimationEventHandler<T> | undefined | null;
        'on:animationiteration'?: AnimationEventHandler<T> | undefined | null;
        onanimationiteration?: AnimationEventHandler<T> | undefined | null;
        onanimationiterationcapture?: AnimationEventHandler<T> | undefined | null;
        // Transition Events
        'on:transitionstart'?: TransitionEventHandler<T> | undefined | null;
        ontransitionstart?: TransitionEventHandler<T> | undefined | null;
        ontransitionstartcapture?: TransitionEventHandler<T> | undefined | null;
        'on:transitionrun'?: TransitionEventHandler<T> | undefined | null;
        ontransitionrun?: TransitionEventHandler<T> | undefined | null;
        ontransitionruncapture?: TransitionEventHandler<T> | undefined | null;
        'on:transitionend'?: TransitionEventHandler<T> | undefined | null;
        ontransitionend?: TransitionEventHandler<T> | undefined | null;
        ontransitionendcapture?: TransitionEventHandler<T> | undefined | null;
        'on:transitioncancel'?: TransitionEventHandler<T> | undefined | null;
        ontransitioncancel?: TransitionEventHandler<T> | undefined | null;
        ontransitioncancelcapture?: TransitionEventHandler<T> | undefined | null;
        // Svelte Transition Events
        'on:outrostart'?: EventHandler<CustomEvent<null>, T> | undefined | null;
        onoutrostart?: EventHandler<CustomEvent<null>, T> | undefined | null;
        onoutrostartcapture?: EventHandler<CustomEvent<null>, T> | undefined | null;
        'on:outroend'?: EventHandler<CustomEvent<null>, T> | undefined | null;
        onoutroend?: EventHandler<CustomEvent<null>, T> | undefined | null;
        onoutroendcapture?: EventHandler<CustomEvent<null>, T> | undefined | null;
        'on:introstart'?: EventHandler<CustomEvent<null>, T> | undefined | null;
        onintrostart?: EventHandler<CustomEvent<null>, T> | undefined | null;
        onintrostartcapture?: EventHandler<CustomEvent<null>, T> | undefined | null;
        'on:introend'?: EventHandler<CustomEvent<null>, T> | undefined | null;
        onintroend?: EventHandler<CustomEvent<null>, T> | undefined | null;
        onintroendcapture?: EventHandler<CustomEvent<null>, T> | undefined | null;
        // Message Events
        'on:message'?: MessageEventHandler<T> | undefined | null;
        onmessage?: MessageEventHandler<T> | undefined | null;
        onmessagecapture?: MessageEventHandler<T> | undefined | null;
        'on:messageerror'?: MessageEventHandler<T> | undefined | null;
        onmessageerror?: MessageEventHandler<T> | undefined | null;
        onmessageerrorcapture?: MessageEventHandler<T> | undefined | null;
        // Document Events
        'on:visibilitychange'?: EventHandler<Event, T> | undefined | null;
        onvisibilitychange?: EventHandler<Event, T> | undefined | null;
        onvisibilitychangecapture?: EventHandler<Event, T> | undefined | null;
        // Global Events
        'on:beforematch'?: EventHandler<Event, T> | undefined | null;
        onbeforematch?: EventHandler<Event, T> | undefined | null;
        onbeforematchcapture?: EventHandler<Event, T> | undefined | null;
        'on:cancel'?: EventHandler<Event, T> | undefined | null;
        oncancel?: EventHandler<Event, T> | undefined | null;
        oncancelcapture?: EventHandler<Event, T> | undefined | null;
        'on:close'?: EventHandler<Event, T> | undefined | null;
        onclose?: EventHandler<Event, T> | undefined | null;
        onclosecapture?: EventHandler<Event, T> | undefined | null;
        'on:fullscreenchange'?: EventHandler<Event, T> | undefined | null;
        onfullscreenchange?: EventHandler<Event, T> | undefined | null;
        onfullscreenchangecapture?: EventHandler<Event, T> | undefined | null;
        'on:fullscreenerror'?: EventHandler<Event, T> | undefined | null;
        onfullscreenerror?: EventHandler<Event, T> | undefined | null;
        onfullscreenerrorcapture?: EventHandler<Event, T> | undefined | null;
        // Every `bind:` key real svelte declares (across all of its
        // per-element interfaces), collapsed onto this one interface
        // with the types it gives them. A name outside this list fires
        // 2353 exactly as it does against the real types.
        readonly 'bind:contentRect'?: DOMRectReadOnly | undefined | null;
        readonly 'bind:contentBoxSize'?: Array<ResizeObserverSize> | undefined | null;
        readonly 'bind:borderBoxSize'?: Array<ResizeObserverSize> | undefined | null;
        readonly 'bind:devicePixelContentBoxSize'?: Array<ResizeObserverSize> | undefined | null;
        readonly 'bind:clientWidth'?: number | undefined | null;
        readonly 'bind:clientHeight'?: number | undefined | null;
        'bind:innerHTML'?: string | undefined | null;
        'bind:textContent'?: string | undefined | null;
        'bind:innerText'?: string | undefined | null;
        readonly 'bind:focused'?: boolean | undefined | null;
        readonly 'bind:offsetWidth'?: number | undefined | null;
        readonly 'bind:offsetHeight'?: number | undefined | null;
        'bind:open'?: boolean | undefined | null;
        readonly 'bind:naturalWidth'?: number | undefined | null;
        readonly 'bind:naturalHeight'?: number | undefined | null;
        'bind:checked'?: boolean | undefined | null;
        'bind:value'?: any;
        'bind:group'?: any | undefined | null;
        'bind:files'?: FileList | undefined | null;
        'bind:indeterminate'?: boolean | undefined | null;
        readonly 'bind:readyState'?: 0 | 1 | 2 | 3 | 4 | undefined | null;
        readonly 'bind:duration'?: number | undefined | null;
        readonly 'bind:buffered'?: SvelteMediaTimeRange[] | undefined | null;
        readonly 'bind:played'?: SvelteMediaTimeRange[] | undefined | null;
        readonly 'bind:seekable'?: SvelteMediaTimeRange[] | undefined | null;
        readonly 'bind:seeking'?: boolean | undefined | null;
        readonly 'bind:ended'?: boolean | undefined | null;
        'bind:muted'?: boolean | undefined | null;
        'bind:volume'?: number | undefined | null;
        'bind:currentTime'?: number | undefined | null;
        'bind:playbackRate'?: number | undefined | null;
        'bind:paused'?: boolean | undefined | null;
        readonly 'bind:videoWidth'?: number | undefined | null;
        readonly 'bind:videoHeight'?: number | undefined | null;
        readonly 'bind:activeElement'?: Document['activeElement'] | undefined | null;
        readonly 'bind:fullscreenElement'?: Document['fullscreenElement'] | undefined | null;
        readonly 'bind:pointerLockElement'?: Document['pointerLockElement'] | undefined | null;
        readonly 'bind:visibilityState'?: Document['visibilityState'] | undefined | null;
        readonly 'bind:innerWidth'?: Window['innerWidth'] | undefined | null;
        readonly 'bind:innerHeight'?: Window['innerHeight'] | undefined | null;
        readonly 'bind:outerWidth'?: Window['outerWidth'] | undefined | null;
        readonly 'bind:outerHeight'?: Window['outerHeight'] | undefined | null;
        readonly 'bind:devicePixelRatio'?: Window['devicePixelRatio'] | undefined | null;
        'bind:scrollX'?: Window['scrollX'] | undefined | null;
        'bind:scrollY'?: Window['scrollY'] | undefined | null;
        readonly 'bind:online'?: Window['navigator']['onLine'] | undefined | null;
        [name: `class:${string}`]: any;
        [name: `style:${string}`]: any;
        [name: `transition:${string}`]: any;
        [name: `in:${string}`]: any;
        [name: `out:${string}`]: any;
        [name: `animate:${string}`]: any;
        [name: `use:${string}`]: any;
    }
    export interface SVGAttributes<T extends EventTarget = SVGElement> extends HTMLAttributes<T> {}
    export type DOMAttributes<T extends EventTarget = Element> = HTMLAttributes<T>;
    // ClassValue mirrors clsx-style accepted shapes — string, array, or
    // object map of class-name → boolean. Real Svelte 5.10+ exports this.
    export type ClassValue = any;
    // Event handler aliases — Svelte 5 re-exports these from
    // svelte/elements as ergonomic shorthands.
    export type EventHandler<E extends Event = Event, T extends EventTarget = Element> =
        (event: E & { currentTarget: EventTarget & T }) => any;
    export type ClipboardEventHandler<T extends EventTarget = Element> = EventHandler<ClipboardEvent, T>;
    export type CompositionEventHandler<T extends EventTarget = Element> = EventHandler<CompositionEvent, T>;
    export type DragEventHandler<T extends EventTarget = Element> = EventHandler<DragEvent, T>;
    export type FocusEventHandler<T extends EventTarget = Element> = EventHandler<FocusEvent, T>;
    export type FormEventHandler<T extends EventTarget = Element> = EventHandler<Event, T>;
    export type ChangeEventHandler<T extends EventTarget = Element> = EventHandler<Event, T>;
    export type KeyboardEventHandler<T extends EventTarget = Element> = EventHandler<KeyboardEvent, T>;
    export type MouseEventHandler<T extends EventTarget = Element> = EventHandler<MouseEvent, T>;
    export type TouchEventHandler<T extends EventTarget = Element> = EventHandler<TouchEvent, T>;
    export type PointerEventHandler<T extends EventTarget = Element> = EventHandler<PointerEvent, T>;
    export type UIEventHandler<T extends EventTarget = Element> = EventHandler<UIEvent, T>;
    export type WheelEventHandler<T extends EventTarget = Element> = EventHandler<WheelEvent, T>;
    export type AnimationEventHandler<T extends EventTarget = Element> = EventHandler<AnimationEvent, T>;
    export type TransitionEventHandler<T extends EventTarget = Element> = EventHandler<TransitionEvent, T>;
    export type GamepadEventHandler<T extends EventTarget = Element> = EventHandler<Event, T>;
    export type MessageEventHandler<T extends EventTarget = Element> = EventHandler<MessageEvent, T>;
    export type ToggleEventHandler<T extends EventTarget = Element> = EventHandler<Event, T>;
    export type ContentVisibilityAutoStateChangeEventHandler<T extends EventTarget = Element> = EventHandler<Event, T>;

    // Element → attribute-shape mapping. The shim's
    // `svelteHTML.HTMLProps<K, Override>` (in the always-shipped
    // portion) does `Omit<SvelteHTMLElements[K], …> & Override`. Real
    // Svelte ships per-element subtypes (`HTMLAnchorAttributes`,
    // `HTMLButtonAttributes`, etc.); the fallback collapses every
    // element to a generic `HTMLAttributes<…>` since the LS
    // diagnostic-fixture suite doesn't exercise per-element narrow
    // overrides. The `Property` type-parameter passed through to
    // diagnostic messages keeps the displayed type readable
    // (`HTMLProps<"div", HTMLAttributes<any>>`).
    export interface SvelteHTMLElements {
        a: HTMLAttributes<HTMLElement>;
        abbr: HTMLAttributes<HTMLElement>;
        address: HTMLAttributes<HTMLElement>;
        area: HTMLAttributes<HTMLElement>;
        article: HTMLAttributes<HTMLElement>;
        aside: HTMLAttributes<HTMLElement>;
        audio: HTMLAttributes<HTMLElement>;
        b: HTMLAttributes<HTMLElement>;
        base: HTMLAttributes<HTMLElement>;
        bdi: HTMLAttributes<HTMLElement>;
        bdo: HTMLAttributes<HTMLElement>;
        big: HTMLAttributes<HTMLElement>;
        blockquote: HTMLAttributes<HTMLElement>;
        body: HTMLAttributes<HTMLElement>;
        br: HTMLAttributes<HTMLElement>;
        button: HTMLAttributes<HTMLElement>;
        canvas: HTMLAttributes<HTMLElement>;
        caption: HTMLAttributes<HTMLElement>;
        cite: HTMLAttributes<HTMLElement>;
        code: HTMLAttributes<HTMLElement>;
        col: HTMLAttributes<HTMLElement>;
        colgroup: HTMLAttributes<HTMLElement>;
        data: HTMLAttributes<HTMLElement>;
        datalist: HTMLAttributes<HTMLElement>;
        dd: HTMLAttributes<HTMLElement>;
        del: HTMLAttributes<HTMLElement>;
        details: HTMLAttributes<HTMLElement>;
        dfn: HTMLAttributes<HTMLElement>;
        dialog: HTMLAttributes<HTMLElement>;
        div: HTMLAttributes<HTMLElement>;
        dl: HTMLAttributes<HTMLElement>;
        dt: HTMLAttributes<HTMLElement>;
        em: HTMLAttributes<HTMLElement>;
        embed: HTMLAttributes<HTMLElement>;
        fieldset: HTMLAttributes<HTMLElement>;
        figcaption: HTMLAttributes<HTMLElement>;
        figure: HTMLAttributes<HTMLElement>;
        footer: HTMLAttributes<HTMLElement>;
        form: HTMLAttributes<HTMLElement>;
        h1: HTMLAttributes<HTMLElement>;
        h2: HTMLAttributes<HTMLElement>;
        h3: HTMLAttributes<HTMLElement>;
        h4: HTMLAttributes<HTMLElement>;
        h5: HTMLAttributes<HTMLElement>;
        h6: HTMLAttributes<HTMLElement>;
        head: HTMLAttributes<HTMLElement>;
        header: HTMLAttributes<HTMLElement>;
        hgroup: HTMLAttributes<HTMLElement>;
        hr: HTMLAttributes<HTMLElement>;
        html: HTMLAttributes<HTMLElement>;
        i: HTMLAttributes<HTMLElement>;
        iframe: HTMLAttributes<HTMLElement>;
        img: HTMLAttributes<HTMLElement>;
        input: HTMLAttributes<HTMLElement>;
        ins: HTMLAttributes<HTMLElement>;
        kbd: HTMLAttributes<HTMLElement>;
        keygen: HTMLAttributes<HTMLElement>;
        label: HTMLAttributes<HTMLElement>;
        legend: HTMLAttributes<HTMLElement>;
        li: HTMLAttributes<HTMLElement>;
        link: HTMLAttributes<HTMLElement>;
        main: HTMLAttributes<HTMLElement>;
        map: HTMLAttributes<HTMLElement>;
        mark: HTMLAttributes<HTMLElement>;
        menu: HTMLAttributes<HTMLElement>;
        menuitem: HTMLAttributes<HTMLElement>;
        meta: HTMLAttributes<HTMLElement>;
        meter: HTMLAttributes<HTMLElement>;
        nav: HTMLAttributes<HTMLElement>;
        noscript: HTMLAttributes<HTMLElement>;
        object: HTMLAttributes<HTMLElement>;
        ol: HTMLAttributes<HTMLElement>;
        optgroup: HTMLAttributes<HTMLElement>;
        option: HTMLAttributes<HTMLElement>;
        output: HTMLAttributes<HTMLElement>;
        p: HTMLAttributes<HTMLElement>;
        param: HTMLAttributes<HTMLElement>;
        picture: HTMLAttributes<HTMLElement>;
        pre: HTMLAttributes<HTMLElement>;
        progress: HTMLAttributes<HTMLElement>;
        q: HTMLAttributes<HTMLElement>;
        rp: HTMLAttributes<HTMLElement>;
        rt: HTMLAttributes<HTMLElement>;
        ruby: HTMLAttributes<HTMLElement>;
        s: HTMLAttributes<HTMLElement>;
        samp: HTMLAttributes<HTMLElement>;
        slot: HTMLAttributes<HTMLElement>;
        script: HTMLAttributes<HTMLElement>;
        search: HTMLAttributes<HTMLElement>;
        section: HTMLAttributes<HTMLElement>;
        select: HTMLAttributes<HTMLElement>;
        small: HTMLAttributes<HTMLElement>;
        source: HTMLAttributes<HTMLElement>;
        span: HTMLAttributes<HTMLElement>;
        strong: HTMLAttributes<HTMLElement>;
        style: HTMLAttributes<HTMLElement>;
        sub: HTMLAttributes<HTMLElement>;
        summary: HTMLAttributes<HTMLElement>;
        sup: HTMLAttributes<HTMLElement>;
        table: HTMLAttributes<HTMLElement>;
        template: HTMLAttributes<HTMLElement>;
        tbody: HTMLAttributes<HTMLElement>;
        td: HTMLAttributes<HTMLElement>;
        textarea: HTMLAttributes<HTMLElement>;
        tfoot: HTMLAttributes<HTMLElement>;
        th: HTMLAttributes<HTMLElement>;
        thead: HTMLAttributes<HTMLElement>;
        time: HTMLAttributes<HTMLElement>;
        title: HTMLAttributes<HTMLElement>;
        tr: HTMLAttributes<HTMLElement>;
        track: HTMLAttributes<HTMLElement>;
        u: HTMLAttributes<HTMLElement>;
        ul: HTMLAttributes<HTMLElement>;
        var: HTMLAttributes<HTMLElement>;
        video: HTMLAttributes<HTMLElement>;
        wbr: HTMLAttributes<HTMLElement>;
        webview: HTMLAttributes<HTMLElement>;
        // SVG
        svg: SVGAttributes<SVGElement>;
        animate: SVGAttributes<SVGElement>;
        animateMotion: SVGAttributes<SVGElement>;
        animateTransform: SVGAttributes<SVGElement>;
        circle: SVGAttributes<SVGElement>;
        clipPath: SVGAttributes<SVGElement>;
        defs: SVGAttributes<SVGElement>;
        desc: SVGAttributes<SVGElement>;
        ellipse: SVGAttributes<SVGElement>;
        feBlend: SVGAttributes<SVGElement>;
        feColorMatrix: SVGAttributes<SVGElement>;
        feComponentTransfer: SVGAttributes<SVGElement>;
        feComposite: SVGAttributes<SVGElement>;
        feConvolveMatrix: SVGAttributes<SVGElement>;
        feDiffuseLighting: SVGAttributes<SVGElement>;
        feDisplacementMap: SVGAttributes<SVGElement>;
        feDistantLight: SVGAttributes<SVGElement>;
        feDropShadow: SVGAttributes<SVGElement>;
        feFlood: SVGAttributes<SVGElement>;
        feFuncA: SVGAttributes<SVGElement>;
        feFuncB: SVGAttributes<SVGElement>;
        feFuncG: SVGAttributes<SVGElement>;
        feFuncR: SVGAttributes<SVGElement>;
        feGaussianBlur: SVGAttributes<SVGElement>;
        feImage: SVGAttributes<SVGElement>;
        feMerge: SVGAttributes<SVGElement>;
        feMergeNode: SVGAttributes<SVGElement>;
        feMorphology: SVGAttributes<SVGElement>;
        feOffset: SVGAttributes<SVGElement>;
        fePointLight: SVGAttributes<SVGElement>;
        feSpecularLighting: SVGAttributes<SVGElement>;
        feSpotLight: SVGAttributes<SVGElement>;
        feTile: SVGAttributes<SVGElement>;
        feTurbulence: SVGAttributes<SVGElement>;
        filter: SVGAttributes<SVGElement>;
        foreignObject: SVGAttributes<SVGElement>;
        g: SVGAttributes<SVGElement>;
        image: SVGAttributes<SVGElement>;
        line: SVGAttributes<SVGElement>;
        linearGradient: SVGAttributes<SVGElement>;
        marker: SVGAttributes<SVGElement>;
        mask: SVGAttributes<SVGElement>;
        metadata: SVGAttributes<SVGElement>;
        mpath: SVGAttributes<SVGElement>;
        path: SVGAttributes<SVGElement>;
        pattern: SVGAttributes<SVGElement>;
        polygon: SVGAttributes<SVGElement>;
        polyline: SVGAttributes<SVGElement>;
        radialGradient: SVGAttributes<SVGElement>;
        rect: SVGAttributes<SVGElement>;
        stop: SVGAttributes<SVGElement>;
        switch: SVGAttributes<SVGElement>;
        symbol: SVGAttributes<SVGElement>;
        text: SVGAttributes<SVGElement>;
        textPath: SVGAttributes<SVGElement>;
        tspan: SVGAttributes<SVGElement>;
        use: SVGAttributes<SVGElement>;
        view: SVGAttributes<SVGElement>;
        // Svelte-specific element keys. `svelteHTML.IntrinsicElements`
        // inherits these (it doesn't list them), so they carry the
        // shapes real svelte/elements gives them.
        'svelte:window': HTMLAttributes<HTMLElement>;
        'svelte:document': HTMLAttributes<HTMLElement>;
        'svelte:body': HTMLAttributes<HTMLElement>;
        'svelte:fragment': { slot?: string };
        'svelte:options': { [name: string]: any };
        'svelte:head': { [name: string]: any };
        'svelte:boundary': {
            onerror?: (error: unknown, reset: () => void) => void;
            failed?: import('svelte').Snippet<[error: unknown, reset: () => void]>;
            pending?: import('svelte').Snippet;
        };

        [name: string]: { [name: string]: any };
    }
}

declare module 'svelte/compiler' {
    export const VERSION: string;
    export function compile(source: string, options?: any): any;
    export function parse(source: string, options?: any): any;
    export function preprocess(source: string, transformers: any, options?: any): Promise<{ code: string; map: any }>;
    export function walk(ast: any, walker: any): any;
}
// @@FALLBACK_END@@
