<div align="center">

  <img src="./svelte-check-native.webp" alt="svelte-check-native" width="300" />

  <h1>svelte-check-native</h1>

[![version](https://img.shields.io/npm/v/svelte-check-native.svg)](https://www.npmjs.com/package/svelte-check-native)
[![downloads](https://img.shields.io/npm/dm/svelte-check-native.svg)](https://www.npmjs.com/package/svelte-check-native)

</div>

Fast CLI type checking and linting for **Svelte 4, Svelte 5, and SvelteKit**, written in Rust and powered by TypeScript 7's native compiler.

It reports everything `svelte-check` reports: TypeScript errors, Svelte compiler errors and warnings (accessibility, runes, unused CSS selectors and the rest), and CSS diagnostics for `<style>` blocks.

Use it in place of `svelte-check` in check scripts, CI, and pre-commit hooks. It supports familiar flags and output formats, with [compatibility differences](#compatibility) documented below.

[Performance](#performance) · [Quick start](#quick-start) · [Compatibility](#compatibility) · [Configuration](#configuration) · [Troubleshooting](#troubleshooting) · [Contributing](./CONTRIBUTING.md)

## Performance

Recorded on a SvelteKit + TypeScript monorepo app with **1,206 `.svelte` files** (1,357 checked files with its SvelteKit route modules).

| Tool | Cold | Nothing changed | After an edit | Errors / warnings / files with problems |
| --- | ---: | ---: | ---: | ---: |
| **svelte-check-native** | **2.1 s** | **0.07 s** | **1.8 s** | 7 / 53 / 25 |
| **svelte-check-native (tsrs)** | **1.7 s** | **0.07 s** | **1.1 s** | 7 / 53 / 25 |
| svelte-check | 25.7 s | 27.7 s | 27.0 s | 7 / 53 / 25 |
| svelte-check --tsgo | 12.0 s | 11.7 s | 11.7 s | 7 / 53 / 25 |

Benched on M1 Pro with 8 CPU. svelte-check-native (built from `main` after `1.15.0`; median of nine runs) type-checks with TypeScript `7.1.1-rc`, and tsrs `7.1.0-rc.1` is pinned to the same TypeScript. svelte-check `4.7.8` (mean of two runs) uses the project's TypeScript `6.0.2`, and with `--tsgo` the project's `@typescript/native-preview` `7.0.0-dev.20260618.1`. The project is on svelte `5.55.4`. Every tool reports all three diagnostic sources: TypeScript, Svelte and CSS.

A run with nothing changed since the last one prints that run's stored results instead of checking again.

```sh
svelte-check-native --tsconfig tsconfig.svn-parity.json
```

The monorepo's `tsconfig.json` sets `composite: true`. With `incremental` off, which is how svelte-check type-checks, TypeScript then stops at error TS6379 and checks nothing. So every tool is benchmarked against `tsconfig.svn-parity.json`, which extends it with `composite`, `incremental` and declaration output turned off ([the recipe](./scripts/parity-rigs.json)).

See the [benchmark script](./scripts/bench.mjs) for the cold, nothing-changed (`warm`), and single-file-edit scenarios.

## Quick start

Install the checker and TypeScript in your existing Svelte project. Like `svelte-check --tsgo`, it needs TypeScript 5 or 6 as `typescript` and runs TypeScript 7 installed next to it:

```sh
npm install -D svelte-check-native typescript@~6 @typescript/native@npm:typescript@7
npx svelte-check-native --workspace .
```

Supported TypeScript 7 versions are the 7.x releases (`typescript@7`, currently 7.0) and the 7.1 release candidate (`typescript@rc`):

```sh
npm install -D @typescript/native@npm:typescript@rc
```

TypeScript 7 can also come from [tsrs](#faster-type-checking-with-tsrs), used when none is installed as `@typescript/native`.

With TypeScript 7.1 or higher as `typescript`, the checker runs svelte-check's [experimental TypeScript 7 mode](#experimental-typescript-7-mode) instead. TypeScript 7.0 as `typescript` runs in neither mode and fails, as svelte-check does.

Replace `svelte-check` in your `package.json` check script, keeping your supported flags. For example:

```json
{
  "scripts": {
    "check": "svelte-check-native --workspace ."
  }
}
```

Then run `npm run check` locally or in CI. A `tsconfig.json` or `jsconfig.json` is required.

### Faster type checking with tsrs

[tsrs](https://github.com/oxc-project/tsrs) is a Rust port of the TypeScript 7 checker. In benchmarks on two SvelteKit apps (1,124 and 1,357 checked files) with tsrs `7.1.0-rc.1`, its type-check step ran **2× faster** with **2.3–2.5× less peak memory** than the TypeScript `7.1.1-rc` build it is pinned to, with identical diagnostics.

```sh
npm install -D tsrs
SVN_ENGINE=tsrs npx svelte-check-native --workspace .
```

It uses its own pinned TypeScript version, so results can differ from your installed version. Supported platforms: macOS arm64 and Linux x64/arm64 (glibc and musl). Without `SVN_ENGINE`, tsrs is used when no TypeScript 7 is installed as `@typescript/native`; with `SVN_ENGINE=tsrs` it is the only engine tried, and a missing tsrs fails without falling back. `TSGO_BIN` takes precedence.

### Experimental TypeScript 7 mode

svelte-check's TypeScript 7 mode lets TypeScript 7.1 read Svelte files itself, through a content mapper, instead of type-checking generated files. Our Rust emitter is the content mapper. Like svelte-check's, the mode is experimental and still being ported.

It turns on by itself when TypeScript 7.1 or higher (the release candidate included) is installed as `typescript`:

```sh
npm install -D svelte-check-native typescript@rc
```

With TypeScript 5 or 6 as `typescript` and TypeScript 7.1 as `@typescript/native`, select it with `--experimental-ts7`.

The tsconfig that includes your Svelte files needs a `contentMappers` entry, at the top level next to `compilerOptions`:

```json
{
  "compilerOptions": {},
  "contentMappers": [{ "package": "@sveltejs/ts-content-mapper", "extensions": [".svelte"] }]
}
```

The checker uses its own mapper in place of that package, so you don't need to install it (svelte-check itself needs it installed). The mode supports Svelte 5 only.

## Compatibility

The project targets parity with [`svelte-check`](https://www.npmjs.com/package/svelte-check) diagnostics and CLI behavior. It is a command-line checker; editor integration and formatting are outside its scope.

| Feature or flag | Behavior |
| --- | --- |
| Svelte 4 and Svelte 5 | Supported, including SvelteKit projects. |
| TypeScript engine | TypeScript 7 (a 7.x release or the 7.1 release candidate) as `@typescript/native`, or tsrs, next to TypeScript 5 or 6 as `typescript`; `--tsgo` is accepted for compatibility. TypeScript 7.1+ as `typescript` selects the experimental TypeScript 7 mode. |
| Svelte errors and warnings | Native Rust pass by default, covering the template, the scripts and the `<style>` block. Use `--svelte-warnings bridge` to run your installed `svelte/compiler`. |
| `--watch`, `--preserveWatchOutput` | Unsupported. Use an external watcher such as [watchexec](https://github.com/watchexec/watchexec). |
| `--no-tsconfig` | Unsupported. A tsconfig or jsconfig is required. |
| CSS diagnostics | The checks svelte-check runs on each `<style>` (vscode-css-languageservice), from a bundled copy of the same code, on `bun` or `node`. Without a JavaScript runtime they are skipped with a note. `--diagnostic-sources` without `css` turns them off. |
| `--incremental` | Opt-in, as in upstream. See [cache troubleshooting](#troubleshooting). |

Run `npx svelte-check-native --help` for the full CLI reference.

### Exit codes

| Code | Meaning |
| --- | --- |
| `0` | No errors, and no warnings when `--fail-on-warnings` is set. |
| `1` | Errors found, warnings with `--fail-on-warnings`, or the TypeScript compiler was missing or did not complete. |
| `2` | Invocation error, such as an invalid flag or missing tsconfig. |

## Configuration

### Additional flags

| Flag | Purpose |
| --- | --- |
| `--svelte-warnings <native\|bridge>` | Select the native warning pass (default) or the JavaScript compiler bridge. |
| `--timings` | Show wall-clock timings for each phase. |
| `--debug-paths` | Print resolved compiler and runtime paths, then exit. |
| `--tsgo-version` | Print the resolved compiler path and version, then exit. |
| `--tsgo-diagnostics` | Print compiler performance and memory statistics. |
| `--emit-ts` | Print the generated TypeScript for each file, then exit. |
| `--include-suggestions` | Include unused-code and deprecation hints, hidden by default. |
| `--disable-enhance` | Disable additional checks that intentionally differ from upstream tsgo mode, such as missing `.svelte` imports. |

### Environment variables

| Variable | Purpose |
| --- | --- |
| `TSGO_BIN` | Override compiler discovery with an absolute path to a native `tsc`/`tsgo` binary or JavaScript wrapper. Takes precedence over `SVN_ENGINE`. |
| `SVN_ENGINE=tsrs` | Opt into the [tsrs engine](#faster-type-checking-with-tsrs). |
| `SVN_DISABLE_REPLAY` | Always run the full check. By default a run with nothing changed since the last one prints that run's stored results. |
| `SVN_BRIDGE_WORKERS` | Set the `svelte/compiler` worker count. Defaults to half the cores, capped at 8; uses performance-core count on Apple Silicon. |
| `SVN_DISABLE_ENHANCE` | Disable the additional checks described under `--disable-enhance`. |
| `CLAUDECODE=1` | Default to `machine` output when running from Claude Code, matching upstream. |
| `NO_COLOR` / `FORCE_COLOR` | Disable or force colored output. |

### Android (Termux)

`svelte-check-native`'s `linux-arm64` binary is static, so it installs
and runs on Android too. TypeScript 7 doesn't publish an Android
build, so npm skips its native compiler there. Its `linux-arm64` build
runs fine on Android; install it explicitly:

```sh
npm i -D --force @typescript/typescript-linux-arm64@<your typescript version>
```

Or point `TSGO_BIN` at any Linux arm64 `tsc`/`tsgo` binary.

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

### TS2321: “Excessive stack depth”

If this comes from your own types, check for a `UnionToRecord<T>` that round-trips through `UnionToTuple<T>[number]`. Iterating `T` directly in the mapped-type key can avoid the issue.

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

- [`svelte2tsx`](https://github.com/sveltejs/language-tools/tree/master/packages/svelte2tsx)
  / [`svelte-check`](https://github.com/sveltejs/language-tools/tree/master/packages/svelte-check)
  — transpiler + CLI whose output shape and flags we
  match. The `.v5` fixture corpus from `svelte2tsx` is our parity gate.
- [TypeScript 7](https://devblogs.microsoft.com/typescript/announcing-typescript-7-0/)
  — the native compiler that does the actual type-checking.
- [tsrs](https://github.com/oxc-project/tsrs) — Rust port of the
  TypeScript 7 checker, supported as an opt-in engine.

## License

[MIT](./LICENSE)
