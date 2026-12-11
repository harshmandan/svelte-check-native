import Card from "./I";
export const componentMap = { card: Card };
// @ts-expect-error title must be a string
Card(null, { title: 1, kind: "a" });
Card(null, { title: "x", kind: "b" });
