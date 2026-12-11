interface __SvnIsomorphicComponent<Props extends Record<string, any> = any, Events extends Record<string, any> = any, Slots extends Record<string, any> = any, Exports = {}, Bindings = string> {
    new (options: import('svelte').ComponentConstructorOptions<Props>): import('svelte').SvelteComponent<Props, Events, Slots> & { $$bindings?: Bindings } & Exports;
    (internal: unknown, props: Props extends Record<string, never> ? { $$events?: Events; $$slots?: Slots } : Props & { $$events?: Events; $$slots?: Slots }): Exports & { $set?: any; $on?: any };
    z_$$bindings?: Bindings;
}
declare function __svn_isomorphic_component<Props extends Record<string, any>, Events extends Record<string, any>, Slots extends Record<string, any>, Exports, Bindings>(klass: { props: Props; events: Events; slots: Slots; exports?: Exports; bindings?: Bindings }): __SvnIsomorphicComponent<Props, Events, Slots, Exports, Bindings>;
declare function __svn_as<T>(): T;
declare function __svn_infer<T>(value: T): T;
type __SvnAllProps = { [index: string]: any };
declare function __svn_isomorphic_component_g<Props extends Record<string, any>, Events extends Record<string, any>, Slots extends Record<string, any>, Exports, Bindings, TypedEvents = never>(klass: { props: Props; events: Events; slots: Slots; exports?: Exports; bindings?: Bindings; typedEvents?: TypedEvents }): __SvnIsomorphicComponent<Props, Events, Slots, Exports, Bindings> & ([TypedEvents] extends [never] ? {} : { readonly __svn_events: TypedEvents });
declare function __svn_fn_component<Props extends Record<string, any>, Exports extends Record<string, any>, Bindings extends string>(klass: { props: Props; exports?: Exports; bindings?: Bindings }): import('svelte').Component<Props, Exports, Bindings>;
