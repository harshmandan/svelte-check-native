import Comp from "./E";
export const componentMap = { a: Comp };
export function make() { return new Comp({ target: null }); }
