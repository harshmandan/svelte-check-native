# TypeScript 7.1 mode (content mappers)

With TypeScript 7.1 or newer, svelte-check lets TypeScript read Svelte files itself, through a content mapper, instead of type-checking generated files. This checker does the same. Our Rust emitter is the content mapper.

svelte-check still calls this support experimental. Results can differ slightly from its default mode.

## When it runs

The mode is chosen by the TypeScript 7 the project has, as svelte-check 4.8.1 chooses it for `--tsgo`:

| Installed | Mode |
| --- | --- |
| TypeScript 7.1+ as `typescript` | TypeScript 7.1 mode |
| TypeScript 5 or 6 as `typescript`, 7.1+ as `@typescript/native`, `@typescript/native-preview` or tsrs | TypeScript 7.1 mode |
| TypeScript 5 or 6 as `typescript`, 7.0 as `@typescript/native` or `@typescript/native-preview` | Generated files |
| tsrs 7.1+ and no TypeScript 5 or 6 | TypeScript 7.1 mode |
| TypeScript 7.0 as `typescript` | Fails, as svelte-check does |

There is no flag for it. `--experimental-ts7`, which earlier versions and svelte-check 4.7 had, is gone.

## Setup

```sh
npm install -D svelte-check-native typescript@~6 @typescript/native@npm:typescript@^7.1
```

or with TypeScript 7.1 as `typescript` itself:

```sh
npm install -D svelte-check-native typescript@^7.1
```

The tsconfig that includes your Svelte files needs a `contentMappers` entry, at the top level next to `compilerOptions`:

```json
{
  "compilerOptions": {},
  "contentMappers": [{ "package": "@sveltejs/ts-content-mapper" }]
}
```

The checker uses its own mapper in place of that package, so you don't need to install it. svelte-check itself, and your editor, do need it.

## What is different from generated files

These are svelte-check's own rules for the mode.

- **Svelte 5 only.** A project on Svelte 4 fails with an error. To keep checking it, stay on generated files: install TypeScript 7.0 as `@typescript/native` (`npm install -D @typescript/native@npm:typescript@~7.0`).
- **SvelteKit route files are not typed for you.** `+page.ts`, `+layout.ts`, `+server.ts` and hooks need their own annotations, such as `export const load: PageLoad = …` from `./$types`.
- **A tsconfig is required**, and `--no-tsconfig` is an error.
- **Referenced projects must be built.** TypeScript runs without `--build`, so a project named in `references` is read from its declaration files. One that isn't built is TS6305, with a hint.
- **Svelte's `*.svelte` module declaration is blanked.** Before checking, `declare module '*.svelte'` in `node_modules/svelte/types/index.d.ts` is replaced by spaces, so that importing a component that doesn't exist is an error. svelte-check makes the same edit. Reinstalling Svelte restores the file.
- **One Svelte config per TypeScript project**: the one next to or above its tsconfig, not the one nearest to each component. A component in several projects is compiled with the config of each, and what the compiler says is reported once. `--config` applies to the projects in that config file's directory tree, which ignore nearer configs; a project outside the tree finds its config as without the flag.
- **The config shapes the type code too**: `compilerOptions.accessors` (or `customElement`, also as a function of the file name) makes exported props properties of the component, `namespace: 'foreign'` keeps attribute names as written, and the tsconfig's `svelteOptions.namespace` names the element typings (`svelteNative`).
- **Declarations.** With `declaration` on, TypeScript also reports a component whose type names something it cannot write into a declaration file. The types a component's props, exported members and events name are moved out of the render function where they can be, so what is left is a type that depends on a value of the component, or on a class or enum declared in it.
- **`isolatedDeclarations`.** A component's default export is annotated with its type wherever the source alone says what that is: typed `$props()`, exports with declared types or annotated signatures, one typed event dispatcher, slots without props. TypeScript reports the components that could not be annotated (TS9010).
- **A component that can't be converted** is reported with the parser's error. Where the conversion itself breaks, the whole run fails and names the file.

Every invocation loads project configs before starting TypeScript. A config can generate source files, depend on the environment or change a style preprocessor. When `customElement` is a function, the mapper asks the running config process about each component TypeScript actually transforms, including imports outside `include`.

`--incremental` keeps TypeScript's build info in the checker's cache. TypeScript still runs on every invocation so it can resolve imports again. [See the measured cost](./benchmarks.md#typescript-71-mapper-mode).

## Known limits

- **`outDir` outside the package.** When `outDir` resolves outside the package that holds the Svelte files (set in a shared base tsconfig of a monorepo, for example), TypeScript 7.1 reports TS18125 for every Svelte file: the mapper's `.ts` output does not match the module format of the declaration output. Keep `outDir` inside the package, in the tsconfig that includes the Svelte files. `"noEmit": true` alone does not avoid it. svelte-check reports the same.
- **Writing declaration files.** svelte-check's content mapper can also be asked to produce the code for `.d.ts` output (`"options": { "mode": "dts" }` on its `contentMappers` entry, for `tsc` runs that emit). The checker never emits, and its mapper has no such mode.
- The tsgo enhancements (`--external-components`, typed route data, missing-import checks) belong to the generated-files mode and don't run here.
