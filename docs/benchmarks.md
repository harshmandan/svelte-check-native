# Benchmarks

The numbers in the [README](../README.md#performance) were recorded on a SvelteKit + TypeScript monorepo app with 1,206 `.svelte` files (1,357 checked files with its SvelteKit route modules).

| Tool | Cold | Nothing changed | After an edit | Errors / warnings / files with problems |
| --- | ---: | ---: | ---: | ---: |
| **svelte-check-native** | **2.1 s** | **0.07 s** | **1.8 s** | 7 / 53 / 25 |
| **svelte-check-native (tsrs)** | **1.7 s** | **0.07 s** | **1.1 s** | 7 / 53 / 25 |
| svelte-check | 25.7 s | 27.7 s | 27.0 s | 7 / 53 / 25 |
| svelte-check --tsgo | 12.0 s | 11.7 s | 11.7 s | 7 / 53 / 25 |

## Setup

Benched on M1 Pro with 8 CPU. svelte-check-native (built from `main` after `1.15.0`; median of nine runs) type-checks with TypeScript `7.1.1-rc`, and tsrs `7.1.0-rc.1` is pinned to the same TypeScript. svelte-check `4.7.8` (mean of two runs) uses the project's TypeScript `6.0.2`, and with `--tsgo` the project's `@typescript/native-preview` `7.0.0-dev.20260618.1`. The project is on svelte `5.55.4`. Every tool reports all three diagnostic sources: TypeScript, Svelte and CSS.

A run with nothing changed since the last one prints that run's stored results instead of checking again.

```sh
svelte-check-native --tsconfig tsconfig.svn-parity.json
```

The monorepo's `tsconfig.json` sets `composite: true`. With `incremental` off, which is how svelte-check type-checks, TypeScript then stops at error TS6379 and checks nothing. So every tool is benchmarked against `tsconfig.svn-parity.json`, which extends it with `composite`, `incremental` and declaration output turned off ([the recipe](../scripts/parity-rigs.json)).

See the [benchmark script](../scripts/bench.mjs) for the cold, nothing-changed (`warm`), and single-file-edit scenarios.

## Scenarios

- **Cold**: the caches are wiped before the run.
- **Nothing changed**: the run after a completed run, with no file touched (`warm` in the script).
- **After an edit**: one component gets a real content change before the run, restored afterwards.

## tsrs against TypeScript 7

On two SvelteKit apps (1,124 and 1,357 checked files), the type-check step alone, run on the same generated program: tsrs `7.1.0-rc.1` took 0.52 s and 0.77 s against 1.03 s and 1.53 s for TypeScript `7.1.1-rc`, with peak memory of 527 MB and 644 MB against 1,228 MB and 1,581 MB. Diagnostics were identical.
