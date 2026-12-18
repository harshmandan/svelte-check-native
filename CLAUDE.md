# Working conventions for Claude Code / AI-assisted contributions

This file is loaded into every Claude Code session in this repo. Read
`README.md` for the public-facing overview, and `notes/` (gitignored)
for open work (`notes/OPEN.md`), the bench rigs and their numbers
(`notes/BENCH.md`), deferred items (`notes/DEFERRED.md`), the decision
log with the approaches that failed (`notes/HISTORY.md`), the map from
upstream's files to ours (`notes/PORT_MAP.md`), the parity strategy
(`notes/PARITY_TESTING_PLAN.md`), and how the language-server fixtures
are measured against svelte-check (`notes/LS_CONVERGENCE.md`). This
file is the shorter "rules of engagement" layer on top of all of them.

## Project at a glance

- **Goal:** a CLI-only type checker for Svelte projects, written in
  Rust, powered by tsgo. Drop-in replacement for upstream `svelte-check`
  on the CLI surface (same flags, same output formats, same exit codes,
  same `<N> FILES` denominator).
- **Svelte 4 and Svelte 5 are both supported in the generated-source
  mode** (TypeScript 7.0). Svelte-4 surface features (`export let`,
  `$:`, `on:event`, `<slot>` / named slots, `createEventDispatcher`,
  `bind:` on components, renamed exports) all shipped in the v0.2
  parity push. Parity gate there: a 1000-file mid-migration SvelteKit
  workspace type-checks clean, tying upstream `svelte-check --tsgo` at
  0 real errors. The TypeScript 7.1 mode is Svelte 5 only, as
  upstream's is.
- **No bundled TypeScript.** We discover the user's install in
  `node_modules`, with svelte-check 4.8.1's version switch for `--tsgo`
  (`crates/typecheck/src/ts_version.rs`), which every run of ours is.
  TypeScript 7.1+ selects the TypeScript 7.1 mode (content mappers,
  experimental as upstream's is — see `docs/typescript-7-mode.md` and
  `notes/PORT_481.md`): as `typescript`, or, next to TypeScript 5/6, as
  the first of `@typescript/native`, `@typescript/native-preview` and
  `tsrs` that is installed. When that first one is TypeScript 7.0 the
  generated-source mode runs instead, with it as the engine — never
  `typescript` itself. TypeScript 7.0 as `typescript` fails, as
  upstream does. There is no flag for the mode (`--experimental-ts7`
  is gone upstream and here). Platform-native binaries win over JS
  wrappers within each package. `TSGO_BIN` env var is the override: it
  skips the switch and runs the generated-source mode with that
  compiler, which is how the suites written for that mode run here
  (`crates/cli/tests/support/mod.rs`). `SVN_ENGINE=tsrs` asks for tsrs
  alone. This repo installs `typescript@6` plus TypeScript 7.1.2 as
  `@typescript/native`, so a plain run in it is the TypeScript 7.1
  mode.
- **Upstream submodule:** `language-tools/` is a pinned submodule of
  `sveltejs/language-tools` — used as the source of truth for upstream's
  CLI behavior, the 75 `.v5` test fixtures from `svelte2tsx` that form
  our parity gate, and the `isKitFile` / `findFiles` algorithms whose
  output we mirror byte-for-byte.
- **Strictness:** We are not stricter or lax-er than the upstream. The
  goal of this project is to remain at parity with upstream. Not
  compete with it. Parity means same errors, same warnings and same
  number of problematic files.

## Scope discipline (repeated here because it's easy to forget)

Out of scope — do NOT implement:

- LSP server / editor integration
- Autocomplete, hover, go-to-definition, rename, code actions
- Watch mode (use `watchexec` externally)
- tsc fallback (tsgo only)
- Formatting
- Our own CSS lint rules. svelte-check's `css`/`scss`/`less` diagnostics
  (svelte-language-server's CSS plugin, vscode-css-languageservice) ARE
  reported, by running that code itself: `scripts/css-validate` bundles
  the submodule's plugin code with the pinned library versions into
  `crates/svelte-compiler/src/css_validate.mjs`, run on bun/node and
  cached (`crates/cli/src/css_validate.rs`). Never port its rules; bump
  the pins and rebuild with the submodule.

Svelte-4 compat isolated: every Svelte-4-specific helper goes under
`crates/*/src/svelte4/` with a `// SVELTE-4-COMPAT` marker at each
callsite. When Svelte 4 is officially retired the removal is
mechanical — delete the submodule and grep for the marker.

**tsgo-mode enhancements isolated (`crates/enhance`).** Some checks the
default `svelte-check` produces are impossible for the `--tsgo` command
surface we otherwise mirror, because tsgo (driven as a subprocess) can't
have its module resolution customised — the upstream maintainer states
this directly on `sveltejs/language-tools#2733` ("no way for us to alter
the module resolution to resolve Svelte files"). The canonical example:
a missing `.svelte` import. The default engine reports `TS2307`; the
`--tsgo` path can't, because svelte's own `declare module '*.svelte'`
wildcard resolves every `.svelte` specifier (including missing ones) to
`any` and swallows the error. Where we choose to match the **default**
`svelte-check` rather than the reduced `--tsgo` surface, the logic lives
in the isolated `svn-enhance` crate (`crates/enhance`) and every callsite
in the core pipeline carries a `// TSGO-ENHANCEMENT` marker (the analogue
of `// SVELTE-4-COMPAT`). These are temporary: once TypeScript 7.x ships
a stable Go resolution API and upstream `--tsgo` resolves `.svelte`
natively, removal is mechanical — delete `crates/enhance`, drop the
`svn-enhance` dependency, and grep the marker to remove the callsites.
Nothing in the core crates depends on that crate's types (it returns a
neutral `EnhancementDiagnostic` the CLI lifts into `CheckDiagnostic`), so
it stays cleanly excisable. Do NOT scatter these divergences into the
core crates — they go in `crates/enhance`, marked. A runtime kill-switch
(`--disable-enhance` flag / `SVN_DISABLE_ENHANCE` env var) turns the whole
layer off without recompiling — a safety valve since it diverges from
upstream. One enhancement is opt-in instead (`--external-components` /
`SVN_EXTERNAL_COMPONENTS`): typing the components imported from other
workspace packages. It makes TypeScript check their props at every use,
which cost 8.5s of an 11.4s run on one monorepo, so a plain run leaves
them as `--tsgo` does. One enhancement lives outside that crate because it is overlay
plumbing: the `$types.d.ts` mirror (`crates/typecheck/src/kit_types_mirror.rs`),
which types a route's `data` through a JavaScript `+page.js` /
`+layout.js` load function as the default engine does (`--tsgo` reads
the untyped source and leaves `data` loose). It carries the marker and
is switched by `CheckSession::set_typed_route_data`, off under
`--disable-enhance`. Resolution for the missing-import check is delegated to
`oxc_resolver` (real `tsconfig` `paths` + node_modules + `exports`), never
hand-rolled; it covers relative, aliased (`$lib`), and bare specifiers,
static and dynamic (`import()`). Because `oxc_resolver` can't see TS
`declare module` ambients, the crate scans the workspace for a
user-authored `declare module '*.svelte'` and disables itself if one
exists (the default engine keeps user wildcards, so firing there would be
a false positive).

## One cargo at a time

**Never start a cargo command while another is still running.** Not in a
background job, not in a second pane, not "just a quick `cargo build
--release` while the tests run."

This is the single most common way a session goes wrong, and it is
expensive: a `cargo test --workspace` that takes 29 seconds on a quiet
machine took **574 seconds** with a concurrent release build competing for
cores. Nothing was recompiled and no lock was contended — the test
binaries were simply starved. Pure-Rust unit-test binaries that finish in
0.00s took 25-30 seconds each. See `TEST-SPEED.md` (gitignored) for the
line-by-line attribution.

The release profile is the worst offender: `lto = "thin"` with
`codegen-units = 1` pins all cores for minutes.

**Cargo runs through `scripts/ct`.** A PreToolUse hook rewrites plain
`cargo ...` into it automatically, so this holds without anyone
remembering — but invoke it directly when writing scripts or CI, which
the hook does not cover. The hook touches only single-line commands:
a multiline input (a heredoc, a `git commit -F -` body) is left
entirely alone, because a line-by-line rewrite once corrupted heredoc
text — so in multiline scripts write `ct` yourself; ct's pre-spawn
wait still backstops an unwrapped run from the other side:

```sh
scripts/ct test --workspace
scripts/ct clippy --workspace --all-targets -- -D warnings
CT_WAIT=1 scripts/ct test        # queue behind an active run instead of refusing
```

It takes an exclusive lock, so concurrent runs serialise instead of
competing: with `CT_WAIT=1` (which the hook sets) a second run queues
behind the first; without it, it refuses with exit 75. Verified with
three simultaneous runs — two queued, all three completed, exit 0. It runs cargo in its own process group and kills that group on
EXIT/INT/TERM/HUP, so ctrl-c or a closed terminal takes the build with it.

**A ct run narrates itself.** A queued run and a slow one look identical
from outside — both are just silence — so ct says which it is, on
stderr as it happens and in `.ct.log` (gitignored) permanently. Every
run logs the job it took the lock for, who it queued behind and for how
long, a heartbeat every `CT_HEARTBEAT` seconds (default 20) naming the
processes actually burning time, and a closing summary splitting the
wall clock into queued-vs-ran plus the busiest processes it sampled.
The summary is written on ctrl-c and kill too, not only on clean exit:

```sh
scripts/ct status        # who holds the lock now + the recent trail
scripts/ct status -f     # follow it live from another terminal
CT_QUIET=1 scripts/ct …  # log only, nothing on stderr
```

**`scripts/ct sweep` clears the build directory by reachability.**
Cargo never removes anything from `target/`, and on macOS the dev and
test profiles used to leave one `.rcgu.o` per codegen unit beside the
binary referencing it — 552,838 files and 15GB here before it was
noticed. That is a wall-clock problem, not a disk one: the first run of
a newly linked binary blocks while its directory is scanned, and the
cost scales with the sibling count (0.2s empty, 0.7s at 19k, 21.6s at
552k), paid once per freshly linked test binary. `split-debuginfo =
"packed"` in the workspace profiles stops new objects accumulating; the
sweep removes what is already there and the stale libraries beside it:

```sh
scripts/ct sweep --dry-run   # report, delete nothing
scripts/ct sweep             # unreferenced codegen objects (no build needed)
scripts/ct sweep --deep      # also artifacts cargo no longer claims (41GB here)
```

Reachability, never age: a binary's debug map names the exact objects it
needs, so an object belonging to a crate untouched for months is kept
while this morning's dead generation goes. The default pass never
deletes an object any present binary references; `--deep` runs a probe
build so cargo itself names the current artifacts, and anything it did
not cover rebuilds next time. That pass is the one that frees disk: every
relink leaves the previous executable and its `.dSYM` bundle behind,
about 45GB of them here after a month. Both passes abort rather than delete if
their evidence comes back empty — a product that names no objects is a
failed read, not an empty result.

Two traps for agents specifically. Piping ct's output through a filter
(`scripts/ct test 2>&1 | grep …`) discards the narration along with
everything else it doesn't match — read `.ct.log` instead of
re-running. And `cargo test` stops at the first failing test binary, so
a red workspace finishes in seconds while a fully green one runs every
suite; a run getting *slower* after a fix usually means it is now
getting further, not that ct is stuck. `scripts/ct status` tells the
two apart in one command.

And — the case that matters for agents — if the session is SIGKILLed or
the connection drops, no trap can run, so cleanup cannot depend on the
dead run performing it. A dead session's processes reparent to launchd,
so "ppid 1 + working directory inside this repo" identifies a true
orphan with certainty (a live agent's build always has a live parent
shell). Every ct start sweeps and kills exactly those, then discards
any lock whose recorded owner is gone. Verified: SIGKILLing the
wrapper mid-run left a stale lock and a ppid-1 orphan; the next
`scripts/ct` reaped the orphan, dropped the lock, and proceeded clean.

Nothing with a live parent is ever killed — a job you started yourself
elsewhere is only waited on, for as long as its shell lives.

**Your own terminal.** The hook only sees commands an agent runs through
its Bash tool, so a `cargo` you type yourself bypasses the lock. `ct`
compensates from its side: before spawning, it looks for any live
heavy job — cargo, tsgo, a svelte-check run (the native binary by
name, upstream's node-driven default engine by argv) — whose working
directory is inside this repo and waits for it (refuses with exit 75
without `CT_WAIT`) instead of piling on. Nothing to install, nothing
on PATH. A hand-started job is only ever waited on, never killed.
Orphans that ignore TERM are escalated to KILL after three passes, so
the sweep can never stall the run behind a process it just condemned.

**Heavy non-cargo jobs go through the same lock.** The lock guards
CORES, not cargo specifically: a bench sweep, an upstream `svelte-check`
comparison, or a standalone tsgo run starves a test suite exactly the
way a second cargo does — a warm 30s `cargo test --workspace` was last
measured at ~10 minutes while a 7000-file upstream comparison ran
beside it, with no second cargo anywhere. Exec mode routes them
through the same lock:

```sh
CT_WAIT=1 scripts/ct exec node scripts/bench.mjs --target bench/foo
CT_WAIT=1 scripts/ct exec ./node_modules/.bin/svelte-check --tsgo
```

This holds without discipline the same two ways the cargo rule does:
the PreToolUse hook rewrites direct agent invocations of
`svelte-check-native` / `svelte-check` / `tsgo` / `node …bench.mjs`
into `ct exec` automatically, and ct itself waits for any such process
already running in the repo before spawning. The hook cannot see a
binary held in a shell variable (`"$TSGO" -p …`) — write `ct exec`
yourself in scripts and for variable-held paths. Quick one-file probes
(a single `tsgo -p` on a fixture, diff-emit on one component) don't
need it; sustained multi-file sweeps do.

CI needs nothing: each workflow runs on its own fresh runner with its own
target directory, so there is no contention to serialise.

Symptoms that this is happening rather than a real slowdown:

- `user + sys` far below `real` in `/usr/bin/time -p` output.
- Unrelated test binaries all inflated by a similar amount.
- `cargo` printing `Blocking waiting for file lock on build directory`
  (that one is the same-target-dir case, which adds waiting on top).

Do not go looking for compiler flags, linkers, or runner changes until
`pgrep` comes back empty. Every "the build is slow" theory tested here —
`lld`, `split-debuginfo`, Rosetta — turned out to be already-true or
no-op on this machine.

## Commit-and-continue

- **Commit after every meaningful local step,** even if code is broken or
  tests are red. Commits are restore points, not polished artifacts.
- **Never `git push` without explicit user confirmation** each time.
  Session-level approval does not carry over to future sessions or
  branches.
- Prefer small, frequent commits over large "clean" ones. A half-working
  snapshot is always more valuable than no snapshot.
- Commit message style: imperative mood, lowercase, one concise line.
  Body optional; include when the "why" isn't obvious from the diff.

## Style & quality bar

- **Rust edition 2024, MSRV 1.98.** Both are set once in the workspace
  `Cargo.toml`; every crate picks them up with `edition.workspace = true`
  / `rust-version.workspace = true`, so a bump is a one-line change at
  the root. Nothing in CI enforces the MSRV — when a dependency bump
  lands, check the new crates' own `rust-version` against ours rather
  than trusting a green build on whatever toolchain the runner has.
- `cargo fmt` clean. `cargo clippy --workspace --all-targets -- -D warnings`
  clean. `cargo test` — the scoreboard count must be monotonically
  non-decreasing per commit.
- **rustfmt version drift:** a rustfmt newer than the one that
  formatted this repo reflows ~17 untouched files (line rewrapping,
  trailing commas; editing a `lib.rs` also recurses into sibling
  module files). Never run bare `cargo fmt` / `cargo fmt --all` unless
  your rustfmt reproduces the committed formatting exactly. Format
  only the files you edited (`rustfmt --edition 2024 <file>`), then
  `git checkout --` any collateral reflow in files you didn't
  substantively change — `git status` must show only intended files
  before committing. If unsure whether a stray diff is formatter
  churn, revert it and re-run your rustfmt from clean HEAD: a
  byte-identical regenerated diff proves it's formatter-only.
- No `unwrap()` / `expect()` in library code except with a clear
  invariant comment. Binary entry points (`main.rs`) may use
  `anyhow::Result` and propagate. Test code may use both freely (it's
  supposed to panic loudly on unexpected states).
- No `TODO:` / `FIXME:` comments checked in without a tracking task
  somewhere (issue, PR description, or local `ROADMAP.md`). Scratch
  TODOs belong in a working branch, not main.

## Architecture rules

1. **No character-level scanners for embedded JS/TS.** Use `oxc_parser`
   and walk the AST. Hand-rolled destructuring/expression scanners are
   fragile by construction; an AST-level pattern match makes whole
   classes of bug categorically impossible.

1a. **Every Statement walker uses `crates/analyze/src/ast_walk.rs`'s
   `walk_statement_descend`.** Hand-rolled `match Statement::*`
   recursion across N walkers is the exact bug class the parity plan's
   P3 closed (see `notes/PARITY_TESTING_PLAN.md`). Pre-P3 every code
   review round added a missing `Statement::ExportNamedDeclaration` /
   `IfStatement.test` / for-init-VarDecl arm to seven walkers in
   parallel. The shared visitor enforces a single source of truth, and
   `WalkNode`'s match exhaustiveness fails the compiler when oxc adds
   a Statement variant we haven't decided on. Same discipline on the
   expression side: `collect_function_body_stmts`'s match enumerates
   every `Expression` variant explicitly (no `_ => {}` fallback).
   `slot_attr_rewrite::walk_statement_for_value_rewrite` and
   `collect_hoisted_in_stmt` retain custom shape (scope-bracketed
   shadow-stack management) but their Statement matches are still
   exhaustive — the compiler enforces the rule even when the visitor
   isn't a fit.

2. **Two-phase transformer.** Phase 1 (analyze) produces a set of
   per-concern structs that Phase 2 (emit) reads read-only. Never
   mutate these during emit. Never register new names during emit.

   Analyze outputs today: `PropsInfo` (props.rs, mirrors upstream
   `ExportedNames.ts`), `TemplateSummary` (walker.rs, includes
   `SlotDef[]` for the slot-let port), `VoidRefRegistry` (see rule #3),
   plus free-function helpers — store/binding accumulators
   (`collect_top_level_bindings`, `find_store_refs`,
   `find_template_refs`, `collect_typed_uninit_lets`) and the
   event-dispatcher concern in events.rs (mirrors upstream
   `ComponentEvents.ts` / `event-handler.ts`:
   `find_dispatched_event_names`,
   `collect_inline_typed_dispatcher_member_names`,
   `find_dispatcher_event_type_sources`). Props and events stay in
   separate files because a component can have either, both, or neither.
   Shared infrastructure: `crates/analyze/src/ast_walk.rs` —
   `walk_statement_descend` + `WalkNode` enum is the canonical
   Statement descent; `collect_function_body_stmts` is the canonical
   Expression descent. See rule #1a.
   Props and the template summary are passed to emit as separate
   arguments rather than wrapped in one bundle — don't invent a
   centralising struct (or placeholder fields) with no reader. Should a
   concern gain a second consumer that needs several outputs up-front, a
   shared semantic-model struct can graduate then.

3. **Single source of truth for synthesized-name registry.** Every name
   the emit crate creates (template-check wrapper, action attrs, bind
   pairs, store aliases, prop locals) is registered once and emitted
   in one consolidated `void (...)` block. No per-feature `void <name>;`
   sprinkling.
4. **One canonical `TsConfig` struct.** In `crates/core/`. Used by both
   CLI config resolution and the overlay builder. No parallel
   JSON-reading shortcuts.
5. **Pre-allocated buffers.** Estimate output size from AST, allocate
   `Vec<u8>::with_capacity(n)` once. Use `write!` macro, not `format!`
   - `push_str`.
6. **Synthesized-name prefix:** `__svn_*`. Used for every name the emit
   crate creates so they're trivially distinguishable from user code in
   diagnostics.

   **When a helper mirrors a specific upstream `__sveltets_2_*` (same
   TS-level contract), declare BOTH names in our shim, aliased to the
   same type.** Our emit-side keeps using `__svn_*` everywhere; the
   upstream-named declaration exists only so that overlay-diff tools
   (`scripts/diff-emit.mjs`) can resolve the symbol on either side
   without manual name translation. This was a miss in the original
   rename — the rename happened in the same change as the
   VoidRefRegistry introduction, so the diffability cost wasn't
   surfaced separately. Don't repeat it for new helpers.

   When this applies: any new helper that maps 1:1 to an upstream
   `__sveltets_2_X` (or `$$_X`) function — e.g. a future
   `__sveltets_2_ensureSomething` lands upstream, our shim declares
   both `__sveltets_2_ensureSomething` and `__svn_ensure_something` as
   aliases of the same type. When this does NOT apply: helpers we
   invented that have no upstream equivalent (`__svn_ensure_action`,
   `__svn_each_items`, etc.) — single declaration, our prefix only.
7. **Component instantiations emit as `new $$_CN({target, props})`
   through the `__svn_ensure_component` wrapper.** Each `<Comp ...>`
   emits as:

   ```ts
   { const __svn_CN = __svn_ensure_component(Comp);
     const __svn_inst_N = new __svn_CN({ target: __svn_any(), props: { ... } });
     __svn_inst_N.$on("click", handler);  // one per on:event directive
   }
   ```

   The intermediate `const __svn_CN = ...` is load-bearing — it's
   what lets TS bind generic components' `<T>` at the `new` site
   against concrete prop values. Dropped local → `T` resolves to
   `unknown` and snippet arrows fire implicit-any.

   `__svn_inst_N` (the instance local) is hoisted only when needed
   downstream — any of: an `on:event` directive (`$on(...)`),
   `bind:this={x}` (assignment to user variable), or a slot-let
   consumer wrapper that needs the parent's `$$slot_def[name]`.
   `$on`'s signature (`handler: (...args: any[]) => any`) gives the
   arrow contextual typing so `({detail}) => …` destructures without
   implicit-any.

   A TypeScript overlay's default export takes one of three shapes,
   chosen as upstream's `addComponentExport.ts` chooses
   (`crates/emit/src/default_export.rs`). P/E/S/B/X are the render
   function's surfaces, `Awaited<ReturnType<typeof $$render>>['props'
   | 'events' | 'slots' | 'bindings' | 'exports']`.

   - **Runes component, not generic, no slots, no events:** Svelte's
     own `Component<P, X, B>`, callable only, built by the shim's
     `__svn_fn_component` (upstream's `__sveltets_2_fn_component`).
     User code such as `Parameters<typeof Comp>` or `(typeof Comp)[]`
     needs the missing `new` signature.

     ```ts
     const __svn_component_default = __svn_fn_component(null as any as {
       props: P; exports: X; bindings: B });
     type __svn_component_default = ReturnType<typeof __svn_component_default>;
     ```

   - **Any other non-generic component:** a call to the shim's
     `__svn_isomorphic_component` (upstream's
     `__sveltets_2_isomorphic_component(propDef)`). The result is the
     global `__SvnIsomorphicComponent` interface, constructible like a
     Svelte 4 class and callable like a Svelte 5 function.

     ```ts
     const __svn_component_default = __svn_isomorphic_component(null as any as {
       props: P; events: E; slots: S; exports: X; bindings: B; typedEvents?: E });
     type __svn_component_default = InstanceType<typeof __svn_component_default>;
     export default __svn_component_default;
     ```

     In both call shapes, keep the surfaces inside the call's argument. tsgo builds the
     const's type from the global interface, so a `declaration` project
     can name it from any module that re-exports the component, and a
     prop typed by a component-local interface fails as TS4025 on the
     unmapped const (dropped, as upstream's is). Written as an
     annotation or a type argument, the declaration writer reads
     `typeof $$render` instead: TS4023 in the importer and TS4060 at
     the `<script>` tag (`design/declaration_default_export/`).
     `typedEvents` carries the `readonly __svn_events` marker that
     `__svn_ensure_component` narrows `$on` with.

   - **Generic component:** a local `$$IsomorphicComponent` interface
     with the generics on its signatures (upstream
     `addComponentExport.ts:170-179`):

     ```ts
     interface $$IsomorphicComponent {
       new <T>(options: ComponentConstructorOptions<P>): SvelteComponent<P, E, S> & { $$bindings?: B } & X;
       <T>(internal: unknown, props: P): X & { $set?: any; $on?: any };
       z_$$bindings?: B;
     }
     const __svn_component_default: $$IsomorphicComponent = null as any;
     type __svn_component_default<T> = InstanceType<typeof __svn_component_default<T>>;
     export default __svn_component_default;
     ```

   In both isomorphic shapes the callable's `& { $set?: any; $on?:
   any }` is what makes the component assignable to a user-declared
   bare `Component<{}>`. The JavaScript overlay writes the same choice
   in JSDoc (`Component<…>` or the shim's `__SvnIsomorphicComponent<…>`).

   `__svn_ensure_component` is a single conditional-return overload
   (also post-iso-port) that returns `T` directly when T is newable,
   and synthesises a constructor when T is callable
   (`Component<P, X, B>`).

   For generic components with a Props type source, the render
   function is wrapped in `class __svn_Render_<hash><T> { props()
   { ... } events() { ... } slots() { ... } bindings() { ... }
   exports() { ... } }` (gated on
   `use_class_wrapper = generics.is_some() && prop_type_source.is_some()`).
   Mirrors upstream's `__sveltets_Render<T>` pattern so body-local
   type refs in the Props type resolve inside the render scope
   rather than leaking to module scope (TS2304). When generics are
   present without the class wrapper, the `$$ComponentProps` type
   alias emits INSIDE the render fn body so the generic binder is
   in scope.

8. **New emit shapes are tsgo-validated on a hand-written fixture
   before implementation.** Any change to what the emit crate produces
   — new helper, new component-call shape, new binding pattern — is
   first expressed as hand-written TS in a throwaway fixture and
   compiled with tsgo. The validation must prove (a) the clean case
   produces zero diagnostics and (b) a deliberately-broken companion
   file produces exactly the expected diagnostics with the expected TS
   codes at the expected positions. Only after the fixture gates green
   does implementation in Rust begin. `design/phase_a/` is the
   reference for this discipline; the validator for the callable-shape
   emit landed as part of Phase A's deliverable.

## Testing discipline

Our binary has three internal stages — `parse → emit → tsgo → map`.
The test strategy mirrors those stages. Each layer is tested
independently so a red signal points at exactly one stage.

**Stage 1 — emit shape (`emit_snapshots`).** Primary gate. Per-sample
`expected.emit.ts` snapshots locked against our binary's `--emit-ts`
output. No tsgo in the loop. Mirrors upstream svelte2tsx's
`expectedv2.js` pattern against _our_ emit. `UPDATE_SNAPSHOTS=1
cargo test --test emit_snapshots` accepts deliberate emit changes;
default mode fails on any mismatch with a contextual diff. Hundreds
of snapshots across three corpora:

- `svelte2tsx_v5/` — upstream's 75 `.v5` samples (full-component).
- `htmlx2jsx/` — upstream's template-control-flow samples,
  filtered against a Svelte-4 skip list.
- `bugs/` — our grey-box fixtures (one per regression-locked bug).

Runs in <1 s. Any emit change that's not deliberate must fail this
gate before anything else is considered.

The snapshots only lock our emit against itself, so the same test then
compares them with **upstream's emit for the same inputs**:
`upstream.emit.ts` beside each upstream sample's snapshot, written by
`scripts/gen-upstream-emit.mjs` (svelte2tsx pinned in
`scripts/upstream-emit/package.json` to the submodule's version, called
with the options `svelte-check --tsgo` passes). Upstream's own
`expectedv2` files are not used — for non-`.v5` samples without an
`expected-svelte5` file they are Svelte 4 output.
`scripts/diff-upstream-emit.mjs` reduces both sides to the typed
constructs (element attribute objects, component props objects,
generic `$$IsomorphicComponent` signatures), normalises naming and
equivalent spellings, and fails on any difference not in
`scripts/diff-upstream-emit-allow.json` (hand-written, each entry
`intended` or `bug` with a reason; entries that stop matching fail as
stale). After a submodule bump: `(cd scripts/upstream-emit && npm
install)`, re-pin if the svelte2tsx version moved, run the generator,
review the diff.

**Stage 2 — tsgo is trusted.** No tests; it's the TypeScript team's
code. Integration tests below cover "does the emit work end-to-end"
without pretending to test tsgo itself.

**Stage 3 — error mapping (unit tests).** `crates/typecheck/src/lib.rs`'s
test module exercises `map_diagnostic` in isolation — line-map
translation, path reverse, edge cases (empty map, gaps, synthesized
lines). No subprocess, no samples.

**Integration — targeted, small (`bug_fixtures`, `v5_fixtures`,
`v5_stores_fixtures`).** Self-contained fixtures that do go through
the whole pipeline including tsgo. Each asserts either zero errors
or an exact expected-errors list. These catch "emit-plus-tsgo
interaction" bugs — the kind where emit looks fine and tsgo looks
fine but the combination has a surprise. Kept small on purpose;
broad type-check surveying is the emit_snapshots job, not these.

**LS diagnostic parity (`ls_diagnostics`, `ls_diagnostics_ts7`).**
Strictest gate, P1 of the parity plan. Runs upstream's language-server
diagnostic fixtures (`language-tools/packages/language-server/test/plugins/typescript/features/diagnostics/fixtures/`,
plus the `typescript-go` ones in TS7 mode) through our binary and
asserts `(file, line, character, code)` multiset equality on each
fixture's `input.svelte` against **what upstream svelte-check reports
for it** in the same mode, recorded per fixture under
`crates/cli/tests/ls_diagnostics/upstream/` (generated-source mode) and
`crates/cli/tests/ls_diagnostics_ts7/upstream/` (TypeScript 7.1 mode,
recorded from svelte-check 4.8.1).
The fixtures' own `expectedv2.json` / `expected_svelte_5.json` are the
language server's: it runs TypeScript in-process and moves, drops and
adds diagnostics svelte-check doesn't, so they are not the target (until
2026-12-07 the default suite compared against them, and its skip list
was mostly LS-vs-svelte-check differences rather than ours). One shared
runner (`ls_diagnostics/run.cjs`, `MODE=tsgo|ts7`) copies the fixtures
into a scratch workspace with the repo's TypeScripts and Svelte, so
nothing is written into the submodule; each harness's doc comment
(`ls_diagnostics.rs`, `ls_diagnostics_ts7.rs`) says how to re-record
after a submodule bump. Skips are decided differences
only (TSGO-ENHANCEMENT behaviour, or the recorded release predating a
fix our pin has), one JSON each under the suite's `skips/`, gated by
stale-skip detection.

**End-to-end — `upstream_sanity`.** Reuses upstream's
`test-sanity.js` unmodified via a node shim. Submodule bump =
upstream test update applied for free. All of its cases pass.

**End-to-end, TypeScript 7.1 mode — `upstream_ts7`.** The same for
upstream's `test-ts7.js`: the shim (`upstream_ts7/shim.cjs`) starts our
binary wherever the test starts svelte-check, with a stand-in for
svelte-check's own install location. Cases we can't pass are listed in
`upstream_ts7/expected-failures.json`, each with its reason (`decided`),
or as a `gap` still to follow; a listed case that passes fails the
suite. Watch-mode cases are not compared.

**The content mapper's code — `mapper_parity`, `upstream_mapper_host`.**
Two more gates for the TypeScript 7.1 mode, on what our mapper hands
TypeScript rather than on what the check prints. `mapper_parity` runs
`scripts/diff-mapper.mjs`: svelte-check's mapper and ours are started
as TypeScript starts them and asked for every sample component, and
the script compares where the type declarations live (module scope or
the render function) and what the default export is annotated with,
once without and once with `isolatedDeclarations`. Decided
differences go in `scripts/diff-mapper-allow.json` (there are none).
`upstream_mapper_host` runs upstream's own mapper tests
(`typescript-content-mapper/test/host.test.mjs`, plain `tsc` with the
mapper) against our mapper; `upstream_mapper_host/expected-failures.json`
lists the cases that need more than the mapper's code. When a
mapper-mode diagnostic differs from upstream, `node
scripts/diff-mapper.mjs <name-part>` with `OUT=<dir>` writes both
sides' full text to compare.

The 7.1 mode fixture suite (`bug_fixtures_ts7`) compares each fixture
with svelte-check three times: as it is, with `declaration` on, and
with `declaration` and `isolatedDeclarations` on. TypeScript only
reports declaration problems for a program without semantic errors, so
a problem it counts in generated code (one our check would drop) hides
them all; the mapper sends TypeScript the ignore ranges for that
reason, and the `declaration` variant is what notices when one is
missing.

**Discovery (not tests).** Real-world repos in `bench/` are _not_
part of `cargo test`. They're used interactively to find bug classes
that get extracted into new `bug_fixtures/<NN>-*` entries and locked
by the suites above. Their error counts are not a shipping metric.

**Bench targets for perf measurement (`scripts/bench.mjs`):**

- A Svelte-4 control-rig bench — the 1000-file parity-gate
  target. Mid-migration SvelteKit monorepo, mostly Svelte-4-
  syntax components. The "1000-file mid-migration" number in the
  public README and CHANGELOG refers to this workspace's primary
  sub-app (~1124 files, checked from inside the sub-app). Ties
  upstream `svelte-check --tsgo` at 0 user errors.
- A Svelte-5 control-rig bench — the latest fresh extract of the
  same upstream repo's `main` branch (Svelte 5.55+ and further
  along the Svelte-5 migration). Used to spot regressions as the
  codebase moves forward.

The committed bench script (`scripts/bench.mjs`) takes
`--target <path>` or `$BENCH_TARGET` — no project name hardcoded
so the scenario is reproducible against any workspace.

**Cache hygiene before every parity measurement.** Two caches are
ours and are wiped by `bench.mjs` on every run: `.svelte-check/`
(the overlay cache) and `node_modules/.cache/svelte-check-native/`
(the shim cache). The third location, `.svelte-kit/`, is
SvelteKit's generated `$types`/route metadata, and `bench.mjs`
leaves it alone. State from a prior run (or a different SvelteKit
version) can persist in `.svelte-kit/types/` and silently poison
our overlay's type references — observed on c4 admin-app where a
stale `.svelte-kit/` caused our binary to fire 80+ spurious errors
that vanished after regenerating it. So when comparing against a
historical baseline, or after changing a rig's dependencies, wipe
`.svelte-kit` too — and then run `svelte-kit sync` before any
check. The control rigs' `tsconfig.json` extends
`./.svelte-kit/tsconfig.json`, so a wiped and un-synced
`.svelte-kit` breaks the config and produces spurious errors of
its own. See `notes/BENCH.md` for the full recipe.

**Per-diagnostic parity (`--diagnostic-detail`).** `bench.mjs --mode
parity --diagnostic-detail` runs ours + upstream + upstream
`--tsgo` with `--output machine-verbose`, parses every ERROR/
WARNING line into `(file, line, col, code)` tuples, and prints
the symmetric diff per pair. Per-bench allowlist lives at
`bench/.parity-exceptions.json` (the only path under `bench/`
that's tracked in git). Stale-allowlist entries (no longer firing)
print as a warning so the file decays toward zero.

The exit code follows `svelte-check --tsgo` (the surface we mirror);
the default engine's diff is printed for information only. Two guards
keep "identical to upstream" honest. A per-target recipe in
`scripts/parity-rigs.json` (keyed by path under `bench/`) layers
tsconfig overrides (`composite`/`incremental`/`declaration` off) and
small source patches over the control rigs for the run — patches are
reverted on exit, and one whose `find` text no longer matches exactly
once fails the run. Then, after upstream `--tsgo` runs, its generated
overlay project is re-checked with tsgo: a parser syntax error in a
generated file or TS6379 means upstream type-checked nothing (one
syntax error makes tsgo skip semantic checking program-wide), and the
run fails instead of comparing against an empty side. `--no-rig`
skips the recipe.

Timing mode applies the recipe's tsconfig too, but not its source
patches. The rigs' own tsconfig is `composite`, and with `incremental`
off TypeScript stops at TS6379 and checks nothing, so a timing run
without the override measures an empty check. The `dirty` scenario
makes a real content edit to one component and restores it on exit. A
touched modification time alone is a cache hit, because the overlay
cache is keyed by content.

**SvelteKit test apps as differential targets.**
`scripts/bootstrap-kit-bench.mjs` clones `sveltejs/kit` shallowly
into `bench/_kit/` (dev-local — `bench/*` stays gitignored) and
runs `pnpm install` at the monorepo root. Each app under
`packages/kit/test/apps/` then works as a `bench.mjs --target`
arg. Use this to lock per-diagnostic parity against
framework-author-specific edge cases (`amp`, `dev-only`, `embed`)
that the real-world bench fleet doesn't exercise. Pin the kit ref
via `KIT_REF=<sha-or-tag> node scripts/bootstrap-kit-bench.mjs`.

- **Spec-first.** Write the test (snapshot or fixture) before the
  implementation. Snapshot workflow: add `input.svelte`, run
  `UPDATE_SNAPSHOTS=1 cargo test --test emit_snapshots` once the
  emit is right, review `git diff`, commit.
- **`cargo test` is the scoreboard.** Bench parity is the user-facing
  scoreboard — see `notes/BENCH.md` for the full delta vs upstream
  `svelte-check --tsgo`.

## Diagnostic method — "diff the real upstream artifact"

**Any time our error count diverges from upstream on any file, the
FIRST move is to diff emits with upstream AND read the relevant
section of the `language-tools/` submodule source.** No synthetic
repros, no theorizing about "why TS should fire here", no speculative
Rust changes — the upstream artifact and the upstream source are the
ground truth, and reading them is almost always faster than reasoning
about them.

The debugging path:

1. **Anchor on a real failing file.** Pick the exact `.svelte` file
   from a bench or submodule test fixture where the diagnostics
   diverge. Don't build a synthetic reduction first — the real file
   captures all the context that matters (`$state()` uninit patterns,
   `bind:` combinations, destructured `$props()`, slot shapes, etc.).

2-4. **Diff upstream's overlay vs ours.** One command via
`scripts/diff-emit.mjs`:

```sh
# Side-by-side diff of upstream's overlay vs ours.
node scripts/diff-emit.mjs path/to/File.svelte

# Dump only one side.
node scripts/diff-emit.mjs path/to/File.svelte --upstream
node scripts/diff-emit.mjs path/to/File.svelte --ours

# Probe: append a type-check trap to our overlay that reveals
# what a specific identifier (typically a component or import)
# resolves to. Prints the TS2322 diagnostic that leaks the
# inferred type. Useful when a site should fire an excess-prop
# check but doesn't — tells you whether the Props type is being
# extracted correctly or is falling through to `any`.
node scripts/diff-emit.mjs path/to/File.svelte --probe "UI.Dropdown"
```

Workspace + tsconfig are inferred from the file path (walks up
for `node_modules`). `--isTsFile` / `--isJsFile` overrides the
`<script lang="ts">` auto-detection. When the workspace itself
has no `svelte2tsx` (e.g. pure npm projects), the script falls
back to any sibling `bench/*` install.

Focus on the specific LINES tsgo flags (grep the overlay for
the relevant variable names, not whole-file diffs). The
structural delta is usually a wrapper / lambda / parenthesization
/ extra intersection — not a primitive type difference.

5. **Read the upstream source that produces the shape you saw in
   step 4.** The submodule at `language-tools/` is pinned — use it.
   For emit-shape questions:

   - `language-tools/packages/svelte2tsx/src/htmlxtojsx_v2/` is the
     template → JS/TS walker. Elements, components, blocks
     (`{#each}`, `{#if}`, `{#snippet}`, `{#await}`), directives,
     bindings, actions, slots each have their own file.
   - `language-tools/packages/svelte2tsx/src/svelte2tsx/` is the
     script → overlay wrapper (render fn, props-type source,
     default-export shape).
   - `language-tools/packages/svelte-check/src/incremental.ts` is
     CLI/output glue — kit file injection, diagnostic mapping,
     `.svelte.js` vs `.svelte.ts` extension choice.

   Find the one upstream source file whose output matches the shape
   you saw in the overlay dump. That file is the spec.

6. **Lock upstream's shape as a tsgo fixture first** (Rule #8 of
   "Architecture rules"). Minimal `.ts` / `.js` files under
   `design/<topic>/` that produce exactly the expected diagnostics
   from tsgo. Commit before any Rust change. If the fixture doesn't
   reproduce the desired behavior, the theory is wrong and coding
   won't fix it.

7. **Only then port the shape into our emit.**

### When to deploy it

- Any time `cargo test --test upstream_sanity` or a bench's error
  count diverges from `svelte-check --tsgo` on the same workspace.
- Any time a theory about "why TS should fire here" conflicts with
  what `svelte-check --tsgo` actually reports.
- Any time you catch yourself writing "TS should do X here" — the
  real artifact is the ground truth; reading it is almost always
  faster than reasoning about it.

### Parse-layer counterpart — `scripts/diff-parse.mjs`

Same protocol one stage earlier: parse a `.svelte` file with the real
`svelte/compiler` `parse()` (modern AST) AND `crates/parser`, normalize
both to a common kind/name/byte-span skeleton, diff.

```sh
# Single file: side-by-side skeleton diff + per-node divergence lines.
node scripts/diff-parse.mjs path/to/File.svelte

# Sweep a tree (bench workspace, repro dir); node_modules skipped.
node scripts/diff-parse.mjs --dir bench/<workspace>
```

The reference compiler resolves from the target's workspace or the
newest bench/* install (`--svelte <dir>` to pin). Requires the dump
binary: `cargo build --release -p svn-parser --example dump_parse`.

Reach for it whenever a divergence could be a PARSE difference rather
than an emit difference — wrong spans in diagnostics, template
constructs that emit from a differently-shaped tree, or any suspicion
that our parser reads a construct differently from Svelte itself
(historically: script-in-`{#if}`, nested raw-text bodies). Decided
divergences live in `scripts/diff-parse-allow.json` — hand-written
entries with reasons only, no auto-update; the sweep warns on stale
entries. `crates/parser/tests/diff_parse_smoke.rs` keeps the harness
runnable; bench-wide sweeps stay interactive (bench isn't part of
`cargo test`).

---

## Exit codes

- `0` — no errors (and no warnings if `--fail-on-warnings`)
- `1` — errors detected (or warnings with `--fail-on-warnings`), or the
  TypeScript compiler did not complete (killed, or exited without a
  diagnostic) or was not found, as svelte-check reports it; or
  `--svelte-warnings=bridge` could not run `svelte/compiler` (no JS
  runtime, no `svelte` package, or the worker died)
- `2` — invocation error (bad flag, missing tsconfig)

## Release workflow

Six packages ship together: `svelte-check-native` (meta wrapper) +
five platform binaries (`-darwin-arm64`, `-darwin-x64`,
`-linux-arm64`, `-linux-x64`, `-win32-x64`). `-linux-arm64` is a
static `aarch64-unknown-linux-musl` build that also installs on
Android (`os: ["linux", "android"]`; the wrapper maps `android` to
`linux`). The wrapper's `optionalDependencies` pins each platform at
the same version. `scripts/prepare-release.mjs` keeps the six
`package.json` versions
and pins in lockstep — always re-run after any version bump.

**Pre-bump diagnostic-coverage snapshot.** Before bumping the
version, capture the upstream-validator parity scoreboard so the
release notes include the lint-pass coverage delta:

```sh
SHA=$(git -C .svelte-upstream/svelte rev-parse HEAD)
LINT_COVERAGE_REPORT=/tmp/lint-coverage.json \
  SVELTE_UPSTREAM_SHA=$SHA \
  cargo test -p svn-lint --test upstream_validator -- --nocapture
# Eyeball /tmp/lint-coverage.json — paste the {enforced, passing,
# skipped buckets} into notes/BENCH.md's release-time entry.
```

**Releases are built and published by CI, never from a laptop.**
`.github/workflows/release.yml` builds the five binaries, installs and
runs each on its own OS, publishes the six packages, then creates the
GitHub release and its tag on the built commit. It appends the commit,
the workflow run and each tarball's SHA-256 to the release text
(`scripts/release-notes.mjs`). `scripts/publish-all.mjs` refuses to
publish outside GitHub Actions.

**Bump:** update `Cargo.toml` `[workspace.package].version` and root
`package.json` `version` (must match), refresh `Cargo.lock` (the release
builds with `--locked`), add a `CHANGELOG.md` entry, and write the
release text in `.github/release-notes/vX.Y.Z.md`: 2-3 line prose
summary, blank line, hand-curated grouped list (max 10 entries, `<sha>`
or `<a>..<b>` per bullet). Drop `release: vX.Y.Z` commits from the list.
Do not write the build section; CI adds it. Commit it all as
`release: vX.Y.Z`.

```sh
PREV=<previous-tag>
git log --pretty=format:"%h %s" "$PREV..HEAD" | grep -v "release: v"
```

**Publish,** once the release commit is pushed to main:

```sh
gh workflow run release.yml                    # rehearsal: everything but the publish
gh workflow run release.yml -f publish=true    # the real release
```

If publishing stops halfway, use "Re-run failed jobs" on that run: it
keeps the same tarballs and skips the packages already live. A fresh run
is refused, because it would describe binaries it didn't publish.

**npm access is trusted publishing (OIDC); there is no npm token.** Each
package on npmjs.com trusts this repo + `release.yml` + the `npm`
environment, so renaming any of them breaks publishing. npm drops a new
trust that has no successful publish within 2 days, so set it up right
before a release. Needs npm 11.15+ and 2FA (choose "skip for 5 minutes"
at the first prompt):

```sh
for p in "" -darwin-arm64 -darwin-x64 -linux-arm64 -linux-x64 -win32-x64; do
  npm trust github "svelte-check-native$p" --repo harshmandan/svelte-check-native \
    --file release.yml --env npm --allow-publish --yes
  sleep 2
done
```

A package must exist on npm before it can trust anything, so a new
platform's first version has to be published by hand.

**Post-release:** `npm view svelte-check-native version` should
return `X.Y.Z`; smoke-install in a scratch dir and run
`npm audit signatures` there.

**Don't:**

- Don't `npm publish` by hand — the platforms-first ordering is
  load-bearing, and the package would have no provenance.
- Don't `git tag` or `gh release create` manually — the workflow does
  both, after the packages are live.
- Don't add a platform to `scripts/targets.mjs` without adding it to the
  `build` and `smoke` matrices in `release.yml`.
