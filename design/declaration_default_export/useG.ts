import Comp from "./G";
export const componentMap = { a: Comp };
export function make() { return new Comp({ target: null }); }
const ok = new Comp({ target: null, props: { appMeta: { name: "x" }, extra: 1 } });
const ev: { readonly __svn_events: {} } = Comp;
// @ts-expect-error appMeta.name must be a string
new Comp({ target: null, props: { appMeta: { name: 1 } } });
