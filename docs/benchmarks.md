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

The generated-file mode measured here replays stored results on unchanged runs.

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

## TypeScript 7.1 mapper mode

The baseline at `3a01b650` could start TypeScript before the config finished and reuse an entire previous run. Both shortcuts could hide errors. The revised checker waits for configs, evaluates them on every invocation and runs TypeScript even when the files from the previous run appear unchanged.

| Scenario | Minimal config, before → after | Change | Vite, before → after | Change |
| --- | ---: | ---: | ---: | ---: |
| Cold | 134 → 160 ms | +26 ms | 316 → 375 ms | +59 ms |
| Unchanged | 8 → 162 ms | +154 ms | 8 → 375 ms | +367 ms |
| One component edited | 123 → 160 ms | +37 ms | 129 → 361 ms | +232 ms |
| Cold with `--incremental` | 142 → 169 ms | +27 ms | 323 → 406 ms | +83 ms |
| Unchanged with `--incremental` | 8 → 143 ms | +135 ms | 8 → 388 ms | +380 ms |
| One component edited with `--incremental` | 112 → 150 ms | +38 ms | 112 → 380 ms | +268 ms |

The largest increase is on unchanged runs. The baseline skipped both config execution and TypeScript. After a one-file edit, the baseline could still reuse the previous config. Reloading Vite makes that difference more visible. TypeScript's incremental checking alone did not consistently reduce the total time on this fixture.

These are median wall times for seven rounds after one warm-up, alternating release binaries on an Apple M1 Pro with Node 26.13.1, TypeScript 7.1.2 and Svelte 5.60.2. Both binaries checked 595 files with zero errors or warnings.

The [benchmark](../scripts/bench-mapper.mjs) generates 500 small components. One variant loads an empty Svelte config. The other loads Vite 8.0.8 with `@sveltejs/vite-plugin-svelte` 7.0.0. Both simulate the synced SvelteKit 3.5.3 directory layout that triggered the old optimization. Neither runs a Kit sync. Cold runs clear the checker cache, leaving the OS file cache intact.

Build the baseline and revised binaries separately. From the revised checkout with root and `scripts/upstream-ts7` dependencies installed, run

```sh
node scripts/bench-mapper.mjs /path/to/baseline target/release/svelte-check-native
BENCH_VITE=1 node scripts/bench-mapper.mjs /path/to/baseline target/release/svelte-check-native
```
