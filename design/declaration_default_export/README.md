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
