export interface ComponentConstructorOptions<P> { target: any; props?: P }
export declare class SvelteComponent<P = any, E = any, S = any> { $$prop_def: P; $$events_def: E; $$slot_def: S; }
export interface Component<Props extends Record<string, any> = {}, Exports extends Record<string, any> = {}, Bindings extends keyof Props | '' = string> { (internal: unknown, props: Props): Exports; z_$$bindings?: Bindings }
