# `external_component_imports/`

Locks how the imports inside a component from another workspace package
resolve: from that package, as the default svelte-check engine resolves
them, not from the package being checked.

`ui/` is the other package. Its `LinkList.svelte` imports `dep`, a
dependency only `ui` has (`ui/node_modules/dep`), and `#lib/shout.js`
through `ui/package.json`'s `imports`. `app/` doesn't depend on `dep`,
and its own `package.json` maps `#lib/*` somewhere else. `app/cache/`
stands in for the overlay; each of `before/` and `after/` is a mirror of
`ui/` holding the generated `LinkList.d.svelte.ts`.

The overlay lives under the app's cache, so the compiler looks up its
imports from there:

- `before/`: `dep` is looked up in the app's `node_modules` and isn't
  found; `#lib/shout.js` goes through the app's `imports` map. Both are
  unresolved, the props are typed through `any`, and `broken.ts` passes.
- `after/`: the mirrored package directory gets a link to `ui`'s
  `node_modules` and `package.json`, so `dep` resolves as it does from
  `ui/src`, and `#lib/shout.js` is written as the relative path it
  resolves to from the component's own directory (`./lib/shout.js`),
  which reaches `ui/src/lib/shout.ts` through the `rootDirs` pair.

```sh
tsgo -p design/external_component_imports/app/cache/tsconfig.before.json
tsgo -p design/external_component_imports/app/cache/tsconfig.after.json
```

Expected: `before` silent (wrongly); `after` firing TS2551 (`toFixed` on
`string`) at `broken.ts` 3:52 and nothing in `clean.ts`.
