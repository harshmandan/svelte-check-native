# `external_components/`

Locks how a `.svelte` component from another workspace package reaches
the type file the overlay generates for it.

`ui/` is the other package, linked into `app/node_modules/@x/ui` the way
pnpm links a workspace package. `app/cache/` stands in for the overlay:
`cache/ext/ui/` is the mirror of `ui/` that holds the generated
`LinkList.d.svelte.ts`, and `app/ambient.d.ts` is svelte's
`declare module '*.svelte'` wildcard.

The default svelte-check engine reports nothing here: its module host
answers for a `LinkList.d.svelte.ts` beside every `.svelte` file, so the
compiler resolves the component through `exports`, a relative path or a
`.ts` barrel alike. `--tsgo` reports TS2307 for the `exports` import (it
doesn't end in `.svelte`, so the wildcard can't take it) and implicit
`any` for the other two (the wildcard types them `any`).

Two overlay settings reach the mirror:

- a `rootDirs` pair, the package directory then its mirror. It covers
  every relative import: the app's, the barrel's `./LinkList.svelte`,
  and the generated file's own `./fmt`, which goes back to `ui/src`.
  The checker pairs a directory above the package instead, so that
  components at the same path in two packages stay apart; see
  `design/external_same_path/`;
- an exact `paths` entry for each package specifier that resolves to a
  component: the real file, then its mirror, as for the user's own
  `paths`.

```sh
tsgo -p design/external_components/app/cache/tsconfig.tsgo.json  # today
tsgo -p design/external_components/app/cache/tsconfig.json       # with both
```

Expected today: TS2307 at 1:22 and TS7006 at lines 5-7 in both
`clean.ts` and `broken.ts`. With both settings: `clean.ts` silent;
`broken.ts` firing TS2551 (`toFixed` on `string`) at 5:50, 6:50, 7:48.
