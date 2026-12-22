<div align="center">

  <img src="./svelte-check-native.webp" alt="svelte-check-native" width="300" />

  <h1>svelte-check-native</h1>

[![version](https://img.shields.io/npm/v/svelte-check-native.svg)](https://www.npmjs.com/package/svelte-check-native)
[![downloads](https://img.shields.io/npm/dm/svelte-check-native.svg)](https://www.npmjs.com/package/svelte-check-native)

</div>

Fast CLI type checking and linting for **Svelte 4, Svelte 5, and SvelteKit**, written in Rust and powered by TypeScript 7's native compiler.

It reports everything `svelte-check` reports: TypeScript errors, Svelte compiler errors and warnings (accessibility, runes, style blocks and the rest).

Use it in place of `svelte-check` in check scripts, CI, and pre-commit hooks. It supports familiar flags and output formats, with [compatibility differences](#compatibility) documented below.

[Website](https://svelte-check-native.harsh.ink) · [Performance](#performance) · [Quick start](#quick-start) · [Compatibility](#compatibility) · [Configuration](#configuration) · [Troubleshooting](#troubleshooting) · [Contributing](./CONTRIBUTING.md)

## Performance

Recorded on a SvelteKit + TypeScript monorepo app with **1,206 `.svelte` files** (1,357 checked files with its SvelteKit route modules).

| Tool | Cold | Nothing changed | After an edit | Errors / warnings / files with problems |
| --- | ---: | ---: | ---: | ---: |
| **svelte-check-native** | **2.1 s** | **0.07 s** | **1.8 s** | 7 / 53 / 25 |
| **svelte-check-native (tsrs)** | **1.7 s** | **0.07 s** | **1.1 s** | 7 / 53 / 25 |
| svelte-check | 25.7 s | 27.7 s | 27.0 s | 7 / 53 / 25 |
| svelte-check --tsgo | 12.0 s | 11.7 s | 11.7 s | 7 / 53 / 25 |

M1 Pro, 8 cores, TypeScript `7.1.1-rc`, tsrs `7.1.0-rc.1`, svelte-check `4.7.8`. This benchmark used generated files and replayed unchanged results. [TypeScript 7.1 mapper mode](./docs/benchmarks.md#typescript-71-mapper-mode) runs the compiler every time. Versions, method and the exact command are in [docs/benchmarks.md](./docs/benchmarks.md).

## Quick start

Install the checker with TypeScript 5 or 6 as `typescript` and TypeScript 7 next to it, as `svelte-check --tsgo` needs:

```sh
npm install -D svelte-check-native typescript@~6 @typescript/native@npm:typescript@7
```

That installs TypeScript 7.1, which checks Svelte files through a content mapper. Add this to the tsconfig that includes your Svelte files, at the top level:

```json
"contentMappers": [{ "package": "@sveltejs/ts-content-mapper" }]
```

This mode is for Svelte 5. For Svelte 4, or to skip the tsconfig change, install TypeScript 7.0 (`@typescript/native@npm:typescript@~7.0`): the checker then type-checks generated files, as before. [Which mode runs, and what differs](./docs/typescript-7-mode.md).

Replace `svelte-check` in your `package.json` check script, keeping your flags:

```json
{
  "scripts": {
    "check": "svelte-check-native --workspace ."
  }
}
```

Run `npm run check` locally or in CI. A `tsconfig.json` or `jsconfig.json` is required.

Which TypeScript 7: any 7.x release as `@typescript/native`, or [tsrs](#faster-type-checking-with-tsrs). TypeScript 7.1+ selects the [TypeScript 7.1 mode](#typescript-71-mode), also when it is installed as `typescript` itself; TypeScript 7.0 as `typescript` fails, as it does for svelte-check.

### Faster type checking with tsrs

[tsrs](https://github.com/oxc-project/tsrs) is a Rust port of the TypeScript 7 checker. On two SvelteKit apps its type-check step ran **2× faster** with **2.3–2.5× less peak memory** than the TypeScript 7 build it is pinned to, with identical diagnostics ([details](./docs/benchmarks.md#tsrs-against-typescript-7)).

```sh
npm install -D tsrs
SVN_ENGINE=tsrs npx svelte-check-native --workspace .
```

It uses its own pinned TypeScript version, so results can differ from your installed version. Without `SVN_ENGINE`, tsrs is used only when no TypeScript 7 is installed as `@typescript/native`.

### TypeScript 7.1 mode

With TypeScript 7.1 or newer, svelte-check lets TypeScript read Svelte files itself through a content mapper; our Rust emitter is that mapper. It runs whenever the project's TypeScript 7 is 7.1+, as svelte-check 4.8.1's `--tsgo` does, and needs a `contentMappers` entry in your tsconfig. Svelte 5 only, and svelte-check still calls it experimental. With TypeScript 7.0 the checker type-checks generated files. See [docs/typescript-7-mode.md](./docs/typescript-7-mode.md).

## Compatibility

The project targets parity with [`svelte-check`](https://www.npmjs.com/package/svelte-check) diagnostics and CLI behavior. It is a command-line checker; editor integration and formatting are outside its scope.

| Feature or flag | Behavior |
| --- | --- |
| Svelte 4 and Svelte 5 | Svelte 5 in both modes. Svelte 4 with TypeScript 7.0 (generated files) only: the TypeScript 7.1 mode rejects it, as svelte-check's does. |
| TypeScript engine | TypeScript 7 as `@typescript/native`, or tsrs, next to TypeScript 5 or 6 as `typescript`; `--tsgo` is accepted for compatibility. 7.1+ runs the TypeScript 7.1 mode (content mappers), 7.0 the generated-files mode. |
| Svelte errors and warnings | Native Rust pass by default, covering the template, the scripts and the `<style>` block. Use `--svelte-warnings bridge` to run your installed `svelte/compiler`. |
| `--watch`, `--preserveWatchOutput` | Unsupported. Use an external watcher such as [watchexec](https://github.com/watchexec/watchexec). |
| `--no-tsconfig` | Unsupported. A tsconfig or jsconfig is required. |
| CSS diagnostics | The checks svelte-check runs on each `<style>` (vscode-css-languageservice), from a bundled copy of the same code, on `bun` or `node`. Without a JavaScript runtime they are skipped with a note. `--diagnostic-sources` without `css` turns them off. |
| `--incremental` | Opt-in, as in upstream. See [cache troubleshooting](#troubleshooting). |

Run `npx svelte-check-native --help` for the full CLI reference.

Exit codes match svelte-check: `0` for a clean run, `1` for errors (or warnings with `--fail-on-warnings`, or a compiler that was missing or did not complete), `2` for an invocation error such as an invalid flag or missing tsconfig.

## Configuration

### Additional flags

| Flag | Purpose |
| --- | --- |
| `--svelte-warnings <native\|bridge>` | Select the native warning pass (default) or the JavaScript compiler bridge. |
| `--timings` | Show wall-clock timings for each phase. |
| `--include-suggestions` | Include unused-code and deprecation hints, hidden by default. |
| `--disable-enhance` | Disable the checks that intentionally follow the default `svelte-check` where its `--tsgo` mode differs: missing `.svelte` imports, errors for components that can't be converted, and route `data` typed through a JavaScript load function. |
| `--external-components` | Type the `.svelte` components imported from other workspace packages, as the default `svelte-check` does. Off by default: `svelte-check --tsgo` leaves them unresolved or `any`, and checking their props can take much longer than the rest of the run. |

### Checking only changed files

Name files or directories to report only on them, for example from a pre-commit hook:

```sh
svelte-check-native src/lib/Button.svelte src/lib/api.ts
git diff --cached --name-only --relative --diff-filter=d -z | svelte-check-native --files-from -
```

The whole project is still loaded, so imports resolve as in a full check. Paths are relative to the current directory. Files of other types are ignored, and an empty list exits 0.

An error your change causes in a file you didn't name is not reported, so keep a full check in CI. In [TypeScript 7.1 mode](#typescript-71-mode) only the named files are type-checked, which is faster. Otherwise, and in projects with `declaration` or `composite`, a run takes as long as a full check.

### Environment variables

| Variable | Purpose |
| --- | --- |
| `TSGO_BIN` | Override compiler discovery with an absolute path to a native `tsc`/`tsgo` binary or JavaScript wrapper. Takes precedence over `SVN_ENGINE`. |
| `SVN_ENGINE=tsrs` | Opt into the [tsrs engine](#faster-type-checking-with-tsrs). |
| `SVN_DISABLE_REPLAY` | Disable result replay and cached style preprocessing in generated-file mode. Mapper mode already runs the compiler and reloads project configs every time. |
| `SVN_DISABLE_ENHANCE` | Disable the additional checks described under `--disable-enhance`. |
| `SVN_EXTERNAL_COMPONENTS` | Type components of other workspace packages, as `--external-components` does. |
| `NO_COLOR` / `FORCE_COLOR` | Disable or force colored output. |

Debugging flags (`--debug-paths`, `--tsgo-version`, `--tsgo-diagnostics`, `--emit-ts`) are described by `--help`. For Android (Termux), see [docs/android.md](./docs/android.md).

## Troubleshooting

### Compiler not found or unexpected compiler version

Inspect the resolved paths and version:

```sh
npx svelte-check-native --debug-paths
npx svelte-check-native --tsgo-version
```

Install TypeScript 6 as `typescript` and TypeScript 7 as `@typescript/native` in your project, or set `TSGO_BIN` when the compiler lives elsewhere in a monorepo.

### Stale errors with `--incremental`

Clear the cache and rerun:

```sh
rm -rf node_modules/.cache/svelte-check-native
npm run check
```

The compiler's `tsbuildinfo` can retain stale results. Runs without `--incremental` (the default) do not read it.

## How it works

The Rust CLI parses and analyzes Svelte files, generates a TypeScript overlay, invokes the selected native compiler, and maps diagnostics back to the original source. Svelte errors and warnings come from the native lint pass or an optional JavaScript compiler bridge, and CSS diagnostics from a bundled copy of the language service svelte-check uses.

| Crate | Responsibility |
| --- | --- |
| [`parser`](./crates/parser) | Parse Svelte source into an AST. |
| [`analyze`](./crates/analyze) | Analyze runes, props, events, bindings, and scope. |
| [`emit`](./crates/emit) | Generate the TypeScript overlay and rewrite imports. |
| [`svn-lint`](./crates/svn-lint) | Produce Svelte compiler errors and warnings in Rust. |
| [`svelte-compiler`](./crates/svelte-compiler) | Bridge to the project's `svelte/compiler` through persistent Bun/Node workers. |
| [`typecheck`](./crates/typecheck) | Manage the overlay, compiler invocation, incremental cache, and diagnostic mapping. |
| [`enhance`](./crates/enhance) | Add checks beyond upstream tsgo mode. |
| [`core`](./crates/core) | Share spans, diagnostics, position maps, and tsconfig types. |
| [`cli`](./crates/cli) | Handle flags, file discovery, output, and exit codes. |

Script and template-expression syntax errors come from [`acorn-rs`](https://github.com/harshmandan/acorn-rs), a separate crate that ports acorn and acorn-typescript so the errors match Svelte's parser exactly.

## Contributing

See [CONTRIBUTING.md](./CONTRIBUTING.md) for setup, tests, and parity requirements, and the [changelog](./CHANGELOG.md) for release history.

## Acknowledgments

- [`svelte2tsx`](https://github.com/sveltejs/language-tools/tree/master/packages/svelte2tsx) and [`svelte-check`](https://github.com/sveltejs/language-tools/tree/master/packages/svelte-check), whose output and flags we match.
- [TypeScript 7](https://devblogs.microsoft.com/typescript/announcing-typescript-7-0/), the native compiler that does the type checking.
- [tsrs](https://github.com/oxc-project/tsrs), the Rust port of the TypeScript 7 checker.

## License

[MIT](./LICENSE)
