Check whether upstream `sveltejs/svelte` (the compiler repo) has
changed in ways that affect our native port of its compile warnings
AND compile errors (`crates/svn-lint/`).

Companion to `/update-check` (which tracks `sveltejs/language-tools`).
This one tracks the warning and error dispatchers, message templates,
fire-sites, compile-option validation, and the test fixtures that our
Rust port mirrors.

The target is the **newest Svelte release** (a `svelte@X.Y.Z` tag), not
unreleased `main`: parity means the version users install.

## Steps (do not skip or reorder)

1. Read the pinned SHA from `.upstream-pin` — the `sha = "..."` line
   under `[svelte-compiler]`. Call this `<PINNED>`.

2. Refresh the upstream submodule. The upstream repo lives at
   `.svelte-upstream/svelte/` (blobless, sparse-checkout of
   `packages/svelte/{messages,src/compiler,tests/validator}`).
   ```
   git -C .svelte-upstream/svelte fetch --tags origin
   git -C .svelte-upstream/svelte tag -l 'svelte@5.*' | sort -V | tail -1
   npm view svelte version
   ```
   The newest tag should match npm's `latest`. Call its commit
   `<NEW>` (`git rev-parse 'svelte@X.Y.Z^{commit}'`). If `<NEW>` ==
   `<PINNED>`, report "no upstream compiler changes since last review"
   and stop.

3. List the relevant commits landed since the pin:
   ```
   git -C .svelte-upstream/svelte log --oneline <PINNED>..<NEW> -- \
     packages/svelte/messages/ \
     packages/svelte/src/compiler/warnings.js \
     packages/svelte/src/compiler/errors.js \
     packages/svelte/src/compiler/validate-options.js \
     packages/svelte/src/compiler/state.js \
     packages/svelte/src/compiler/index.js \
     packages/svelte/src/compiler/phases/2-analyze/ \
     packages/svelte/src/compiler/phases/1-parse/ \
     packages/svelte/tests/validator/
   ```
   Read each commit's message: a feature (`feat:`) often touches
   several surfaces below at once.

4. Diff each surface our port depends on. Run these in parallel and
   capture summaries.

   **Surface A — warning message templates:**
   ```
   git -C .svelte-upstream/svelte diff <PINNED>..<NEW> \
     -- packages/svelte/messages/compile-warnings/
   ```
   Only a changed `> ...` message line matters; the prose under it is
   documentation. If a message line changed, regenerate the catalog:
   ```
   cargo run -p xtask --bin regen-lint-catalog
   ```
   CAUTION: the generator writes only the warning codes. `codes.rs`
   and `messages.rs` also hold hand-kept compiler-error codes and
   messages, which it drops. Review the diff and restore them (or
   apply the message change by hand) before going further.

   **Surface B — warnings.js (code list):**
   ```
   git -C .svelte-upstream/svelte diff <PINNED>..<NEW> \
     -- packages/svelte/src/compiler/warnings.js
   ```
   Any `+ export function CODE` line means a new warning was added
   upstream and must be ported before bumping the pin. Any `-` means
   a warning was removed; delete the rule + fixture.

   **Surface C — analyze visitors (fire-site drift):**
   ```
   git -C .svelte-upstream/svelte diff --stat <PINNED>..<NEW> \
     -- packages/svelte/src/compiler/phases/2-analyze/
   git -C .svelte-upstream/svelte diff <PINNED>..<NEW> \
     -- packages/svelte/src/compiler/phases/2-analyze/visitors/shared/a11y/
   ```
   For each touched visitor, read the diff. Classify each change:

   - **New fire-site** (`+ w.<code>(...)` or `+ e.<code>(...)`) for an
     existing code → port the new condition into
     `crates/svn-lint/src/rules/` (or `scope.rs` for script checks).
   - **Changed condition or message argument** (e.g. a hint that
     changes) → port it; message text is compared exactly.
   - **New gate** around an existing `w.`/`e.` call — including a new
     flag imported from `state.js` (`custom_renderer` was one) → mirror
     the gate, and port whatever sets the flag.
   - **New code referenced** → requires Surface A/B/E work first.
   - **Pure refactor** (zero behavior change) → no action.

   The a11y subsystem is special — any change there blocks on
   re-running `cargo test -p svn-lint --test upstream_validator`
   with the a11y codes ported. Flag for manual review.

   **Surface D — upstream validator fixtures (primary test corpus):**
   ```
   git -C .svelte-upstream/svelte diff --name-status <PINNED>..<NEW> \
     -- packages/svelte/tests/validator/samples/
   ```
   New fixture directories start running immediately after the pin
   bump. If a new fixture has a code we haven't ported, the runner
   will SKIP it (won't fail); if all codes are ported and we
   disagree with the expected output, the runner FAILS.

   Modified `warnings.json` files (e.g. after an upstream message
   reword) need the Surface A change — check that was done.

   Deleted fixtures: nothing to do; the runner stops running them
   automatically.

   **Surface E — compile errors (NOT gated by the validator):**
   ```
   git -C .svelte-upstream/svelte diff <PINNED>..<NEW> \
     -- packages/svelte/src/compiler/errors.js \
     | grep -E '^[-+]export function|^[-+]	e\('
   git -C .svelte-upstream/svelte diff <PINNED>..<NEW> \
     -- packages/svelte/messages/compile-errors/
   ```
   The validator only enforces warnings; error fixtures are
   report-only, so a new or removed error slips through unless it is
   checked here. A `+ export function` is a new error: add the code
   (`codes.rs`, both lists including `COMPILER_ERROR_CODES`), its
   message (`messages/template_errors.rs` or `messages.rs`) and every
   fire site (Surface C). A `-` is a removed error: delete its code,
   message and fire sites. A changed `> ...` line is a reworded
   message to copy.

   **Surface F — compile options:**
   ```
   git -C .svelte-upstream/svelte diff <PINNED>..<NEW> \
     -- packages/svelte/src/compiler/validate-options.js \
        packages/svelte/src/compiler/index.js \
        packages/svelte/src/compiler/phases/1-parse/read/options.js
   ```
   A new or changed option must be mirrored in
   `crates/svn-lint/src/compile_options.rs` — otherwise a project that
   sets it gets a false `options_unrecognised` error from us
   (`experimental.customRenderer` was one). A new `<svelte:options>`
   attribute goes in `parse_errors.rs::read_options`, or we report it
   as `svelte_options_unknown_attribute`.

5. Run the regression gate:
   ```
   cargo test -p svn-lint --test upstream_validator -- --nocapture
   ```
   Confirm it passes. The runner enforces fixtures whose codes are
   all in `PORTED_CODES` (see
   `crates/svn-lint/tests/upstream_validator.rs`). If anything fails,
   STOP — either the port diverged, or upstream changed a
   message/behavior we need to follow.

   Then read the report-only **error fixture** summary it prints
   (`Match` / `Missing` / `Clean`, and samples per code). Compare it
   with the previous release's snapshot in `notes/BENCH.md`: `Missing`
   must not grow, and every new error fixture's code should match.

6. Re-check the hand-written expectations. Tests and bug fixtures
   that record what a Svelte version's `compile()` reports say so
   ("svelte@5.57.3", "svelte 5.57.2", "svelte/compiler 5.55"):
   ```
   grep -rn "svelte@5\.\|svelte 5\.\|svelte/compiler 5\." \
     crates/svn-lint/tests fixtures/bugs --include='*.rs' --include='*.json'
   ```
   Install the new release in a scratch directory
   (`npm install svelte@X.Y.Z`), run those sources through its
   `compile({ generate: false })`, and update both the expectations
   that changed and the version each file names.

7. Run the broader test suite:
   ```
   cargo test --workspace
   cargo clippy --workspace --all-targets -- -D warnings
   ```

8. If all gates green, bump the pin:
   ```
   git -C .svelte-upstream/svelte checkout <NEW>
   # Edit .upstream-pin: [svelte-compiler].sha = <NEW>, and the
   # note = "svelte@X.Y.Z (...)" line.
   ```

9. Commit:
   ```
   git add .upstream-pin .svelte-upstream/svelte crates/ fixtures/
   git commit -m "lint: bump svelte-compiler pin to svelte@X.Y.Z and port its changes"
   ```

## Important notes

- **Never bump the pin without running the upstream_validator test.**
  That's the whole point of having the corpus in-place — don't let
  the pin drift past a fixture we'd fail on.
- **Warnings are gated, errors are not.** Surfaces E and F and the
  error-fixture summary in step 5 are the only checks for compile
  errors and options; skipping them is how a release's new errors
  were missed once (Svelte 5.60: `transition_invalid_modifier`,
  `inspect_invalid_placement`, a removed render-tag error, the
  `customRenderer` option).
- **Don't port new rules defensively.** If a new warning appears
  upstream but has no real-world fixture, add it to the TODO list
  and decide priority before spending time on it. The long-tail of
  rarely-fired warnings isn't worth the drift maintenance. Removed
  or reworded diagnostics, and new compile options, are not optional:
  they change what users see today.
- **Message text fidelity matters.** Tier A's parity check is exact
  string match (sans docs URL).
- **The clone is a submodule.** `.svelte-upstream/svelte` is a
  shallow + sparse-checkout submodule (gitlinked at the build/test
  pin). `.upstream-pin` tracks the LAST-REVIEWED sha — distinct
  from the gitlink (which is what we currently build/test against).
  A fresh checkout needs:
  ```
  git submodule update --init --recursive .svelte-upstream/svelte
  ```
  Sparse-checkout paths are configured in
  `.svelte-upstream/svelte/.git/info/sparse-checkout`:
  `packages/svelte/messages/`, `packages/svelte/src/compiler/`,
  `packages/svelte/tests/validator/`.
