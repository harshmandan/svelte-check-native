import Comp from "./C";
export const componentMap = { a: Comp };
export function make() { return new Comp({ target: null }); }
