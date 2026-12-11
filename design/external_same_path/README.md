# `external_same_path/`

Locks how components from other packages reach their generated types
when two of them, or one of them and the app's own component, sit at
the same path relative to their package (`src/View.svelte`).

`alpha/` and `beta/` are two packages, each with a `ui.ts` barrel that
imports `./View.svelte`. `app/src/View.svelte` is the app's own
component at the same relative path. `app/cache/` stands in for the
overlay: `svelte/` mirrors the app, `svelte/__external/` mirrors the
directory above it (which stands in for the filesystem root), and
`app/ambient.d.ts` is svelte's `declare module '*.svelte'` wildcard.

TypeScript reads every `rootDirs` entry as one merged directory. It
takes the path below the longest entry that holds the import, then
tries that path under each entry in order. So the root an outside
component's path is measured from decides which file it reaches:

- `tsconfig.today.json` pairs each package with its mirror. The
  barrel's `./View.svelte` becomes `src/View.svelte`, which the app's
  mirror has first: both packages' `View` get the app's props.
- `tsconfig.json` pairs one directory above every package with its
  mirror. The path below it names the package too
  (`alpha/src/View.svelte`), so only that package's mirror has it.

```sh
tsgo -p design/external_same_path/app/cache/tsconfig.today.json
tsgo -p design/external_same_path/app/cache/tsconfig.json
```

Expected today: TS2353 (`'model' does not exist in type '{ own: boolean; }'`)
at 5:15 and 6:14 in both `clean.ts` and `broken.ts`, and at 7:13 in
`broken.ts`. With the shared pair: `clean.ts` silent; `broken.ts`
firing TS2353 at 5:24 (`beta` not in alpha's `Model`), 6:23 (`alpha`
not in beta's `Model`) and 7:13 (`model` not in the app's props).
