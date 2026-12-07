# `js_component_reference/`

Locks how a JavaScript component's overlay reaches the program when the
component is outside the tsconfig's `include` and something in it
imports the component.

Our overlay cache lives under `node_modules/.cache/`. The compiler loads a
`.js` file it finds through an import under `node_modules` only up to
`maxNodeModuleJsDepth` (0 by default), so the import from the sidecar
(`Widget.d.svelte.ts`) to the JavaScript overlay (`Widget.svelte.svn.js`)
is dropped and the component is typed `any`. svelte-check keeps its
overlays in `.svelte-check/`, outside `node_modules`, so the same import
loads the overlay there.

- `before/`: the sidecar only re-exports the overlay. TS7016 fires in the
  sidecar (not reported to users), and `broken.ts` passes.
- `after/`: the sidecar also has `/// <reference path>` to the overlay. A
  referenced file is loaded as a program file whatever its directory, so
  the overlay is in the program — and checked — only when the sidecar is,
  that is, when something imports the component.

```sh
tsgo -p design/js_component_reference/tsconfig.before.json
tsgo -p design/js_component_reference/tsconfig.after.json
```

Expected: `before` firing only the two TS7016 in the sidecar; `after`
firing TS2322 (`boolean` to `string`) at `after/broken.ts` 2:23 and
nothing in `after/clean.ts`.
