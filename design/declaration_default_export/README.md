# Default export under `declaration: true`

`A.ts` is the old shape (local `$$IsomorphicComponent` + annotation reading
`typeof $$render`). `B`, `D`, `E` and `F` are spellings that still let the
declaration writer read `typeof $$render` (annotation, `as`, type argument,
identity call). `C` and `G` build the type in a call to a global helper, as
svelte2tsx's `__sveltets_2_isomorphic_component($$render())` does.

Run `tsgo -p tsconfig.json`. Only `C` and `G` match upstream: the private
`FormValues` is reported as TS4025 on the default-export const (unmapped,
so svelte-check drops it), never TS4060 on the render function, and
`use*.ts` can name the component's type (no TS4023 for
`$$IsomorphicComponent`). `useG.ts` also checks that the props widen and
the typed-events marker survive. `G` is what the emitter writes.

`H.ts` / `I.ts` are the same pair for a runes component's `Component<P, X, B>`
shape: `H` builds it with `__svn_fn_component(…)` (upstream's
`__sveltets_2_fn_component($$render())`) and gets upstream's TS4025 on the
const; `I`, the annotation the emitter used to write, gets TS4060.
