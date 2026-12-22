# Changelog

All notable changes to `svelte-check-native` will be documented in this
file. Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
versioning follows [SemVer](https://semver.org/spec/v2.0.0.html).

## [2.2.1]

One fix: with TypeScript 7.0, a run could print the previous run's result
after a module it imports had been created.

### Fixed

- **An unchanged run notices a module created outside the tsconfig's
  `include`.** With TypeScript 7.0, a run nothing has changed for prints
  the previous run's result. It didn't look at the places an import
  could lead to but had not, so a missing module stayed missing after it
  was created, and a new `foo.ts` was not read in place of
  `foo/index.ts`. This covers relative imports, `paths`, package.json
  `imports`, and linked workspace packages. Since 1.3.0;
  `SVN_DISABLE_REPLAY=1` was the workaround (#111).

## [2.2.0]

Check only the files you name, for pre-commit hooks.

### Added

- **Check only the files you name**, for pre-commit hooks:
  `svelte-check-native src/A.svelte src/b.ts`, a directory, or
  `--files-from <path|->` (one path per line, or NUL-separated). The
  whole project is still loaded, so imports resolve as in a full check;
  only the named files are reported and counted, plus any problem in the
  tsconfig. In TypeScript 7.1 mode only their types are checked, through
  TypeScript's API: 1.8s instead of 3.1s on a 1,200-component app, or
  1.6s instead of 1.95s with tsrs. With
  TypeScript 7.0, or in a project with `declaration` or `composite`,
  everything is checked and the report is narrowed. An empty list checks
  nothing and exits 0. svelte-check has no such option; a run without it
  is unchanged (#109).

### Changed

- **TypeScript 7.1 mode starts tsrs's native program directly**, as it
  does TypeScript's, instead of going through its Node launcher.

## [2.1.0]

One fix: a false "Cannot find module" error for a `.svelte.ts` runes
module imported through a `#` alias that both tsconfig `paths` and
package.json `imports` map (SvelteKit's `#lib/*`).

### Fixed

- **A `#` import resolves through tsconfig `paths` first, as
  TypeScript resolves it.** `import { x } from '#lib/state.svelte'`,
  with `#lib/*` in both `paths` and package.json `imports`, reaches the
  `state.svelte.ts` runes module: TypeScript tries `paths` before
  `imports`, and a `paths` target gets the usual extensions. The
  missing-`.svelte`-import check went straight to package `imports`,
  which add no extensions, and reported TS2307 there since 1.14.0.
  Without a `paths` entry nothing changes. `--disable-enhance` was the
  workaround (#107).

## [2.0.0]

Follows svelte-check 4.8.1, which checks through TypeScript 7.1's
content mappers whenever the project's TypeScript 7 is 7.1 or newer.

A major version because a project with TypeScript 7.1 is now checked
in that mode: its tsconfig needs a `contentMappers` entry, and the mode
supports Svelte 5 only. Projects on TypeScript 7.0 are checked as
before.

### Changed

- **TypeScript 7.1 selects the content-mapper mode.** svelte-check 4.8.1
  runs its content-mapper backend for `--tsgo` when the TypeScript 7 it
  finds is 7.1+, and keeps generated files for TypeScript 7.0. Every run
  of this checker is that `--tsgo`, so a project with TypeScript 7.1 as
  `@typescript/native` (which `npm:typescript@7` now installs) is
  checked through the mapper. That mode needs a `contentMappers` entry
  in the tsconfig, supports Svelte 5 only, and does not type SvelteKit
  route files on its own. To keep the generated-files mode, and Svelte
  4, install TypeScript 7.0: `@typescript/native@npm:typescript@~7.0`.
  See `docs/typescript-7-mode.md`.
- **`--experimental-ts7` is gone**, as in svelte-check. `--incremental`
  and `--tsgo` no longer conflict with the mode.
- **The mode runs TypeScript as svelte-check 4.8.1 does**: once per
  project from its own directory, always without emitting. A referenced
  project that isn't built is TS6305, with svelte-check's hint; a
  problem without a file belongs to the tsconfig of the project that
  reported it; declaration problems are reported whenever TypeScript
  prints them.
- **Svelte's `declare module '*.svelte'` is blanked** in
  `node_modules/svelte/types/index.d.ts` before a check in the mode, as
  svelte-check does, so a missing component import is TypeScript's own
  TS2307 and `@ts-expect-error` above it works.
- **A component that can't be converted** is reported with the Svelte
  parser's error (code -1) for every template the parser rejects, and
  the run fails where the conversion itself breaks.
- `import x = require(…)` in a component script moves out of the render
  function with the other imports (svelte2tsx 0.7.65).
- **Every run in the TypeScript 7.1 mode loads the project's configs
  and then runs TypeScript**, also when nothing changed since the last
  run: a config can generate source files or depend on the
  environment, and TypeScript resolves imports again each time. The
  configs are loaded on Node once per run, and the same process
  preprocesses the styles. `--timings` prints the mode's phases. The
  generated-files mode still prints the last run's results when
  nothing changed.
- **The mode reads each project's Svelte config as svelte-check does.**
  `--config` applies to the projects in the config file's directory
  tree; `compilerOptions.accessors` (or `customElement`) makes exported
  props properties of the component; a component in two projects with
  different configs is compiled with both.
- **Messages in the mode read as svelte-check's**: `bind:` on a prop
  that is not `$bindable()` says so, the failure for a tsconfig with no
  content mapper lists the problems TypeScript reported, and a failed
  content mapper's error is shown whole.
- The generated-files mode takes its TypeScript 7.0 from the project
  first, then from where the checker is installed, as svelte-check's
  `--tsgo` does.
- Follows svelte2tsx 0.7.67.
- **Declaration errors in the mode match svelte-check's.** The types a
  component's props, exported members and events name move to module
  scope as svelte2tsx moves them for the content mapper, so a project
  with `declaration` on gets the same "private name" errors. TypeScript
  is told which parts of the mapper's code to report nothing in;
  problems it used to count there kept it from reporting any
  declaration error.
- **`isolatedDeclarations` is followed.** A component's default export
  is annotated with its type where the source states it, and TypeScript
  reports the components where it doesn't, as with svelte-check.
- **More of the configs reach the type code**: `customElement` as a
  function of the file name, `namespace: 'foreign'`, and the
  tsconfig's `svelteOptions.namespace`.
- A problem in a `generics="…"` constraint is reported in the
  attribute.

### Fixed

- **An exported function with overload signatures** was listed once per
  declaration in the component's exports type, which TypeScript
  rejected as duplicate identifiers (both modes).

### Tests

- svelte-check's own tests of the mode (`test-ts7.js`) run against this
  binary. Every case that can apply passes; the nine that don't are
  listed with their reason (watch mode, the TypeScript 6 engine,
  svelte-check's own mapper package and cache directory).
- Its content mapper's host tests (`host.test.mjs`) run against our
  mapper, and every sample component is compared with what
  svelte-check's mapper hands TypeScript: where types are declared and
  what the default export is annotated with.
- The mode's fixture suite compares with svelte-check three times: as
  is, with `declaration`, and with `isolatedDeclarations`.

## [1.18.3]

One fix: false type errors on some cold runs, in projects whose Vite
plugins write files while the config loads.

### Fixed

- **The type check no longer reads a file a Vite plugin is still
  writing.** Since 1.16 the project's config is loaded on Node for the
  style preprocessors, beside the type check. Loading it runs the
  project's plugins, and one that rewrites a module the program imports
  (generated translations, SvelteKit's own generated types) could be
  caught mid-write: the compiler saw an empty file and reported errors
  such as "Property 'c' does not exist" on some cold runs. The type
  check now starts once every config is loaded, as svelte-check loads
  the config before it type-checks. A style preprocessor that loads more
  config when it first runs (`vitePreprocess` with a `svelte.config`) is
  waited for too.

### Changed

- **Cold runs wait for the config before the type check starts,** about
  1 to 2 seconds on a 1,200-file SvelteKit app; the preprocessing itself
  still runs beside the type check. Runs answered from the cache are not
  affected. `--timings` prints the wait as `config load (wait)`.
- **A changed component with a `<style>` no longer starts Node when the
  project's config has no style preprocessor.**

## [1.18.2]

One fix: a false "`.svelte-kit/types` looks out of date" warning that
`svelte-kit sync` could not clear.

### Fixed

- **The "`.svelte-kit/types` looks out of date" warning no longer fires
  for a load module that was touched but not edited.** A branch switch
  or checkout gives `+page.ts` / `+layout.ts` a new modification time,
  and `svelte-kit sync` only rewrites its generated copy when the
  content changes, so the copy stayed older and the warning repeated on
  every run. The check no longer compares modification times; it still
  reports a route with no generated types and types left for a route or
  load module that is gone.

## [1.18.1]

Two fixes for components with an inline `$props()` type: a crash with
wrong error lines, and a hang in TypeScript 7 mode.

### Fixed

- **A component with an inline `$props()` type no longer crashes the
  check or shifts errors to the wrong line.** When `let { … }: { … } =
  $props()` was followed by an import or by a type that moves to module
  scope, errors in that statement could be reported some lines too early,
  and a non-ASCII character nearby (a `// ── Section ──` comment) could
  end the run with "end byte index … is not a char boundary".
- **TypeScript 7 mode: a crash while converting a component ends the run
  with an error** that names the file. It used to hang.

## [1.18.0]

Components of other workspace packages are typed only with
`--external-components` now, which brings a plain run in line with
`svelte-check --tsgo` and makes large monorepo checks several times
faster. TypeScript runs with Go's own garbage collector settings,
unchanged runs are answered from the cache more often, and a set of
parity fixes covers `bind:` with type assertions, declaration projects,
slot callbacks, SvelteKit file settings and TypeScript 7 mode output.

### Changed

- **Components of other workspace packages are typed only when asked
  for**, with `--external-components` or `SVN_EXTERNAL_COMPONENTS`.
  Since 1.13.0 they were typed by default, as the default `svelte-check`
  engine types them. `svelte-check --tsgo` does not, and the extra type
  checking is expensive: on a 1,000-component monorepo app the check took
  11.4s with them and 2.9s without, most of it one prop whose type
  TypeScript needs 8s to compare. A plain run now reports what
  `svelte-check --tsgo` reports for these imports: `Cannot find module`
  for a package export that points at a `.svelte` file, and `any` for a
  component reached by a relative path or a barrel. The other checks that
  follow the default engine stay on.
- **Unchanged runs are answered from the cache more often.** A run that
  loads the project's Vite config makes SvelteKit rewrite
  `.svelte-kit/types` with the same bytes, and that kept a cold run's
  results from being stored. Generated types are now compared by
  content. With `--incremental`, the compiler's build info is recorded
  as the compiler leaves it, so the next run replays instead of
  starting the compiler again. The SvelteKit file settings read by
  loading a Vite config on Node are kept until the config, the files it
  was bundled from or the Svelte config change, so a run no longer
  starts Node and Vite for them each time.
- **Faster component and import passes.** The import walk checks newly
  reached components in parallel and no longer resolves symbolic links
  the resolver already followed; the lint pass parses each component's
  sections once; overlays are parsed for the external-import rewrite
  only when a specifier leaves the workspace; and acorn-rs 0.3.1 reads
  scripts 16% faster.
- **TypeScript runs with Go's own garbage collector settings.** The
  compiler was started with `GOGC=off` and `GOMEMLIMIT=4GiB`. A program
  that kept close to 4 GiB alive then spent most of its CPU collecting,
  and any larger cap risks a container's memory limit. Nothing is set
  now; `GOGC` and `GOMEMLIMIT` in the environment reach the compiler as
  they are.

### Fixed

- **A double type assertion in `bind:` no longer hides every type
  error.** `bind:value={x as unknown as string}` (or `satisfies` before
  `as`) was written as `x as unknown = …`, as svelte2tsx writes it. That
  does not parse, and TypeScript then skips semantic checking for the
  whole project, so `svelte-check` passes with real errors in the code
  (sveltejs/language-tools#3270). Every wrapper and parenthesis now comes
  off the bound variable.
- **No false `bind_invalid_value` for `bind:value={x as T}`** on a plain
  `let` in a legacy component. The compiler strips the assertion and
  accepts it.
- **TypeScript 7 mode: an error on a `bind:` directive's name ends at the
  name.** Its range included the `=` after it.
- **Store errors name `SvelteStore`.** "Cannot use 'x' as a store"
  quoted our internal `__SvnStore<any>` where svelte-check says
  `SvelteStore<any>`.
- **TypeScript 7 mode: errors outside `.svelte` files have no source**,
  as svelte-check prints them there. Machine-verbose output dropped
  `"source":"ts"` and human output dropped `(ts)` for errors in `.ts` /
  `.js` files and the tsconfig.
- **`typescript` is found under pnpm's global virtual store.** It was
  looked for above the platform binary, which sits in a directory of
  its own there, so every run failed with "could not find the
  `typescript` package". It is now read beside the wrapper package, as
  svelte-check reads it beside its own. A linked binary run without the
  wrapper looks where the binary is installed.
- **A Vite config written as `defineConfig(() => ({ … }))` is read** for
  the Svelte plugin's options, as it is for an object.
- **SvelteKit's hooks and params paths come from its Vite plugin,
  resolved against the Vite root.** A nested app's own hooks and params
  files no longer count toward `FILES` (12 extra on one large site).
  Options that only loading the config can tell are kept until the
  config or a file it was bundled from changes, so later runs skip the
  load.
- **No false TS6059 for a SvelteKit file with nothing to inject.** Every
  kit file now goes into the overlay, as svelte-check copies it; with
  `outDir` set and no `rootDir`, a file left in place drew TS6059.
- **Declaration projects report a component's unnameable types where
  svelte-check does.** The default export is now built through a helper
  call, as svelte2tsx builds it, so a module re-exporting a component
  no longer gets TS4023 and a props type that cannot be named is not
  reported at the script tag (TS4060).
- **Slot callbacks:** a rest parameter hides a template name of the
  same name, and an each item read in a parameter's default value is
  typed from the item instead of falling to `any`.
- **Svelte 4: a reactive destructuring over several lines keeps its
  lines.** `$: ({ … } = page);` written across lines moved every
  diagnostic after it down by the pattern's line breaks.
- **`export_let_unused` no longer fires for a prop read only in a
  parameter's default value**, in a function or a `{#snippet}`.
- **`state_referenced_locally` warns once per member write** to a
  reassigned `$state` at the top level (`obj.x = …`, `obj.x++`), as the
  compiler does; it warned twice.
- **`a11y_consider_explicit_label` no longer fires for a button or link
  holding a dynamic component** (`<svelte:component>` or any `<svelte:…>`
  other than `<svelte:element>`); the compiler assumes it renders
  content.
- **With `--external-components`:** a component imported by relative
  path no longer resolves to one at the same path in another package or
  the app, and a JavaScript component another package exports through a
  relative import or a barrel is typed under `allowJs`, as the default
  engine types it.

## [1.17.0]

A round of parity fixes against svelte-check: closing-tag and
`@ts-expect-error` placement, the shim's global types and style-file
imports, JavaScript components' props, and components outside the
tsconfig now get CSS diagnostics and config errors. Every bug fixture
is now compared with svelte-check's TypeScript 7 mode too.

### Added

- **A note when `.svelte-kit/types` is out of date.** When a route has
  no generated types, generated types exist for a route that is gone,
  or a load module changed after its generated copy, a line on stderr
  says so and names `svelte-kit sync`. Diagnostics are not changed.

### Changed

- **`--disable-enhance` now also covers route data typed through a
  JavaScript load function.** For a `+page.js` / `+layout.js` load,
  `svelte-check --tsgo` reads the untyped source and leaves the route's
  `data` loosely typed; the default `svelte-check` types it, and so do
  we. That was always on. It is now part of the enhancement layer: with
  `--disable-enhance` the result is `--tsgo`'s.

### Fixed

- **An unresolved component is reported at its closing tag too.**
  `<Missing>text</Missing>` with no `Missing` in scope gave one
  "Cannot find name" where svelte-check gives two: one at the opening
  tag and one at the name in `</Missing>`. A dotted `<ui.Nope>` with no
  such member likewise. Error counts for such files now match.
- **A nested `{#await}` no longer changes what the outer `{:then}` is
  typed from.** With an `{#await}` inside another's pending branch, an
  outer `{:then value}` forwarded as a slot prop was typed from the
  inner promise, and a consumer reading it got a false TS2339.
- **Self-closed MathML 3 elements warn.** `<menclose />`, `<mfenced />`
  and the other elements MathML Core dropped were treated as MathML and
  got no `element_invalid_self_closing_tag`; the compiler lists only the
  Core elements.
- **Module-script-only mistakes are reported.** A `generics` attribute,
  a `$$Generic` alias, or a `$$Props` / `$$Events` / `$$Slots`
  declaration in `<script module>` makes svelte2tsx refuse the
  component. `svelte-check --tsgo` then drops it silently; we now report
  the error the default `svelte-check` reports ("... can only be
  declared in the instance script"), unless `--disable-enhance` is set.
- **A constant declared in an `{#each}` block is not taken for its
  index.** `{@const}` and declaration tags inside `{#each}` were marked
  as each-block bindings, so rules that treat the block's own item and
  index specially fired or stayed silent on them.
- **`bind:this={get, set}` in a JavaScript component.** The check for
  the setter was written with a TypeScript cast, a syntax error in a
  component without `lang="ts"`.
- **A property missing from a slot prop is reported inside a `let:`
  pattern.** `let:item={{ a, missing }}` lost the TS2339 on `missing`;
  it is now reported on the name, as svelte-check reports it.
- **`<!doctype>` is a void element for the lint rules,** as it is for
  the compiler.
- **The compiler bridge finds `svelte` from the directory that holds
  it.** It ran one directory too high, which only worked because the
  published `svelte/compiler` needs nothing beside it.
- **A comment before `use:`, `transition:`, `in:`, `out:` or `animate:`
  applies to that directive.** `// @ts-expect-error` written above one
  of these in a tag did not suppress its error, and an unused directive
  comment in a tag was not reported. Both now match svelte-check.
- **A `@ts-expect-error` or `@ts-ignore` comment on the line above a
  tag covers the whole tag.** `{/* @ts-expect-error */ null}` before
  `<svelte:body {onswipe} />` or `<Child count="x" />` left the error
  in place and called the comment unused. A tag's generated call is now
  one line, whatever lines its attributes are on, as svelte2tsx writes
  it.
- **No false error on a `let:` component inside a snippet.** A
  component using `let:` inside another component's `{#snippet}`
  reported "Property '$$_$$' does not exist" at the outer component's
  tag. The name is one the generated code uses.
- **With two versions of SvelteKit in the program, the app's own
  wins.** When a dependency's types pull in another SvelteKit, modules
  like `$app/state` could come from that copy, and `page.url` was
  reported as not assignable to `URL`. The declaration files the
  tsconfig's `include` names are now loaded first, as svelte-check
  loads them.
- **A sibling package's `./file.js` import is its own file.** In a
  monorepo, a component of another package that imports `./types.js`
  got the app's file at the same relative path, and was reported for a
  missing export.
- **`bind:this={el as Type}` on a component no longer breaks the
  check.** The generated code did not parse, so TypeScript reported
  nothing else for the whole project.
- **The global type names of svelte-check's shim file exist.** Code
  that uses `Expand<T>` or `KeysMatching<T, V>` without importing them
  passes under svelte-check, because its shim declares them globally.
  We reported "Cannot find name 'Expand'".
- **A side-effect import of a style file is checked.** `import
  './app.postcss'` with no declaration for that extension is TS2882
  under svelte-check. Our shim declared `*.css`, `*.scss`, `*.postcss`
  and similar as modules, which hid it; those declarations are gone.
  Projects that load `vite/client` are unaffected.
- **A top-level snippet whose parameter type uses `typeof` on a
  script variable stays in that variable's scope.** In a component
  with a module script, `{#snippet side(p: ReturnType<typeof parts>)}`
  was moved to module scope, where `parts` does not exist: "Cannot
  find name 'parts'".
- **`<style>` text inside a `{@html}` string is dropped, as
  svelte2tsx drops it.** In `{@html `<style>:root {${css}}</style>`}`
  svelte-check never sees `css` being read, so it reports it unused and
  nothing more. We typed the expression and reported implicit-any
  errors on `css` instead.
- **An error on a whole `use:` parameter is placed where svelte-check
  places it.** "Expected 0-1 arguments, but got 2" on
  `use:action={value}` started and ended one column early.
- **Props destructured from `$props()` in a JavaScript component are
  typed.** `let { value = defaultValue } = $props()` in a component
  without `lang="ts"` left `value` untyped inside the script, so
  mistakes on it were missed. svelte-check types it from the default.
  A default that names a script variable (`typeof defaultValue`) also
  no longer draws "Cannot find name".
- **A config error is reported for components outside the tsconfig.**
  When a nested directory's `vite.config` or `svelte.config.js` fails
  to load, svelte-check reports "Error in vite.config" on every
  component under it, whether or not the tsconfig includes them. We
  reported it only for included ones.
- **CSS diagnostics cover components outside the tsconfig.** A
  component the tsconfig's `include` leaves out is not type-checked,
  but svelte-check still reports its compiler warnings and its CSS
  diagnostics. We reported only the compiler warnings.
- **Errors after a `$:` statement whose value starts on the next
  line are on the right line.** `$: total =⏎ a + b;` was rewritten onto
  one line, so every diagnostic further down the script was reported
  one line too early.
- **A store read of an untyped `export let` is not `never`.** With
  `export let user;` and `$user?.id` in the script, the store value was
  declared before the prop got its type, and member access on it was
  an error.
- **No `typescript_invalid_feature` on a Svelte 4 project.** Svelte 4
  cannot read TypeScript itself, so its projects always transpile
  scripts first; enums and parameter properties there are not compiler
  errors.
- **`// @ts-nocheck` at the top of a module script no longer turns off
  checking** when the component also has an instance script. Only the
  instance script's comment decides, as in svelte-check.
- **A slot prop that indexes with an each-block item is typed.**
  `<slot v={map[item.id]} />` inside `{#each}` left `item` unresolved.
- **`<div is={expr}>` drops the component from the type check,** as
  svelte-check does: svelte2tsx cannot convert it.
- **`attribute_avoid_is` is reported for `is={expr}` and `{is}`,** not
  only for `is="text"`.
- **`state_referenced_locally` sees through `as`, `satisfies` and `!`**
  around a `$state(...)` initializer.
- **`customElement: true` in the Svelte config is honoured by the lint
  pass.** A `<svelte:options customElement>` no longer draws
  `options_missing_custom_element`, and every component is treated as a
  custom element.
- **Dispatched event names are found wherever the call sits.** With an
  untyped `createEventDispatcher()` under `strictEvents`,
  `dispatch('save') as boolean`, `dispatch?.('save')` and a call inside
  a class method did not register `save`, and a parent listening with
  `on:save` got a false error.
- **`--diagnostic-sources` accepts only `js`, `svelte` and `css`,** as
  svelte-check does. `ts`, `typescript` and other letter cases used to
  enable the JavaScript source; they are now dropped like any unknown
  name.

#### TypeScript 7 mode

- **`warningFilter` from the Svelte config is applied** to compiler
  warnings.
- **A project-wide compiler error holds back the type errors,** as
  TypeScript does: with a bad option in the tsconfig, svelte-check
  reports that error and the Svelte diagnostics only.
- **A `preprocess` list with no script step does not transpile
  TypeScript.** Components were read as if their scripts had been
  transpiled, and `typescript_invalid_feature` errors (enums, parameter
  properties) were missed.
- Every bug fixture is now compared with svelte-check's own TypeScript
  7 mode: 456 match, 6 differ for recorded reasons.

## [1.16.0]

The `<style>` block is now checked as svelte-check checks it: the
Svelte compiler's stylesheet errors and `css_unused_selector` run
natively, and the `css`, `scss` and `less` diagnostics come from the
same vscode-css-languageservice code svelte-check uses, after the
project's style preprocessors. Runs are faster, and a run with nothing
changed is answered from the previous one.

### Added

- **The `<style>` block is checked natively.** The Svelte compile
  errors and warnings from a component's stylesheet used to come only
  from `--svelte-warnings bridge`. The native pass now reads and
  analyzes the stylesheet as Svelte 5.60 does. It reports the `css_*`
  compile errors (such as `css_global_invalid_selector` and
  `css_empty_declaration`), and `css_unused_selector` for every
  selector that matches no element of the component. A
  `svelte-ignore css_unused_selector` comment before `<style>` and
  `--compiler-warnings` work as for other warnings.
- **CSS language-service diagnostics.** svelte-check also checks each
  component's first top-level `<style>` with vscode-css-languageservice
  (the `css` diagnostic source): syntax errors such as "property value
  expected" and lint warnings such as "Do not use empty rulesets",
  "Also define the standard property ... for compatibility" and
  "Unknown property", labelled `css`, `scss` or `less`. These were
  missing in every mode. They now run from a bundled copy of the same
  code and versions svelte-check ships, on `bun` or `node`, cached per
  component; without a JS runtime they are skipped with a note.
  `--diagnostic-sources` without `css` turns them off.
- **Preprocessed styles are checked as Svelte sees them.** When the
  Svelte config has a `preprocess` (`vitePreprocess`,
  `svelte-preprocess`, PostCSS, Sass, ...), its style preprocessors now
  run on Node, beside the type check, as svelte-check runs them. The
  CSS checks read their output and positions map back through its
  source map; a preprocessor's error is reported as svelte-check
  reports it (`svelte(style)`). Answers are cached per component, so
  only changed components are preprocessed again. The config is found
  as svelte-check finds it: the Svelte plugin's options in
  `vite.config.*`, else `svelte.config.*`, in TypeScript 7 mode too.
  Without a usable config, svelte-preprocess is the fallback when the
  project has it, as in svelte-check. A cached answer is reused only
  while every file the config and preprocessors read is unchanged.
  Needs `node`; markup and script preprocessors are not run.
- **The Svelte config is loaded as svelte-check loads it.** A
  `preprocess` the config imports or spreads in from another file now
  counts, and a config that fails to load gives each component
  svelte-check's `Error in svelte.config.js` instead of compiler
  warnings, in the default mode too.

### Fixed

- `--compiler-warnings`, a config's `warningFilter` and
  `--ignore-node-modules-warnings` no longer hide compile errors; they
  apply to warnings only, as in svelte-check.
- A bare `<style lang>` or `<script lang>` names a language, as the
  language server reads it, so the warnings svelte-check hides for
  such components are hidden.
- The `export enum` / `export namespace` explanation of
  `export_let_unused` applies to every component.
- Components inside `node_modules` (outside `src/node_modules`) get no
  Svelte or CSS diagnostics, as svelte-check skips them.
- A `<style>` ended by `</styles>` is read as the compiler reads it,
  and its text stays in the template as svelte2tsx leaves it.

### Changed

- **Faster runs.** On a 1200-component SvelteKit app a first run takes
  about 2.0 s instead of 3.0 s and a run after one edit 1.7 s instead
  of 2.0 s. Node starts earlier, is asked about each Svelte config once
  rather than once per directory, and the preprocessing cache is a
  tenth of its size.
- **A run with nothing changed is answered from the previous run.** It
  takes 0.06 s on that app instead of 0.40 s. A run stores its results
  with the modification time and size of every file it worked from:
  the workspace's components and modules, the Svelte and Vite configs
  and what they load, SvelteKit's generated types, and everything the
  compiler reads. The next run prints the stored results when none of
  that has changed and the flags are the same; any difference runs the
  check as before. SvelteKit rewriting `.svelte-kit/` with the same
  content while a check runs no longer counts as a change.
  `SVN_DISABLE_REPLAY=1` turns this off.
- **`--timings` shows the waits.** It has a line for the time spent
  waiting on script and style preprocessing after the type check, one
  for the CSS diagnostics, and marks a type check, or a whole run, that
  was replayed.

## [1.15.0]

Svelte compile warnings and errors now follow Svelte 5.60, including
its custom renderers.

### Fixed

- **`state_referenced_locally` inside declaration tags.** Svelte 5.60
  warns when a `{const x = ...}` / `{let x = ...}` tag reads state, a
  prop, an `{#each}` item (unless the block is keyed by the item), a
  keyed block's index or a snippet parameter, since the tag only
  captures the initial value. These warnings were missing. The
  warning's hint now suggests `` `$derived(...)` `` for any read in a
  variable's initializer, as 5.60 does.
- **`a11y_img_redundant_alt`** is reported on the `alt` attribute, and
  fires when `aria-hidden` is anything but bare or `"true"` (so also for
  `aria-hidden="false"`).
- **`svelte-ignore` comments.** A comment before a `<script>` (in the
  template, a start tag or `<script module>`) no longer silences
  warnings inside it, and a comment before a parenthesized template
  expression (`{/* svelte-ignore ... */ (expr)}`) applies to it again.
- **`experimental.customRenderer`** in the Svelte config is no longer
  reported as an unrecognised compiler option.
- **Type annotations in templates.** `?:` in an `{#each}` context or a
  `then` / `catch` value no longer ends the tag early, so
  `{#each rows as row: { b?: number }, i}` declares `i` again. An arrow
  function inside a bracketed template expression no longer closes it
  at the `>` of `=>`.
- **Script syntax errors in `<script lang="ts">`** now match what
  svelte-check reports. We had followed acorn-typescript's unreleased
  source; Svelte installs the 1.0.13 release. So an import that repeats
  a name is reported in acorn's words (no trailing full stop),
  `let a; import a from 'x'` and `'use strict'` with a default parameter
  are syntax errors, and `import defer`, `export default abstract class`
  and optional destructured parameters are refused as Svelte refuses
  them (acorn-rs 0.3).
- **Import columns.** An import written after other code on the same
  line kept its line but not its column, so TypeScript errors on it
  pointed at the wrong place.
- **Character references.** `&#0;` and out-of-range codes decode to
  U+FFFD, and the named references that stand for two characters decode
  to both, as in Svelte 5.60.

### Added

- **Custom renderers.** A component with a custom renderer (its own
  `<svelte:options customRenderer>`, or the `experimental.customRenderer`
  compile option) skips the DOM-only checks (accessibility, HTML
  nesting, `is`, React-style attribute names, self-closing tags,
  `<textarea>` content) and gets Svelte's errors for what needs a DOM:
  `<svelte:head>`, `<svelte:window>`, `<svelte:document>`,
  `<svelte:body>`, `on:`, `bind:`, transitions, `{@html}` and
  `css: 'injected'`. A config function can't be resolved without
  running it, so with one only a component's own option counts.
- Svelte 5.60's new compile errors: `transition_invalid_modifier` and
  `inspect_invalid_placement` (`$inspect(...)` only as a standalone
  statement or a whole `{...}` tag).
- **The `lang="ts"` hint.** A component without `lang="ts"` that fails to
  parse only because it uses TypeScript syntax gets Svelte 5.60's
  `js_parse_error` ending in "(did you forget to add `lang="ts"`?)".
  Without TypeScript, a `: Type` after an `{#each}` context or a snippet
  parameter is no longer read.

### Changed

- Calling a snippet with `.call`, `.apply` or `.bind` in `{@render}` is
  no longer an error, as in Svelte 5.60.
- The bundled port of Svelte's warnings follows Svelte 5.60.2 (was
  5.57.3).
- **TypeScript 7 mode** no longer forces `--noEmit`. As in svelte-check,
  a project whose emit would overwrite its own inputs reports that
  (TS5055) and checks nothing else.

## [1.14.0]

svelte-check's TypeScript 7 mode, with our Rust emitter as the content
mapper, and TypeScript 7.1 (the release candidate included) supported
in both modes. Two monorepo fixes from the issue tracker.

### Added

- **Experimental TypeScript 7 mode.** As in svelte-check, TypeScript
  7.1+ installed as `typescript` turns it on, and `--experimental-ts7`
  selects it with TypeScript 7.1 installed as `@typescript/native` next
  to TypeScript 5 or 6. TypeScript 7.1 then reads Svelte files itself
  through a content mapper: our emitter, run by the compiler as a
  separate process. The tsconfig needs a `contentMappers` entry for
  `@sveltejs/ts-content-mapper`; the checker puts its own mapper in its
  place, so the package doesn't need to be installed. Svelte 5 only.
  On svelte-check's language-server fixtures in this mode, 102 of 103
  give the same diagnostics as svelte-check's; the remaining one is an
  upstream bug
  ([sveltejs/language-tools#3254](https://github.com/sveltejs/language-tools/issues/3254)).
  See the README.
- **The TypeScript version decides the mode, as in svelte-check.**
  TypeScript 5 or 6 as `typescript` keeps the default (`--tsgo`) mode,
  run on TypeScript 7 from `@typescript/native`, the native preview or
  tsrs. TypeScript 7.0 as `typescript` fails with svelte-check's
  message. tsrs installed under the `@typescript/native` alias runs as
  tsrs.
- **A component outside the workspace that the tsconfig's `files`
  lists is checked** (tsgo enhancement), as the default svelte-check
  engine checks it: its errors and Svelte warnings are reported. `svelte-check --tsgo` fails on such an entry.
  `--disable-enhance` turns it off.

### Fixed

- **Imports inside a component from another workspace package resolve
  from that package** (tsgo enhancement): its own dependencies, its
  `package.json` `imports` (`#lib/*`) and references to itself, instead
  of the checking package's. No more false `Cannot find module` and
  implicit `any`. ([#91](https://github.com/harshmandan/svelte-check-native/issues/91))
- **Windows: `.ts` files no component imports are checked again.** The
  generated tsconfig wrote `include` and `exclude` with backslashes,
  which TypeScript 7 doesn't match; they are now written with forward
  slashes. ([#92](https://github.com/harshmandan/svelte-check-native/issues/92))
- **A JavaScript component outside the tsconfig's `include` is typed**
  when something imports it, instead of `any`.
- **A component's generated declaration is written even beside a
  hand-written `X.svelte.d.ts`**, as svelte-check `--tsgo` writes it, so
  a named import that only the hand-written file declares is TS2614 as
  there.
- An `{#each}` block's `{:else}` resolves names in the enclosing scope,
  as the compiler does; an inline class in parentheses is recognised; a
  virtual file's language follows the scripts svelte2tsx reads; a typed
  event dispatcher whose event key svelte2tsx can't name is rejected as
  there.

### Changed

- **Upstream moved to language-tools `master`**: untyped `$props()` is
  typed as svelte2tsx now types it, a `bind:` type error is reported at
  the directive's start, package.json `imports` that reach `.svelte`
  files map to their generated types, and a `vite.config` without a
  Svelte plugin no longer stops the search for a Svelte config.
- README: TypeScript 7.x releases and the 7.1 release candidate are the
  supported TypeScript 7 versions; the nightly preview is no longer
  documented.
- `typescript` dev pin 6.0.3, with TypeScript 7.1.1-rc as
  `@typescript/native`.
- Dependency updates: oxc_resolver 11.24 → 11.25, serde_json, blake3,
  cc, memchr and others.

## [1.13.0]

Components imported from another package of a monorepo are typed the
way the default `svelte-check` engine types them. Building from source
now needs Rust 1.98.

### Added

- **Components from outside the workspace are typed** (tsgo
  enhancement). A component imported from another workspace package
  (through its `exports`, a relative path out of the app, or a `.ts`
  barrel) or from `node_modules` gets types of its own, so its props
  type the caller: callback parameters are no longer implicit `any`,
  and a package import that resolves to a `.svelte` file is no longer
  `Cannot find module`. As in the default engine, a `svelte`-only export
  condition is not followed, a component with its own `.svelte.d.ts` is
  left to it, and the component's own errors are reported once it is
  part of the program. JavaScript components keep what
  `svelte-check --tsgo` reports for them. `--disable-enhance` turns it
  off. ([#90](https://github.com/harshmandan/svelte-check-native/issues/90))

### Changed

- **About 12% faster warm runs.** mimalloc is now the global allocator
  (measured on a 1,357-file workspace), for about 10 MB more peak
  memory.
- oxc 0.158 → 0.161. Building from source now needs Rust 1.98.
- Dependency updates: clap, anyhow, json5, globset, walkdir and others;
  `typescript` dev pin 7.1.0-dev.20261124.1; `cargo-deny-action` v2.1.4.

## [1.12.2]

Svelte config read the way the Vite plugins merge it, `@ts-expect-error`
honored on missing `.svelte` imports, and a clearer notice for
`--tsgo-experimental-api`.

### Fixed

- **`svelte({ ... })` Vite plugin options merge over
  `svelte.config.*`**, as vite-plugin-svelte merges them: the config
  next to `vite.config` (or the plugin's `configFile`, or none for
  `configFile: false`) supplies every setting the inline options leave
  out, objects merge key by key, and `compilerOptions` is validated as
  the merged object. Before, inline options replaced the whole config,
  so `experimental.async: true` kept in `svelte.config.js` was lost and
  every top-level `await` was reported. `sveltekit({ ... })` options
  still replace `svelte.config.*` entirely, as SvelteKit does.
- **`--svelte-warnings=bridge` reads options passed inline in
  `vite.config.*`.** The bridge only looked for `svelte.config.js`, so a
  SvelteKit 3 app configured through `sveltekit({ compilerOptions })`
  compiled with default options. It now gets the inline options, merged
  over `svelte.config.*` for the `svelte()` plugin; a `svelte.config.ts`
  it can't import contributes its statically readable options.
- **`// @ts-expect-error` and `// @ts-ignore` above an import of a
  missing `.svelte` file suppress its TS2307**, as they do in the
  default `svelte-check`. A satisfied `@ts-expect-error` is no longer
  reported as unused.

### Changed

- `--tsgo-experimental-api` still does nothing, and its notice now says
  so plainly: results match `svelte-check --tsgo` and can differ from
  upstream's API mode, which resolves `.svelte` files differently (for
  example a component beside a `.svelte.ts` module of the same name).

## [1.12.1]

Fixes found reviewing 1.12.0: bridge mode could fall out of step with
its worker and exit 0, a few tag readings and `svelte-ignore` comment
reads differed from the compiler, and some per-file work was repeated
or ran serially.

### Fixed

- **`--svelte-warnings=bridge` no longer falls out of step with its
  worker.** A component holding U+2028 or U+2029 reached the worker as
  two broken requests, and every later reply answered the wrong file:
  rejected components after it were dropped and the run could exit 0.
  A reply the bridge cannot read now starts a fresh worker.
- **`svelte-ignore` comments in template expressions are read only
  where the compiler still has them**: not before parentheses, not
  before an `{#each}` iterable the compiler unwraps from a cast or a
  sequence, and not in a `bind:` getter/setter pair outside the two
  bodies. A retried `{#each}` read reports its comment once per read,
  as the compiler does.
- **`svelte-ignore` before `<script>` / `<style>`** follows the
  compiler's rule for which comment is kept, counts positions in UTF-16
  units, and reports the compiler crash a runes-mode unknown code
  causes there. Comments in snippet type parameters lead the node
  acorn-typescript attaches them to.
- **`<script>` / `<style>` tags are found as svelte2tsx and
  svelte-check find them**, with the regex engine's backtracking: a
  quoted value read again as an unquoted one (`<script x="a lang=ts"c>`)
  no longer turns the script into template markup, and a failing
  `<style>` tag with many attributes no longer takes exponential time.
  `<script this this>` is accepted as the compiler accepts it.
- The not-checked notice names only components our parser rejects, not
  those svelte2tsx refuses (upstream leaves those out too).
- The compiler's white-space set is used everywhere (U+FEFF counts,
  U+0085 does not).
- Unknown ARIA names and roles get the compiler's suggestions.
- The language server's preprocessing hint also reads a top-level
  `<template lang>`.

### Changed

- Each component script is parsed once per run and shared by lint,
  emit and the import checks; the rejected-import checks share one
  resolver and run in parallel; more per-file work runs on the thread
  pool.
- acorn-rs 0.2 (the published acorn / acorn-typescript port), oxc
  0.158, TypeScript 7.1.0-dev.20261114.1 in the test setup.

## [1.12.0]

Targets Svelte 5.57.3 (the pinned compiler checkout moves from 5.55.4).
JavaScript and TypeScript in components are now read by a Rust port of
acorn and acorn-typescript, the parsers Svelte itself uses, so parse
errors match the compiler's code, message and position. Expect new
errors where the compiler rejects syntax we used to read past.

### Added

- **Parse errors read the way the compiler reads them.** Scripts,
  template expressions, `{#each}` / `{#await}` / `{#snippet}` heads,
  `{@…}` tags, patterns and declaration tags end and split where
  Svelte's parser ends them, and report acorn's and acorn-typescript's
  own errors, including strict-mode early errors and regular
  expression errors.
- **Imports of a component the compiler rejects** (tsgo enhancement)
  report what the default engine reports at those imports, also when
  the rejected component is outside the tsconfig but imported by the
  program.

### Changed

- **`--svelte-warnings=bridge` fails the run when it cannot run
  `svelte/compiler`** (no JS runtime, no `svelte` package, or a worker
  that died): the reason on stderr, nothing on stdout, exit 1. It used
  to carry on and could exit 0.
- **Bridge mode compiles every discovered component**, not only those
  in the tsconfig.
- New dependency: `stacker`, which grows the stack on demand for deeply
  nested input.

### Fixed

- Svelte 5.57.3 compiler messages, a11y role handling and analysis
  errors (`let:` beside a children snippet, exported state before
  `export let`, a tag reusing a snippet parameter).
- Eight lint rules brought into line with the compiler; element a11y
  warnings are raised in the compiler's order; script `svelte-ignore`
  comments attach to the node acorn attaches them to.
- Emit matches svelte2tsx for generic component signatures, `{@attach}`
  on components, bare `data-*` attributes, quoted single-expression
  props, `<svelte:self>`, get/set DOM bindings, `slot=` outside a slot
  position, typed `{#each}` patterns, a `<style>` nested in the
  template, and parenthesized comma sequences in attribute values.
- `bind:` attribute key errors and positions inside generated
  statements map where svelte-check puts them.
- A component whose script exports everything from a module is left
  out as upstream leaves it out; fallback-transpiled scripts are read
  as TypeScript prints them.
- **A component with a non-breaking space (or other Unicode white
  space) inside a tag is checked.** `<div class= "x">` used to be
  rejected and the file silently left out: no type errors, not counted.
  Tags now use the compiler's white-space set, and attribute names end
  where the compiler ends them.
- **Top-level `<script>` / `<style>` tags are read as the compiler
  reads them**: `<script lang = "ts">`, `<script />`, a duplicate
  attribute or a missing value report the compiler's error.
- **Declaration tags, `{#each}` patterns and nested raw-text
  `<style>` / `<script>`** end and report errors where the compiler
  does; an unterminated block comment inside a tag no longer cuts the
  tag short.
- **`svelte-ignore` comments match the compiler**: `unknown_code` is
  reported once, not once per nested node; an ignore applies to every
  node inside the one it leads (switch cases, destructuring defaults,
  catch parameters, `for` headers); `<svelte:options>` no longer hides
  the comments before the next element; comments inside template
  expressions and before `<style>` are checked; positions in
  multi-line block comments and fuzzy-match suggestions match.
- **Warnings come out in the compiler's order**: `state_referenced_locally`
  and its siblings interleave with the other script warnings.
- **Comma-sequence attribute values** map their errors to upstream's
  start and end columns, and no longer add an internal error.
- **Component props match svelte2tsx**: destructured exports (nested,
  rest, array holes), `export { x }` of a variable declared without a
  value (now required), duplicate keys in SvelteKit auto-typed props,
  and `$$Props` beside other exports. `$$props` in a TypeScript
  component no longer rejects every prop as `never`.
- **`bind:` follows the component's runes mode**: a JavaScript runes
  component no longer accepts `bind:` on every prop.
- **`style:x="{value}"`** type-checks the value as upstream does.
- **`{#each}` over a possibly-`undefined` value under Svelte 4**
  reports TS2345 as upstream does.
- **Bridge mode finds `svelte` per component** (from the file's
  directory up, then from where svelte-check-native is installed), so
  pnpm monorepos whose root has no `svelte` work.
- **Helper scripts run from a private, per-run temp directory** (mode
  0700), and early exits stop the transpile worker and remove its
  scratch directory.
- **Imports of a rejected component** drop only the diagnostics the
  rejection causes (an unused-import TS6133 is still reported), honour
  `/* @ts-ignore */` block-comment directives, and follow the
  component's fallback script only.
- Program files whose path contains ` - ` are no longer dropped from
  the import checks.
- One failed transpile worker no longer sends every component to the
  fallback printer.
- A crash exits 1 with "svelte-check failed", not 101. The check runs
  on a thread pool that falls back to smaller stacks, with a note, when
  the system refuses large ones.
- A component our parser rejects but the compiler accepts gets a note
  on stderr instead of being skipped silently.

## [1.11.1]

One fix to the missing-`.svelte`-import check.

### Fixed

- **A missing `.svelte` import is reported in a project whose tsconfig
  has neither `include` nor `files`** (tsgo enhancement). Every
  component and module beside the tsconfig is checked there, and
  `exclude` still applies. The check used to skip such a project
  entirely, so Svelte's `*.svelte` wildcard typed the import instead.

## [1.11.0]

Matches svelte-check 4.7.8, plus the unreleased `// @ts-check`
handling from its `main` branch. Adds TypeScript 7.1 nightly support
and tsrs as an opt-in engine. The enhance layer now also reports
missing `.svelte` imports from `.ts`/`.js` modules and components
the Svelte compiler can't parse. Expect new errors where any of these
apply. Upstream `language-tools` pin moves to `34a6fffc`
(svelte-check 4.7.8 + `main`).

### Added

- **TypeScript 7.1 nightlies.** Tested on `7.1.0-dev.20261106.1`. The
  full suite passes, and on the Svelte-5 control-rig app the
  diagnostics are identical to TypeScript 7.0. Use `7.1.0-dev.20261027.1` or newer, not
  `7.1.0-beta`. The beta types a missing `.svelte` import through
  Svelte's `*.svelte` wildcard (microsoft/TypeScript#64882, fixed in
  microsoft/TypeScript#64884), which adds errors beside the real TS2307.
- **`SVN_ENGINE=tsrs`** checks with [tsrs](https://github.com/oxc-project/tsrs),
  a Rust port of the TypeScript 7 checker, found in `node_modules` like
  TypeScript (platform package, wrapper, or pnpm/bun store). Opt-in only:
  without it tsrs is never used, even as the only compiler installed,
  and asking for it when it isn't installed fails the check. On both
  control-rig apps the diagnostics match the TypeScript nightly tsrs is
  pinned to (`7.1.0-dev.20260930.4`); the type-check step ran 3.5–4x
  faster with 2.7–3.1x less peak memory.
- **Missing `.svelte` imports in `.ts`/`.js` modules** (tsgo
  enhancement). The default svelte-check engine reports TS2307 for a
  missing component import in any TS/JS file it checks (`main.ts`, kit
  route modules, `.svelte.ts` runes modules), not only in components.
  Now so do we. A file counts only when TypeScript checks it:
  `// @ts-nocheck`, `checkJs` and `// @ts-check` decide.
- **Components the Svelte compiler can't parse are reported** (tsgo
  enhancement, thanks @chrisb4096-alt in #79). `svelte-check --tsgo`
  drops such a file and passes while `vite build` fails. We report what
  the default engine reports, taken from the project's own
  `svelte/compiler`: one error per file, same code, position and
  message. Without Node or svelte installed, the file is dropped as
  before.

### Fixed

- **A missing `.svelte` module is unresolved at every reference**
  (tsgo enhancement). As in the default engine, each reference reports
  TS2307 and nothing is typed through Svelte's `*.svelte` wildcard:
  namespace members read in the template, string-literal export names,
  qualified and generic type uses, `export * as`, `import()` types,
  `import x = require()`, and JSDoc `@import` tags. This also holds
  when the missing file's path leaves the workspace (`../../shared/X.svelte`).
- **Diagnostics without a file are reported** on the project tsconfig
  at 1:1, as svelte-check 4.4.7+ does. Examples: TS2688 for a `types`
  entry that doesn't resolve, TS2318 for a missing global type, and
  TS18068 for `contentMappers` without `--runExternalCode`. They used
  to be dropped.
- **`// @ts-check` / `// @ts-nocheck` in a component decides whether it
  is checked** (#3111 upstream, unreleased). Every directive among the
  comments a script opens with counts, and the last one wins.
  Diagnostics keep their real positions.
- **`.ts` entries in tsconfig `files` stay at their real path** (#3146
  upstream). A diagnostic on the generated tsconfig lands on the line
  svelte-check 4.7.8 reports.
- **package.json `#` imports resolve exactly as written** (thanks
  @chrisb4096-alt in #78). Package imports never try extensions, and an
  exact key keeps precedence over an overlapping wildcard.
- **JSDoc prop types on `export let`** are read where TypeScript
  attaches them, so the widening assertion matches upstream's.
- **`svelte.config.js` keys are read as running the config does**: of
  duplicate keys the last one wins, and a template-literal key is an
  ordinary key.
- **An escaped `in` / `instanceof` that starts the line after a class
  field initializer** reports the compiler's parse error again.

### Changed

- oxc 0.156; tokio 1.54.1 (RUSTSEC-2026-0386).

## [1.10.0]

Matches svelte-check 4.7.7. Elements are typed from Svelte's own
`svelte-html.d.ts`, a type argument on `$props()` is reported, and a
tsconfig without `include` checks every module. Expect new errors in
projects that hit any of these: svelte-check 4.7.7 reports the same
ones. On both control-rig apps the diagnostics are identical to
`svelte-check --tsgo` 4.7.7. Upstream `language-tools` pin moves to
`b1ab0637` (svelte-check 4.7.7).

### Fixed

- **`<svelte:boundary>` and custom elements are typed from
  `svelte/elements`** (#3141 upstream, thanks @AdamAugustinsky in #73).
  Elements now get their attribute types from the installed svelte's
  `svelte-html.d.ts`, as svelte-check 4.7.7 does, in place of
  svelte2tsx's JSX typings. A `{#snippet failed(error, reset)}` or
  `onerror={(error) => …}` no longer reports implicit `any` (TS7006)
  under `strict`, a wrong-shaped `onerror` handler is an error, and an
  element you add to `SvelteHTMLElements` with
  `declare module 'svelte/elements'` has its attributes checked.
- **A type argument on `$props()` is reported** (#3126 upstream).
  `$props` takes none, so `let { a } = $props<{ a: string }>()` is
  TS2558 "Expected 0 type arguments", and the props are typed from the
  destructure as for an untyped `$props()`. Type them by annotating the
  declaration instead: `let { a }: { a: string } = $props()`. The error
  used to be hidden.
- **A tsconfig with no `include` checks every module** (#3138
  upstream). With neither `include` nor `files` anywhere in the
  tsconfig chain, TypeScript checks every file beside the tsconfig. The
  generated tsconfig's own `files` list turned that into "nothing", so
  a `.ts` file no component imported went unchecked.

### Changed

- serde_json 1.0.151 → 1.0.154, unicode-ident 1.0.26 → 1.0.27 (#74).

## [1.9.1]

Fixes a gap in the no-change cache that let a new file go unchecked,
and updates oxc.

### Fixed

- **A new file is checked on the next run.** The no-change cache
  watches the directories a tsconfig `include` names so that a newly
  created file forces a real check. An entry without a glob was taken
  as a single file, so SvelteKit 3's `"include": ["src", …]` left
  `src/` unwatched: a new `.ts` file, and any error in it, went
  unchecked until the cache was cleared. A bare directory entry now
  covers everything under it, as TypeScript reads it. Fresh CI runs
  were not affected.

### Changed

- oxc 0.149 → 0.153. Building from source now needs Rust 1.97.

## [1.9.0]

SvelteKit 3 support and a faster no-change run. Components imported
through `#lib` now carry their types, failed compiler runs fail the
check the way svelte-check 4.7.6 does, and an unchanged
`svelte-kit sync && svelte-check-native` run on a 1100-component app
drops from ~6s to under 1s. Upstream `language-tools` pin moves to
`af7c6a50`.

### Added

- **`.svelte` files imported through package.json `imports`.**
  SvelteKit 3 replaces the `$lib` alias with `#lib/*`. A component
  imported as `#lib/Card.svelte` used to fall through to svelte's
  `*.svelte` wildcard, so every named import from it was TS2614 and its
  props went untyped. It now resolves to the component's types, as the
  default svelte-check engine does (`svelte-check --tsgo` has the same
  gap). On a 1100-component SvelteKit 3 app: 308 errors → 0, matching
  the default engine. Part of the tsgo-mode enhancements, so
  `--disable-enhance` turns it off.

### Fixed

- **A compiler run that does not complete fails the check** (#3133
  upstream). A compiler killed by a signal fails even if it printed
  diagnostics first, and a non-zero exit with nothing parseable fails
  instead of reporting a clean run. The error and `svelte-check failed`
  go to stderr and the exit code is 1, as svelte-check does; it was 2,
  with a machine `FAILURE` line upstream never writes here. The message
  now includes what the compiler printed.
- **`<script>` text inside a `<style>` block no longer swallows the
  real script** (#3079 upstream). A CSS comment such as `/* see the
  <script> block */` opened a script that ran on to the real
  `</script>`, so the component's script was never type-checked.
- **The compiler is found through its package's `bin` entry**, as
  svelte-check finds it, before the usual `bin/tsgo.js` / `bin/tsc`
  paths.
- **`svelte-kit sync && svelte-check-native` reuses the last result.**
  `svelte-kit sync` rewrites every generated `.svelte-kit/` file on
  each run, even when nothing changed. The no-change cache compared
  file times, so it missed every time and re-ran the full type-check.
  It now compares file contents when only the time moved.

### Changed

- **Faster file discovery.** Directories are read in parallel. This
  matters most in workspaces with a large tree beside `src/`, such as
  a native `android/` project: 0.6s → 0.28s on a 145k-file tree. The
  file order and `FILES` count are unchanged.
- **Faster check for a user `declare module '*.svelte'`.** This scan
  also walked the whole workspace on one thread before any component
  was processed. It now runs in parallel.

## [1.8.0]

Adds Android (Termux) support and updates oxc.

### Added

- **Android arm64** (#67). The `linux-arm64` binary is now a static
  musl build, so it has no glibc dependency and the same package
  installs and runs on Android. TypeScript 7 publishes no Android
  build, so install its `linux-arm64` compiler explicitly — see the
  README's Android section. The static build is within noise of the
  previous glibc one on a 1358-file workspace.

### Changed

- oxc 0.148 → 0.149.

## [1.7.0]

A parity release built from a source-level audit of every place our
pipeline decides something differently from upstream `svelte-check
--tsgo` — the svelte2tsx conversion, the diagnostic mapping and
filtering, the SvelteKit injection, the CLI surface and the compiler's
own checks — with each difference probed against upstream and ported.
The parity gate on the control workspaces was also hollow: upstream
type-checked nothing there because two components compiled to
unparsable TypeScript. It now applies a committed recipe and fails
whenever upstream could not have checked anything; both control
workspaces report exactly what upstream reports.

### Fixed

- **Bogus "Property 'fn' is missing" on every consumer** of a
  component that exports a function (#65). Named exports are now the
  component's instance members, as upstream types them.
- **No bogus `children` error on a Svelte 4 install** (#63). Slot
  content becomes an implicit `children` prop only when Svelte 5 or
  later is installed, as svelte-check does.
- **The Svelte compiler's errors are reported.** svelte-check reports a
  component's first compiler error (and drops its warnings); we now
  produce the compiler's rune, state, props, store, export, declaration,
  element, directive, block, slot, snippet and `svelte:options` errors,
  script syntax errors (`js_parse_error`, with acorn's messages and
  positions, including through TypeScript's transpile when there is no
  Svelte config), `typescript_invalid_feature`, compile-option
  validation from the Svelte config, and the compiler's crash on a
  dotted namespace. 134 of upstream's 188 compiler-error samples match
  (was 64); the rest are CSS errors or cannot occur under svelte-check.
- **Components the compiler or svelte2tsx rejects are left out** of the
  run, as upstream leaves them out: templates `parse()` throws on, and
  inputs svelte2tsx crashes on.
- **Conversion follows svelte2tsx** in many more places: `$:` targets,
  type hoisting, slot lets, `bind:this`, await/key/each blocks, quoted
  directive values, attributes on elements and components, comma
  values, root snippets, default-export shape, component events,
  SvelteKit route typing and script copies, `svelte:boundary`, script
  tags written as `<Script>` or closed with `</script >`.
- **Diagnostics land where upstream puts them**, start and end: source
  maps resolve to the user text before a generated position, component
  prop keys and implicit `children` map like upstream, and TS1117 /
  TS7028 / TS2454 / pug drops are decided on the source.
- **A syntax error in your own script is reported as yours**, never as
  our internal "overlay-syntax-error".
- **Output matches svelte-check**: file order, human output and colours,
  `NO_COLOR` / `FORCE_COLOR` / `CI`, and the CLI's error messages.
- **The overlay tsconfig is written as svelte-check writes it**
  (`rootDirs`, `paths` order, `references`, `types`, `composite`, a
  tsconfig without `include`), and invalid `include` / `exclude`
  patterns and tsconfig syntax are rejected as TypeScript rejects them.
- **Many compiler warnings now match**: scopes, runes detection,
  `svelte-ignore` handling, bidi-character warnings (including their
  order across files), accessibility and store/rune conflicts.

### Changed

- **Incremental mode is opt-in** (`--incremental`), as in svelte-check.
  A plain run never reuses tsgo's build info.
- **A solution-style tsconfig is checked as written**: a root that only
  lists `references` is no longer redirected into its sub-projects;
  svelte-check compiles nothing there and reports only Svelte warnings.

## [1.6.0]

A parity release built from an audit of every place the emit, analyze
and lint crates still read JavaScript or TypeScript by scanning bytes
instead of parsing it. Two user-reported regressions (#56, #57) came
from that class of code; the audit found twenty-five more sites, each
was compared with the upstream `svelte2tsx` source that makes the same
decision, and every one now goes through the parser. Three compiler
errors svelte-check reports were also never produced here; they are
now. Both control workspaces report identical diagnostics before and
after.

### Fixed

- **A `$:` statement no longer breaks the render function** (#56, #57).
  `$: ({ a, b } = obj)` and `$: x = y, z` were rewritten by a byte
  scanner that split on the wrong comma or parenthesis, producing a
  file tsgo could not parse — and a parse failure hides every other
  error in that file. The reactive rewrite now runs on the statement's
  AST.
- **Generated TypeScript that failed to parse** for `api.void(1, 2)`
  (a method named `void`), `$$Generic<Record<string, () => void>>`,
  `generics="T extends 'a,b', U"` and `{@debug a // note, y}`. Each
  hid the whole file's diagnostics.
- **Errors that diverged from upstream** for: `$count` after a regex
  literal containing a quote; `type A = $$Generic;` inside a comment;
  `generics="T extends () => void, U"` (the second parameter was
  dropped); `$$Generic<{ a: string, b: number }>`; each / snippet /
  then / catch patterns with quoted keys, string defaults, `=>` in a
  type or a computed key; SvelteKit `load()` with an unrelated JSDoc
  block earlier in the file; `/* @ts-ignore */` above an import;
  `bind:value={/* c */ rest.b}`; `{#each f("(")(")") as row}`; string
  literals containing `from "../…"` being rewritten on disk; `void (a,
  b)` outside a `$:` statement.
- **Runes mode is decided the way the compiler decides it**: a rune
  name in markup or a comment, or `$inspect` alone, no longer switches
  it on; `$state.raw<T>()`, template declaration tags and top-level
  `await` do.
- **`bind:this` targets keep their declaration as written.** A direct
  read before the element mounts reports TS2454 as upstream does;
  reads inside closures stay clean. Bindings with no element-side type
  (`bind:innerWidth` on `<svelte:window>`) count as assigned.
- **Runes mode is a strict-events trigger only on the generics export
  path**, as in upstream: a runes child with an untyped dispatcher
  accepts `$on` of any name.
- **The compiler's `global_reference_invalid`, `bind_invalid_name` and
  `bind_invalid_target` errors are reported**, with upstream's
  semantics: the first compiler error in a file is the only error for
  that file and replaces its warnings. `bind_invalid_name` carries the
  compiler's "Did you mean" suggestion. A top-level `$: x = …`
  declares `x`, so `$x` is a store subscription rather than an illegal
  global.
- **An unknown `bind:NAME` on a DOM element is passed as an attribute**
  (`"bind:NAME": expr`), so the element's attribute type reports it
  (TS2353) at the column upstream anchors to.
- **`$store` subscriptions are declared where upstream declares them**:
  `;let $store = __svn_store_get(store);` right after the store's own
  declaration (module scope for module-script stores, the start of the
  render function for imports), inside ignore comments. A `$name`
  whose `name` is not a store is `any`, as upstream, instead of the
  binding's own type; a self-referencing subscription (`const derived
  = $derived.by(...)`) reports the same TS2448 upstream does.
- **SvelteKit**: `export const GET = (event) => …` on a `+server` gets
  its `RequestEvent` / `Response` annotations; a `+page.js` in a
  project without `allowJs` no longer makes the compiler abandon the
  program and report 0 errors.
- **Unused-name reports match upstream.** The template no longer emits
  a `void NAME;` per identifier a tokenizer found in markup, which hid
  unused-variable reports on object keys, regex bodies, private names,
  type-only imports and write-only bind targets; a type alias sharing
  a body const's name stays in the render function so the merged
  symbol counts as read.
- **Each and await bindings resolve at value level**
  (`__svn_unwrap_arr(items)` / `__svn_unwrap_promise_like(p)`) instead
  of from a type derived from the items text, which picked the wrong
  `filter` overload and collapsed `list ?? []` to `any`.
- **A bind:value expression is read before it is assigned, and a
  catch-only `{#await}` still awaits its promise** (both upstream
  shapes).
- **Files with a pug template no longer report unused-name
  diagnostics.**

### Changed

- **MSRV 1.95 → 1.96.** Required by oxc 0.148, which needs Rust 1.96.
  `rust-toolchain.toml` moves to 1.96 with it, and the whole lockfile
  is refreshed. oxc 0.144 → 0.148 brings only parser bug fixes for the
  crates we use (stricter rejection of malformed input, a panic fix on
  escaped string export names).
- **The shim's fallback `svelte/elements` (used only when no `svelte`
  is installed) lists the `bind:` keys real svelte declares** instead
  of accepting any `bind:*` key.
- **The diagnostic mapper is exposed** for callers that run tsgo
  themselves.

### Internal

- One AST runes probe (`svn_analyze::RunesProbe`) is shared by emit,
  the props synthesiser and lint; `oxc_ast_visit` visitors replace
  every hand-written scanner, and the redundant text helpers were
  deleted. The v5-stores suite now requires all 24 fixtures to match
  their upstream-locked lists.

## [1.5.2]

A one-bug fix release completing v1.5.1's `{#await}` change: the same
inner async wrapper that standalone `{#snippet}` declarations gained
was missing on snippets written as component children, so those
reported an error on code that type-checks. No CLI or behavioral
surface changes.

### Fixed

- **`{#await}` inside a snippet passed to a component no longer
  invents TS1308.** A `{#snippet}` written as a direct child of a
  component emits as an arrow-function property on that component's
  props object, and `{#await}` emits its `await` inline — so without
  an inner `async () => {}` the overlay held an `await` inside a sync
  function and tsgo reported "'await' expressions are only allowed
  within async functions", anchored at the component's opening tag.
  Standalone snippet declarations already opened that wrapper;
  upstream svelte2tsx opens it for both. Any component taking snippet
  children (`{#snippet children()}`, a `Snippet` prop, `<svelte:boundary>`'s
  `failed`/`pending`) with an await block anywhere beneath it was
  affected.

### Internal

- **The build directory, not the test suite, was making
  `cargo test --workspace` take eleven minutes.** Cargo never removes
  anything from `target/`, and macOS defaults dev and test builds to
  `split-debuginfo = "unpacked"`, which leaves one codegen object per
  unit in `deps/` for the linked binary to reference; the directory had
  reached 552,838 files. On macOS the first execution of a newly linked
  binary blocks while its directory is scanned, scaling with the sibling
  count (0.2s in an empty directory, 21.6s at 552k), and that is paid
  once per freshly linked test binary. The profiles now use
  `split-debuginfo = "packed"`, and the same suite runs in 1m10s.
- **`scripts/ct sweep` clears the build directory by reachability.**
  Each binary's debug map names the objects it needs, so artifacts are
  kept or dropped on evidence rather than age; `--deep` additionally
  asks cargo which artifacts the current workspace claims. Both passes
  abort rather than delete when their evidence comes back empty.
- **`scripts/ct` narrates itself.** Every run appends a timestamped
  trail to `.ct.log` and stderr — what it took the lock for, who it
  queued behind, a heartbeat naming the busy processes with the run's
  CPU and any outside process competing for the machine, and a closing
  summary splitting wall clock into queued-vs-ran, written on ctrl-c
  and kill as well as clean exit. `scripts/ct status` replays it.

## [1.5.1]

A same-day bugfix release: a parity hunt across the bench fleet after
v1.5.0 turned up seven of our own bugs — five classes of invented
diagnostics, one class of swallowed ones, and misanchored positions —
each verified against upstream before and after the fix. No CLI or
behavioral surface changes beyond the diagnostics themselves.

### Fixed

- **A project reference no longer hides the tsconfig's `paths` from
  the missing-import check.** The check's resolver followed project
  references and scoped path mappings by the referenced project's
  directory, so a composite reference sitting beside the entry config
  (a common scaffold convention: `"references": [{ "path":
  "./tsconfig.node.json" }]`) covered the whole workspace with its own
  empty `paths` — every aliased `.svelte` import (`$lib/…`) fired an
  invented TS2307. TypeScript resolves a project's own imports with
  that project's paths regardless of references, and so do we now.
- **`aria-*` attributes are emitted and type-checked.** The emit
  silently dropped every `aria-*` attribute — upstream svelte2tsx has
  no such skip — so identifiers used only as aria values
  (`aria-label={label}`) fired invented TS6133 under `noUnusedLocals`,
  and aria attribute values escaped type-checking entirely. Together
  with the project-references fix this closes a 95-errors-vs-0
  divergence against upstream on a real workspace: all 95 were ours.
- **File-less config diagnostics are dropped, matching upstream's
  output.** tsgo reports an unresolvable `types` entry as a bare
  `error TS2688: …` with no file or position; upstream
  `svelte-check --tsgo` observably never surfaces these (verified: raw
  tsgo fires one against upstream's own generated tsconfig while its
  output reports 0 errors and the check completes), but we attributed
  them to the tsconfig and reported an error upstream does not.
  Position-anchored config errors still surface exactly as before.
  Relatedly, a `types` entry contributed by a sibling project
  reference is now merged into the overlay only when it resolves from
  the overlay's own context — a name satisfied only by the sibling's
  unhoisted pnpm store had no spelling that could resolve there.
- **Diagnostics in hoisted-import regions anchor on the right line.**
  The per-statement line map re-derived statement boundaries with a
  heuristic that never matched indented statements, so the whole
  hoisted region collapsed into one map entry and every diagnostic
  after a blank source line between imports landed one line high —
  verified byte-identical against upstream after the fix on a
  workspace whose five missing-module errors all pointed at the
  wrong import.
- **Narrowing flows into `{#await}` branches.** The `{:then}` branch
  was wrapped in an async arrow purely to give `await` a legal
  context; TypeScript drops narrowing for reassigned variables at
  closure boundaries, so `{#if x}` around `{#await x.p}` fired
  invented possibly-undefined errors inside the branch. The await now
  emits inline, and snippet bodies carry upstream's inner async
  wrapper so an await inside a snippet keeps its context.
- **`$props()` types that reference body values via `typeof` stay
  body-scoped.** The annotation type was force-hoisted to module
  scope with a lossy callable stub standing in for each referenced
  value, so rendering a snippet with the real, non-callable value
  fired an invented type mismatch. Nothing at module scope needs the
  type by name — the default export projects through the render
  function's return type.

## [1.5.0]

A config-resolution parity release: the tsconfig chain — `extends`
through package `exports`, `types`/`typeRoots`, `files`,
`include`/`exclude`, `paths` precedence, `${configDir}`, project
references — now behaves the way the compiler's own config lookup
does, verified case-by-case against tsgo and the upstream source.
Several classes of both invented and swallowed diagnostics disappear.

### Fixed

- **`extends` through package `exports` matches the compiler.** A
  condition or array entry whose target file is missing or invalid
  (escaping the package, `node_modules` segments, not `./`-anchored)
  now falls through to the next candidate instead of killing the whole
  base config — previously the project silently lost every option the
  base declared while tsgo happily used the fallback branch. Directory
  keys (`"./cfg/": "./configs/"`), versioned `types@>=5.2`-style
  condition keys, and exclusive-root semantics (a package with
  `exports` resolves only through it) all now behave as tsgo does.
- **`types` entries resolve where TypeScript looks.** Relative entries
  are absolutised and anchored on the entry config; declared
  `typeRoots` are probed before an entry is dropped; scoped entries
  are looked up under `node_modules/@types` roots by their mangled
  directory name (`@scope/pkg` → `scope__pkg`). Each of these
  previously classified a resolvable entry as dead — and dropping the
  sole entry also switched off automatic `@types` inclusion, turning
  every ambient reference into a spurious TS2304.
- **The user's `files` array reaches the program.** Ambient `.d.ts`
  entries loaded via `files` no longer vanish behind the overlay's own
  file set; `.svelte` entries swap to their generated sidecar the way
  upstream does. A files-listed component outside the workspace is
  reported on stderr instead of silently unchecked.
- **`include`/`exclude` scoping, `extends` precedence, and
  `${configDir}` are honoured.** `.svelte` files outside the tsconfig's
  scope are no longer type-checked into the error count (they still
  get compiler lints, matching upstream); scalar options and `paths`
  follow extends precedence rather than load order; `${configDir}` is
  substituted against the entry config rather than leaking into the
  overlay's cache directory.
- **Project references behave the way svelte-check observably does** —
  referenced projects' files are checked as ordinary sources, and a
  solution-root invocation checks each referenced app in its own
  config context instead of compiling everything under the first
  reference's options.
- **SvelteKit generated types survive deeper route shapes.** Relative
  import chains in the `.svelte-kit/types` mirror are re-anchored, so
  param-matcher routes and `parent()` data chains type correctly.
- **Diagnostics are neither invented nor swallowed.** The missing
  `.svelte`-import check no longer fires when a declaration sidecar
  (`Comp.d.svelte.ts`) satisfies the import or when the project
  declares its own `declare module '*.svelte'` wildcard — wherever the
  tsconfig pulls it in (`include`, `files`, or `typeRoots`). In the
  other direction, every diagnostic the compiler attributes to the
  overlay tsconfig is surfaced (config-validation errors were
  filtered as noise), the synthesised `$app/*` ambient fallback is
  gone (upstream reports TS2307 there, so we do too), and a run whose
  diagnostics were all filtered fails loudly instead of reporting
  clean.
- **Discovery counts what upstream counts.** Symlinked files are
  included in the `<N> FILES` denominator, matching upstream's
  `findFiles`; every discovered component is compiler-linted, not just
  tsconfig-scoped ones; and the type checker runs for every
  `--diagnostic-sources` selection, as upstream's does.

### Internal

- The warm test suite dropped from 71s to 27s (doctest pruning plus
  sharded fixture runners), and cargo/tsgo/svelte-check invocations
  now serialise through `scripts/ct` so concurrent runs cannot starve
  each other.

## [1.4.0]

SvelteKit 3 RC compatibility, plus two parity corrections and a
dependency port. Nothing here changes the CLI surface, but two of the
fixes make errors appear that previously did not — see the note at the
end.

### Added

- **SvelteKit hooks and param matchers are typed.** `hooks.server.ts`,
  `hooks.client.ts`, the universal hooks file (and their configured or
  directory forms), and `src/params/*` matchers now receive the same
  annotations upstream splices in: the handler type projected onto both
  the parameter (`Parameters<T>[0]`) and the return (`ReturnType<T>`),
  and `string`-in / `boolean`-out for a matcher's `match`. Previously
  these files were recognised but left untyped, so an ordinary
  `export const handle = async ({ event, resolve }) => …` produced two
  implicit-`any` errors that upstream does not report, while missing
  the one it does. Which module the hook types come from follows the
  installed SvelteKit — `@sveltejs/kit` before 3, `@sveltejs/kit/hooks`
  from 3 on.

### Fixed

- **SvelteKit 3's `"extends": "$app/tsconfig"` resolves.** Kit 3 moves
  its generated config from `.svelte-kit/tsconfig.json` to
  `node_modules/$app/tsconfig.json`. We only tried the literal path,
  which is a directory there, so the whole parent config was skipped
  and the project silently lost its generated `rootDirs` — the thing
  that makes `./$types` resolve from a route file. Every route-typed
  diagnostic disappeared. Package-subpath `extends` now picks up
  `.json` the way TypeScript does.
- **`types: ["$app/types"]` is kept.** Kit 3 generates
  `node_modules/$app/types/index.d.ts` with no `package.json` beside
  it; the entry was being dropped as unresolvable, costing the project
  its `App.*` interfaces and `svelte/elements` augmentation.
- **`$app/*` fallback ambients know SvelteKit 3.** The fallback used
  in workspaces where `@sveltejs/kit` isn't reachable was shaped
  entirely around Kit 2 — it declared `$app/environment` but not its
  `$app/env` replacement, missed `$app/manifest` and
  `$app/service-worker`, and knew only the removed half of
  `$app/paths`. Kit-project detection also probed only
  `svelte.config.*`, which Kit 3 removes, so a fresh Kit 3 checkout
  looked like a non-Kit project.
- **Instance-script namespaces stay in the render body.** A namespace
  is illegal inside a function and the instance script becomes one, so
  TS1235 is the correct diagnostic; hoisting the namespace out
  suppressed it and caused knock-on problems — `typeof local` inside
  the namespace resolved to a synthetic stub's shape, and the dotted
  (`namespace Foo.Bar {}`) and nested forms failed to resolve at all.
  Matches upstream, which declines to hoist for the same reason.
- **Diagnostics are labelled `ts` or `js` per file.** Every
  tsgo-derived diagnostic was hardcoded to `js`. Upstream's `--tsgo`
  surface decides per reported file — a script file by its extension, a
  component by its own `<script>` language — so a type error in a
  `lang="ts"` component read `(js)` where upstream says `(ts)`, in
  human output and the machine format's `source` field alike.

### Changed

- **oxc 0.142 → 0.144.** Named exports split into three AST node kinds,
  arrow bodies stopped being normalised into blocks, and TS module
  declarations split into external-module and namespace forms. Ported
  with no emit change: all 18 bench workspaces produce byte-identical
  diagnostics, and the emit snapshot corpus is unchanged.
- **Upstream `language-tools` submodule → svelte-check 4.7.4**
  (`d6536401` → `0bab63ae`), which is the tip of upstream's own
  SvelteKit 3 work.

### Note on new errors

Two fixes here cause errors to be reported that earlier versions
missed: TS1235 on a namespace declared in an instance `<script>`, and
upstream's return-type diagnostic on an untyped hooks handler. Both
match what `svelte-check --tsgo` reports on the same input, so this is
the tool converging on upstream rather than becoming stricter than it —
but a project sitting on either shape may see CI go red on upgrade.

## [1.3.0]

Performance release: warm no-change runs drop from ~1.4-1.8s to
~0.25s on 1100-1350-file SvelteKit workspaces (5-7x), with
byte-identical diagnostics. Plus one correctness guard and one emit
fix.

### Added

- **No-change replay short-circuit.** When nothing the type-checker
  reads has changed since the previous run — program files, tsconfig
  chain, lockfiles, generated overlays, compiler binary — the tsgo
  subprocess is skipped entirely and the previous run's diagnostics
  replay through the live mapping pipeline. Validation is a parallel
  `stat` pass (no file reads); any edited, created, or deleted input
  falls back to a real run. `SVN_DISABLE_REPLAY=1` disables the
  layer.
- **`@typescript/native` alias discovery.** Projects that keep
  `typescript@6` as their own toolchain can install the 7 engine as
  `@typescript/native@npm:typescript@7`; discovery now finds it, with
  the same >=7 version gate as the canonical package.
- **Suppressed-semantics guard.** If the generated TypeScript for a
  component fails to parse, TypeScript silently drops every semantic
  diagnostic in the program — a bad emit used to read as a falsely
  clean run. Such runs now surface a loud `overlay-syntax-error`
  internal-error diagnostic pointing at the affected source file.

### Fixed

- **Slot-attr expressions bound to a destructure-default each-binding
  emit as values, not types.** `{#each rows as { value = fallback }}`
  + `<slot v={value}>` spliced the resolved IIFE into a type
  position — a TS parse error in the generated overlay that
  (per the guard above) suppressed all semantic diagnostics for the
  project. The rewriters now preserve the value/type distinction.

### Performance

- Overlay tsconfig no longer lists every source `.svelte` file in
  `exclude` — the entries changed nothing about the checked program
  while holding tsgo's config phase at ~0.9s on a 1350-file
  workspace; now ~0.05s.
- Discovery upgrades a JS-wrapper hit to the version-matched
  platform-native compiler binary beside the wrapper's canonical
  store location (pnpm/bun symlinked installs), skipping a Node.js
  startup per run.
- tsgo spawns with `GOGC=off` + `GOMEMLIMIT=4GiB` (user-set values
  win), recovering ~10% of wall time lost to GC page churn during
  the parse burst.

## [1.2.1]

Parity patch: two classes of real error were being dropped before they
could be reported. **Expect a project that checked clean on 1.2.0 to
fail on 1.2.1 if it hits either pattern** — the errors were always
there, we just weren't surfacing them. Both have small, local fixes,
described below.

### Fixed

- **Errors on the generated render signature are reported instead of
  discarded.** Under `declaration: true` (or `composite: true`) the
  compiler must be able to name a component's props type in order to
  write its `.d.ts`. A component that declares `generics="Row, Col">`
  and a props interface closing over those parameters puts that
  interface inside the render function's scope, where the declaration
  writer can't reach it — `TS4060 Return type of exported function has
  or is using private name 'Props'`. The diagnostic landed on the
  synthesized `function $$render_<hash><…>()` line, which carried no
  source anchor, so it was dropped as scaffolding and the component
  checked clean while failing under upstream `svelte-check`. That line
  now maps to the `<script>` tag, matching upstream's position
  byte-for-byte. The fix in your own code is to declare the parameters
  on the interface: `interface Props<Row, Col>` … `: Props<Row, Col>`.
  Generic parameters synthesized from `type T = $$Generic;` are fenced
  off, so unused-parameter hints about a `<T>` list you never wrote
  stay suppressed — as upstream does.
- **Keyed `{#each}` key expressions are type-checked.**
  `{#each rows as row (rowKey(row))}` never emitted the key at all, so
  type errors inside it were invisible, and anything referenced *only*
  from a key looked dead — a prop whose sole consumer was the key drew
  a false "declared but never read" under `noUnusedLocals`. The key is
  now emitted inside the loop body, where it belongs.
- **`--emit-ts` output is stable across machines.** The
  `$$render_<hash>` token hashed the absolute source path, so emitted
  overlays differed by checkout location; it is now keyed to the
  workspace-relative path. Multi-file `--emit-ts` output is also sorted,
  so filesystem traversal order (APFS vs ext4) no longer shuffles it.
  Contributor-facing: it makes the emit snapshots portable.

### Known limitation

- Declaration-family errors (the `TS4060`/`TS4023`/`TS4025` group above)
  come from the declaration writer, which the compiler only runs under
  `noEmit` when the program is otherwise clean. So they stay hidden
  behind any unrelated type error and surface once it's fixed — one
  extra iteration, never a lost error. Upstream's default engine avoids
  this by asking the language service per file; upstream `--tsgo` has
  the same behaviour we do.

## [1.2.0]

### Added

- **Missing `.svelte` imports now surface as `TS2307`**, matching the
  default `svelte-check`. `--tsgo` (which we otherwise mirror) can't
  report these: svelte's own `declare module '*.svelte'` wildcard makes
  tsgo resolve every `.svelte` specifier — missing ones included — to
  `any`, so a bad import checks clean. The upstream maintainer notes on
  sveltejs/language-tools#2733 that tsgo's module resolution can't be
  customised for Svelte files, so this stays broken there until a stable
  TypeScript-Go resolution API ships. We recover parity ourselves for
  **every** import form — relative (`./x.svelte`), aliased (`$lib/x.svelte`
  via `tsconfig` `paths`), bare (`pkg/x.svelte` via node_modules +
  package.json `exports`), and dynamic `import('./x.svelte')` — resolving
  each with `oxc_resolver` so a diagnostic fires only on a genuine
  on-disk miss. A workspace that declares its own `declare module
  '*.svelte'` disables the check (the default engine keeps user wildcards,
  so firing there would be a false positive).
- **`--disable-enhance` flag** (and `SVN_DISABLE_ENHANCE` env var) to turn
  off the tsgo-mode enhancement checks at runtime. These divergences from
  `--tsgo` live in an isolated `svn-enhance` crate; the flag is a safety
  valve while the layer exists.

### Fixed

- **No more false `TS2695` on Svelte-4 comma-separated reactive
  statements** (`$: a, b, c, expr`) (#2973). The default `svelte-check`
  filters "Left side of comma operator is unused" for reactive deps;
  `--tsgo` leaks it. Our `$:` rewrite now turns the sequence's top-level
  commas into semicolons so each dep is a referenced statement — no comma
  operator, no diagnostic, type-checking unchanged.

## [1.1.2]

### Fixed

- **Unimported dotted component tags (`<Foo.Bar>`) surface their
  errors instead of silently passing** (#39, #40, thanks @febergs).
  The component name in the synthesized instantiation was only
  source-mapped for simple identifiers; dotted names had no token-map
  entry, so the engine's "Cannot find name" (and member-anchored
  "Property does not exist") diagnostics mapped to nothing and were
  dropped as synthesized scaffolding — a runtime crash checking
  clean. Codes, messages, and positions now match `svelte-check
  --tsgo` byte-for-byte, including member-anchored positions.

## [1.1.1]

Parity patch: fixes a false TS2769 on `$state.raw` explicit generics
(#38, thanks @JanTuck) and removes our last deliberately-laxer-than-
upstream behavior so annotated nullish state narrows exactly as it
does under `svelte-check`.

### Fixed

- **Explicit generics on `$state.raw` keep contextual typing.**
  Calls such as `$state.raw<ReadonlySet<string>>(new Set())` no longer
  produce a false TS2769. Native fallback shims now mirror Svelte's
  overloads, installed Svelte declarations remain authoritative, and
  genuinely incompatible arguments keep the engine's direct
  assignability diagnostic (TS2345 for primitives, TS2740/2741 for
  structural mismatches under tsgo) instead of the aggregate
  "No overload matches this call".

### Changed

- **Annotated nullish state declarations now narrow exactly as they
  do under `svelte-check`.** `let el: T | null = $state(null)`
  followed by a top-level truthiness guard reports the same
  "Property … does not exist on type 'never'" error upstream reports
  (which is also the runtime truth at init — `bind:this` assigns
  during mount, after the script body ran). We previously injected
  the annotation as an explicit generic into the overlay, silently
  suppressing the error and making us laxer than upstream. The fix
  is the same one upstream users apply: write the explicit generic
  (`$state<T | null>(null)`).

## [1.1.0]

Two user-reported false-positive fixes (#36, #37), a ~30-item parity
audit sweep across all four pipeline layers — every finding verified
against the real Svelte compiler before fixing — and three structural
hardenings that retire the bug classes behind them. Output on the
1000-file control benches is byte-identical before/after except where
a fix corrects a genuine divergence from upstream `svelte-check`.

### Fixed

- **`<script>` elements inside markup are template elements, not
  component scripts** (#36). A script gated behind `{#if}` (the
  conditional CDN-loader pattern) fired false "duplicate `<script>`
  block" / "malformed opening tag" errors — a false-error regression
  window since v0.8.7 (earlier versions showed a phantom "Empty
  block" warning instead). Section-ness is now decided the way the
  compiler decides it: only a script/style at the true document root
  is a section.
- **`// svelte-ignore` comments are honored at every expression
  position** (#37): object properties, array elements, call and
  `new` arguments, class members, initializers — including stacked
  comment runs and blank lines, mirroring the compiler's leading-
  comment attachment. Same-line *trailing* comments now correctly
  suppress nothing (the compiler consumes them), fixing two silent
  over-suppression cases alongside the reported false warnings.
- **Diagnostic columns after in-line script rewrites.** Diagnostics
  landing on a line the emitter had rewritten (e.g. `$state(null)`
  typing) could report a shifted column; positions now map through
  the rewrite and match upstream exactly.
- **Runes-mode detection matches the compiler**: top-level `await`
  flips a file to runes; a legacy component calling `$state(...)`
  with a store named `state` in scope stays legacy (previously
  mis-classified as runes); a regex literal containing `$state(` no
  longer flips the mode; `$derived` calls alongside a
  `svelte/store` `derived` import no longer fire a spurious
  `store_rune_conflict`.
- **Parser parity batch**, each verified against svelte 5.56.5:
  whitespace after `{` in block tags (`{ /if}`); `{#each}` headers
  with TS casts (`items as unknown as Item[] as item`) and the
  index-only form (`{#each expr, i}`); `{#await}` operands named
  `then`/`catch`; `{#snippet name<T>(...)}` generic signatures (now
  also bound at render sites); `<textarea>` children as raw text;
  regex literals after `await`/`yield`/`do`/`else`; NBSP and other
  Unicode whitespace between attributes; Unicode identifiers in
  shorthands and snippet names; `bind:x={get, set}` values containing
  generic-call commas; JS comments inside top-level tags; nested
  raw-text `<script>`/`<style>` body shape.
- **Lint scope-model parity batch**: spread arguments (`f(...xs)`),
  `for…of`/`for…in`/`catch` bindings, class expressions,
  super-classes, static blocks, computed keys, destructuring
  reassignment targets, `var` hoisting — all now tracked, closing
  false `export_let_unused` / `state_referenced_locally` /
  `non_reactive_update` fires and misses.
- **Warning order now mirrors the compiler** (parse-time warnings
  first, module before instance, source order within stages), and
  suppression semantics match exactly — including upstream behaviors
  we previously "improved on": `store_rune_conflict` is not
  suppressible, `throw new App(...)` does not warn, and only the
  nearest template comment bridges onto a `<script>` (module scripts
  now included).
- **tsconfig `include`/`exclude` matching follows TypeScript**:
  case-insensitive on case-insensitive filesystems, lexical
  directory-pattern expansion, literal `[`/`{` handling.

### Added

- **`$types` typing for JavaScript SvelteKit routes.** `+page.js` /
  `+server.js` and friends now get the same zero-config `load` /
  endpoint typing as TS routes via JSDoc injection, matching
  upstream's diagnostics on JS Kit projects.
- **Upstream's diagnostic refinements on the CLI path**: TS2322
  binding errors remap onto the offending `bind:` attribute with the
  "Cannot use 'bind:'" hint; the ConstructorOfATypedSvelteComponent
  and TS1184 message clarifications.
- **Cache version stamping.** Both cache roots are stamped and
  wiped automatically when the binary or emit schema changes —
  stale-cache poisoning across upgrades can no longer occur.
- **`scripts/diff-parse.mjs`** — differential harness parsing any
  file (or tree) with both the real `svelte/compiler` parser and
  ours, diffing normalized ASTs. The full bench fleet (9,335 files)
  parses identically modulo four files hitting one documented,
  intentional divergence.

### Changed

- Internal: template/script section detection, the lint script
  walker, and script-rule traversal were each consolidated onto a
  single mechanism mirroring the compiler's own architecture
  (parser-stack section detection; one shared AST walk with one
  ignore stack). Net −450 lines; no behavior change beyond the fixes
  above.
- The release publish command is `npm run publish` (was
  `publish:all`).

## [1.0.2]

### Fixed

- **`npm install` no longer ERESOLVE-fails in projects holding
  `typescript` 6.** npm range-checks optional peer dependencies that
  are present in the tree, so 1.0.1's `typescript: ">=7.0.0"` peer
  made the wrapper uninstallable next to a TS6 toolchain — the exact
  mixed setup (TS6 for the build, tsgo for checking) the discovery
  version gate exists to support. The peer range is now `*`; engine
  fitness (7+) is enforced at check time by discovery.

## [1.0.1]

Support for stable TypeScript 7 as the check engine (#34, thanks
@maxffarrell), with a version gate that keeps mixed-version projects
safe.

### Added

- **Stable `typescript` 7+ as the check engine.** TypeScript 7 ships
  on the standard `typescript` package with the native `tsc` binary
  (`@typescript/typescript-<platform>` optionalDependencies).
  Discovery prefers it — platform-native binary first, then the
  `bin/tsc` wrapper — with `@typescript/native-preview` (tsgo) as the
  fallback for projects that haven't moved yet. `TSGO_BIN` override
  unchanged.

### Fixed

- **`typescript` 6 and below is never picked up as the engine.** The
  `typescript` package's `bin/tsc` below 7 is the JavaScript compiler,
  and nearly every workspace has typescript 5/6 installed for its own
  toolchain. Discovery gates the package on `version >= 7` (hoisted,
  pnpm/bun store, and `diff-emit` probe paths alike), so a project can
  keep `typescript@6` for its build while type-checking with tsgo.
- The npm wrapper now declares both engines as **optional** peer
  dependencies, so single-engine installs (tsgo-only or stable-only)
  don't get unresolved-peer warnings.

### Changed

- Dependency refresh: oxc 0.137 → 0.139 (parser-side perf: AST nodes
  allocated directly in the arena, faster JSX-name parsing; no
  behavior change — emit snapshots byte-identical).

## [1.0.0]

First stable release. The CLI surface, output formats, exit codes, and
diagnostic parity with upstream `svelte-check --tsgo` have been stable
across the 0.8–0.9 line; 1.0.0 marks them as the supported contract.
Scoreboard at release: both 1000-file mid-migration control rigs at
per-diagnostic parity with upstream, 125/125 enforced upstream lint
validator fixtures passing, 53/78 upstream LS diagnostic fixtures
strict-passing, upstream sanity suite 10/10.

### Added

- **Zero-config `+error.svelte` props** (upstream parity, svelte-check
  4.7.2). An untyped `let { error } = $props()` in a `+error.svelte`
  route gets `error: App.Error` injected into the synthesized props
  shape, typed by the app-wide ambient interface from `app.d.ts` /
  `@sveltejs/kit`. Basenames with an `@group` suffix are excluded,
  matching upstream's exact-stem rule.
- **Svelte-4 auto-closed elements.** The template parser now closes
  open HTML elements per the compiler's `closing_tag_omitted` table
  (`<li>`, `<td>`, `<p>`, …) instead of requiring explicit close tags,
  matching upstream's parse of legacy markup.
- **Doctype-shaped tags** are parsed and stripped from the overlay
  instead of tripping the template walker.
- **Parse-error reporting** for stray block terminators (`{/if}` with
  no open block) and sources that end inside an opening tag — both
  previously stopped the parse silently.
- **JS-mode overlays project the full render-result surface**
  (`props`/`events`/`slots`/`bindings`/`exports`), closing the
  `.svelte + <script>` (non-TS) gap with TS-mode component typing.
- **Runes-mode deprecation warnings** for `<svelte:options accessors>`
  and `<svelte:options immutable>`, mirroring the compiler.

### Changed

- **Large performance batch.** Source reads, overlay writes, cache
  writes, and kit-inject/collision passes all fan out over rayon; the
  check session is split-phase so overlays are written inside the emit
  fan-out; diagnostics buffer through one locked stdout writer; the
  tsgo wait loop wakes on pipe EOF instead of a 50 ms poll; hot
  template scans ride memchr; script bodies parse once and share the
  program across lint consumers. Control-rig medians (cold/warm):
  c4 2.84 s / 1.30 s, c5 4.32 s / 1.77 s — roughly 10–20% faster warm
  than the 0.9.x line.
- Dependency refresh: oxc 0.135 → 0.137, phf 0.14, camino 1.2, and
  anyhow 1.0.103 (RUSTSEC-2026-0190).

### Fixed

- Emit parity: synthesized `$$ComponentProps` widens for non-simple
  `$props()` destructure elements; unannotated export-specifier props
  type as `typeof <local>`; `$bindable` detection unwraps `as`-casts;
  rune store-exclusion is contextual like upstream; slot-let owners
  are stashed only for components with `let:` directives; top-level
  snippet params splice verbatim with token-map coverage; `{#each}` /
  `{#await}` headers accept any whitespace around `as` / `then` /
  `catch`.
- Config resolution: `warningFilter` / `runes` resolve per file with
  nearest-config-wins semantics; CommonJS `module.exports` config
  files load; an allowlist `warningFilter` no longer collapses to
  drop-all; tsconfig `include`/`exclude`/`files` follow TS `extends`
  precedence; tsconfig globs no longer cross path separators.
- Diagnostic mapping: kit-types mirror diagnostics re-attribute to the
  user's `.svelte-kit` tree; diagnostics on injected kit-original
  sources drop; the duplicate-key filter is restricted to synthesized
  template positions; transition TS2554 is only dropped for the
  3-argument contract.
- A11y lint pass: ancestor checks walk past component / snippet /
  `svelte:element` frames; name-based attribute checks run on
  expression and shorthand attributes; dynamic `role` disables
  role-supports-aria-props; labelled and contenteditable-bound
  headings are exempt from `a11y_missing_content`; href-less anchors
  get `a11y_consider_explicit_label`; `svelte-ignore` comment parsing
  matches upstream's comma and text-sibling rules.
- CLI: the `COMPLETED FILES` denominator matches upstream exactly;
  member calls named like runes no longer flip a file into runes mode.

## [0.9.6]

Upstream-parity release closing four confirmed divergences found by
auditing recent `sveltejs/language-tools` changes against our
reimplementation, plus new support for reading Svelte/Kit settings from
`vite.config`. Both 1000-file mid-migration control rigs stay at parity
with upstream `svelte-check --tsgo`.

### Added

- **Read Svelte/Kit config from `vite.config`.** Since SvelteKit 2.62
  (svelte/kit#15944) the `warningFilter`, `kit.files`, and
  `compilerOptions.namespace` settings we consume can be passed inline
  to the `sveltekit()` / `svelte()` Vite plugin instead of
  `svelte.config.js`. We statically extract them from the plugin's
  inline options object and prefer `vite.config` over `svelte.config`,
  mirroring upstream `@sveltejs/load-config`. Discovery is
  workspace-dir-only; `--config` accepts either file. When the options
  aren't statically resolvable (bare `sveltekit()`, aliased import, or
  computed argument) we fall back to `svelte.config.js` — so this only
  ever adds correct extractions, never a wrong one.
- **`<svelte:options runes>` honored by emit.** An explicit
  `runes` / `runes={true}` option now forces runes mode even when a
  component has no `$state`/`$props` call markers, matching upstream
  svelte2tsx's `ExportedNames.isRunesMode`. Such components get the
  callable `Component<>` default-export shape and narrowed events
  instead of the legacy isomorphic shape.
- **`+server.ts` handler return types.** SvelteKit endpoint handlers
  (`GET`/`POST`/…/`fallback`) now get a return-type constraint —
  `Promise<Response>` for `async`, `Response | Promise<Response>`
  otherwise — so returning a non-`Response` value fires TS2322, matching
  upstream (svelte2tsx #2966).
- **In-tag `@ts-ignore` / `@ts-expect-error` comments** placed between
  a start tag's attributes are now threaded into the overlay so the
  directive suppresses the diagnostic on the following attribute
  (svelte2tsx #2950).

### Fixed

- **Inherited config-option errors on the overlay tsconfig now
  surface.** A removed/deprecated compiler option in the user's own
  `tsconfig.json` (e.g. `outFile`, `baseUrl` → TS5102) was being
  dropped along with our overlay's structural noise. Compiler-option
  validation diagnostics attributed to the overlay are now surfaced —
  they are inherited via `extends` and upstream `svelte-check --tsgo`
  reports them — while genuine overlay-only artifacts stay filtered.

## [0.9.5]

Parity-and-correctness release. A large sweep of upstream-divergence
fixes from an exhaustive audit — binding type-checks, accessibility
rules, reactive-statement handling, Unicode identifiers, and lint-rule
gating — plus support for `compilerOptions.namespace: 'foreign'` and an
internal reorganization of the analyze/cli crates. Lint-validator
coverage holds at 125 / 125 enforced fixtures passing; both 1000-file
mid-migration control rigs stay at parity with upstream
`svelte-check --tsgo`.

### Added

- **`compilerOptions.namespace: 'foreign'`** support. When a
  `svelte.config` selects the foreign namespace (custom-element /
  non-HTML targets), attribute names are no longer lowercased — case is
  preserved through emit, matching upstream svelte2tsx.

### Fixed

Binding diagnostics:

- Two-way `bind:checked` / `bind:files` now type-check the bound value
  against the slot type.
- Element-native one-way bindings resolve their type by tag.
- `bind:group` emits a widening reassignment instead of over-narrowing.

Template / emit:

- DOM attribute names lowercase to match upstream `transformAttributeCase`.
- In-tag JS comments parse instead of raising a fatal parse error.
- Single-line `{@const}` surfaces in-expression errors.
- Unicode identifiers in `{@const}` bindings, store refs, and template
  refs are no longer truncated.
- Exported functions emit as `typeof name` rather than a reconstructed
  signature; destructured export names surface in the Exports type;
  props are no longer synthesized from exports in runes mode.

Accessibility (svn-lint):

- 40 missing `doc-*` / `graphics-*` non-interactive roles added.
- `a11y_hidden`, `a11y_img_redundant_alt`, and several rule-gating
  conditions aligned with upstream's exact firing (including
  control-block flag reset at element boundaries and `svelte-ignore`
  handling on script rules).

Config / CLI:

- `svelte.config` is discovered in the workspace directory only, not by
  walking up to the filesystem root — mirrors upstream's
  `traverse: false`, fixing ancestor-config leakage in monorepos.
- `tsconfig` `paths` distinguishes an absent key from an explicit empty
  one when merging chained configs.

### Changed

- **Internal reorganization (no behavior change).** The event-dispatcher
  concern split out of `analyze/props.rs` into `events.rs` (mirroring
  upstream's `ExportedNames.ts` / `ComponentEvents.ts` split);
  Svelte-AST analysis (`{@const}`-placement validation, parse-error
  mapping) moved out of the CLI binary into library crates; embedded-TS
  byte scanners replaced with `oxc` AST walks; dead modules and empty
  scaffold files removed.

## [0.9.0]

Minor release. Adds support for Svelte 5 declaration tags and a
`--config` flag, bumps the reviewed upstream `language-tools` pin to
`32556dbf` (svelte-check@4.4.x), and routinely bumps oxc to 0.135.
Lint-validator coverage holds steady at 125 / 125 enforced fixtures
passing.

### Added

- **Svelte 5 declaration tags `{const x = y}` / `{let x = y}`**
  (mirrors upstream language-tools #3033). Bare declaration tags —
  distinct from `{@const}` and freely placeable anywhere in markup —
  now parse and emit as real `const` / `let` declarations in the
  template-check scope, with type annotations preserved and
  column-precise diagnostics. A `{let label: number = …}` whose
  initialiser violates the annotation now fires TS2322 at the exact
  source column, matching upstream's `declaration-tag.v5` fixture
  byte-for-byte.
- **`--config <path>`** (upstream #3031 / #3066). Override Svelte-config
  discovery with an explicit `svelte.config` / `vite.config` path for
  projects whose config has a non-standard name or location. Resolves
  against the workspace; a missing path exits 2.

### Changed

- **Upstream `language-tools` pin bumped to `32556dbf`**
  (svelte-check@4.4.x). Beyond declaration tags, this locks parity —
  via upstream's own fixtures — for snippet hoistability with component
  references (#3032), a prop named `slot` inside Svelte 5 snippets
  (#3030), and array binding holes in destructured exports (#3058). All
  three were already at parity; they are now covered by the upstream
  corpus directly.
- **`--tsgo-experimental-api` is accepted as a no-op.** Upstream
  svelte-check's `test-sanity.js` (our `upstream_sanity` parity gate)
  exercises this flag and expects identical output; svelte-check-native
  always type-checks with tsgo, so it produces the same diagnostics.
  Passing it prints a one-line, warning-colored stderr nudge that it
  isn't needed.

### Dependencies

- oxc 0.129 → 0.135, serde_json → 1.0.150, memchr → 2.8.2, plus the
  cargo-deny GitHub Action bump. The oxc jump compiles and behaves
  identically — our exhaustive AST matches still gate the upgrade.

## [0.8.7]

Patch release. Closes a parity gap where a fatal Svelte compile error
went undetected, brands the human summary line, and lands an
output-preserving pipeline perf pass. Lint-validator coverage holds
steady at 125 / 125 enforced fixtures passing.

### Fixed

- **`const_tag_invalid_placement` is now detected** (gh#30). A
  `{@const}` placed outside its allowed host — e.g. inside a plain
  `<a>` rather than as the immediate child of the enclosing
  `{#each}` — is a fatal error the real Svelte compiler (and
  upstream `svelte-check`) throw during analysis. The default
  `native` mode skips that phase, so such a file previously checked
  clean. We now mirror upstream's allow-list exactly: a `{@const}`
  is legal only as the immediate child of a block (`{#if}` /
  `{:else if}` / `{:else}` / `{#each}` / `{:then}` / `{:catch}` /
  `{#key}` / `{#snippet}`), a component, `<svelte:fragment>` /
  `<svelte:boundary>` / `<svelte:component>`, or a plain element /
  `<svelte:element>` carrying a `slot` attribute.

### Changed

- **Human summary line now reads `svelte-check-native found …`** so
  it's clear which checker ran. Machine / machine-verbose output is
  unchanged — byte-compatible with upstream for editor integrations.

### Performance

- **Fewer redundant per-file parses.** The lint pass parsed each
  `.svelte` file twice (runes inference + the rule walk); runes mode
  is now resolved from the document the walk already parses. The
  native compile-error pass (parse errors + `{@const}` placement) was
  the one serial full-corpus parse on the critical path and now fans
  out over rayon. And the lint batch no longer copies every file's
  source text before borrowing it. All three are diagnostic-preserving:
  the strict `ls_diagnostics` multiset gate, `emit_snapshots`, and the
  c4/c5 control rigs produce byte-identical output.

## [0.8.6]

Patch release. Closes four upstream parity bugs in the lint /
template-parser layer, plus the routine dep bump to oxc 0.129 and
the cargo-deny GitHub Action to 2.0.18. Lint-validator coverage
holds steady at 125 / 125 enforced fixtures passing.

### Fixed

- **`a11y_no_static_element_interactions` now fires on dynamic
  `<svelte:element>`** with a literal `this="div"` (or any string
  literal that resolves to a static element name), matching
  upstream svelte-check.
- **Nested `<style>` content is treated as raw text** by the
  template scanner, so JS-looking selectors inside a style block
  no longer confuse the mustache walker.
- **Regex literals inside mustache expressions are scanned as
  regexes,** not as a `/` operator followed by stray tokens —
  fixes spurious parse errors on `{value.replace(/foo/g, '')}`
  patterns.
- **React-style prop names are accepted on components.**
  `<Comp aria-label="x">` and similar dashed identifiers no
  longer parse-error.

### Changed

- **`oxc_*` 0.128 → 0.129.** Internal allocator + parser bug
  fixes; no API-surface impact on our crates. Closes #22.
- **`EmbarkStudios/cargo-deny-action` 2.0.17 → 2.0.18** in the
  supply-chain CI workflow. Closes #21.

## [0.8.5]

Patch release. Closes the v0.7.2 emit regression on Svelte-4
components (control-svelte-4 control-rig: 70 → 5 errors,
restoring the v0.7.0 zero-error baseline modulo 5 valid user
bugs that the tighter typing now correctly surfaces) plus the
overlay-tsconfig parity refactor and a chain of secondary emit
fixes. Net effect across the 24-bench fleet: **-264 errors**
vs the v0.7.0 baseline, 12 byte-perfect matches, 8 improved
benches (cobalt-web, cryptgeon, layerchart, palacms -252,
threlte-flex/rapier/theatre/xr).

### Fixed

- **Markup-only `.svelte` files no longer silently zero out every
  diagnostic.** A `.svelte` file with no `<script>` tag (or a
  `<script>` without `lang="ts"`) emits a `.svelte.svn.js` overlay.
  Pre-fix every overlay landed in the overlay tsconfig's
  `compilerOptions.files`; listing a `.js` file there made tsgo
  fire TS6504 ("file is a JavaScript file. Did you mean to enable
  the 'allowJs' option?") fatally under the default `allowJs:
  false`, aborting diagnostic emission for the entire program and
  silently masking real errors elsewhere. `.svn.js` overlays now
  reach tsgo through a `<cache>/svelte/**/*.svn.js` `include`
  glob instead — tsgo's own `allowJs` gate decides whether to
  load them, matching upstream `svelte-check` parity (a `.js`
  overlay only enters upstream's program when the user opted into
  `allowJs: true`). Closes #16.
- **Empty-Props Svelte-4 components with default slots no longer
  fire TS2322 on every consumer.** v0.7.2's `Record<string,
  never>` fallback for empty-Props (intended to fix `bind:this`
  false positives — exported methods leaking as required props)
  produced an unsatisfiable type when intersected with `{
  children?: any }` for components with `<slot/>`: TS's index-
  signature rules collapsed `Partial<Record<string, never> &
  {children?: any}>` to a `[k: string]?: never`-bound shape that
  rejects any `children` value not assignable to `never`.
  Consumers passing implicit-children (`<StartLayout>...</StartLayout>`
  Svelte-4 default-slot syntax) fired TS2322 at every call site.
  Mirror upstream's `__sveltets_2_PropsWithChildren` shape via a
  new `__SvnSvelte4SlotedProps<P, Widened>` helper that widens to
  `any` when `P extends Record<string, never>` AND the component
  has a default slot — same workaround upstream's source comments
  out as "the alternative is non-fixable type errors because of
  the way TypeScript index signatures work." control-svelte-4:
  70 → 14 → 5 errors via this fix + the prop-widening scanner +
  void-sequence rewrite + dispatcher/bubble overlap +
  `<svelte:self>` ctor + `<svelte:element>` bubble.
- **Prop-widening trailers (`X = undefined as any;`) no longer
  attach to the wrong line.** Two scanner bugs in
  `script_body_rewrites`: (1) post-name whitespace skip used
  `is_ascii_ws` (which includes `\n`), so `let placeholder\nlet
  autofocus = false` was misread as one declarator with
  `autofocus`'s `=` attributed to `placeholder`; the trailer
  for `placeholder` then landed AFTER autofocus's statement, and
  autofocus lost its own widening. (2) The walk-loop's `\n`
  continuation detection treated `/` as a continuation operator,
  causing `let X = init // comment` to walk into the comment text
  and bury the trailer inside it. Both fixed via a new
  `is_horiz_ws` helper, `skip_to_decl_continuation`, and a
  `line_continues` predicate that excludes `//`/`/*`/`*/`.
- **`void (a, b, c)` and `$: (a, b, c)` reactive-dep idioms no
  longer fire TS2871.** Svelte-4's "list reactive deps without
  using their values" pattern produced sequence expressions whose
  comma-LHS values had no side effects. Rewrite to `void [a, b,
  c]` and `$: void [a, b, c]` post-emit — array-element position
  satisfies the strict-mode "expression must be used" check.
- **Dispatcher + bubble same-name event override now produces
  `CustomEvent<any>`, not the bubble's exclusive type.** Mirrors
  upstream `ComponentEvents.ts:283-286, 304` — when an event
  name appears in BOTH the typed dispatcher AND the bubbled-event
  list (DOM or component), the duplicate-property-key-last-wins
  pattern emits `'name': __sveltets_2_customEvent` last in the
  events object, widening to `CustomEvent<any>`. Closes a c4
  false positive on `<Component on:menuOptionSelected={({detail})
  => detail.folderId}>` when the component dispatches the event
  with payload `{folderId, optionId}` AND bare-forwards the same
  name from a child whose payload is `{id, optionId}` — pre-fix
  bubble won exclusively, dropping the dispatcher's payload.
- **`<svelte:self on:event={({detail}) => …}>` no longer fires
  TS7031 on the `detail` destructure.** Two coupled changes in
  the type shim: `__svn_ensure_component`'s Component branch
  widened the events default from `Record<string, any>` to
  `Record<string, CustomEvent<any>>` so `$on`'s callback contextually
  types the destructure parameter; and `__svn_self_default`'s
  Component generic Exports param tightened from `any` to `{}`
  to prevent the intersection `SvelteComponent<...> & any & ...`
  from collapsing the instance type to bare `any` (which would
  defeat the contextual typing).
- **`<svelte:element on:click>` now bubbles a `MouseEvent`, not
  `CustomEvent<any>`.** Pre-fix the bubbled-DOM-event collector
  gated on `Body` and `Window` only, so `<svelte:element>` events
  fell through to the lax index sig. Now also handles `Element`
  (the dynamic-tag form) with `BubbledDomEventScope::Element` —
  same path upstream svelte2tsx routes through
  `__sveltets_2_mapElementEvent`.

### Changed

- **Overlay tsconfig structure aligned with upstream `svelte-check`.**
  Five-step refactor (commits `7fd098e7`..`a61a0d69`):
  source `.svelte` paths now land in overlay's `exclude`; user
  `include` patterns flow verbatim (no more `drop_svelte_only`
  filter); `<cache>/svelte/**/*.d.svelte.ts` baseline glob added;
  per-pattern virtual projection of user includes mirrors
  upstream's `virtualInclude` shape. Functional-correctness
  improvement on real-world benches: layerchart -17, palacms
  -252, threlte-flex -2, threlte-rapier -1, threlte-theatre -2,
  threlte-xr -2, cobalt-web -2, cryptgeon-frontend -5.

  ONE intentional divergence: `.svn.ts` overlays remain in
  `compilerOptions.files` rather than reaching the program via
  the `.d.svelte.ts` re-export chain. The `export *` re-export
  shape doesn't preserve enough type information for tsgo to
  type-check Svelte 5 snippet props at the consumer site
  (observed on shadcn-docs: 0 → 111 spurious TS7031 when
  overlays were dropped from `files`). Same class of intentional
  divergence as `kit_types_mirror`, `__svn_self_default`, the
  `.svn` infix, and the baseline cache glob.

## [0.8.3]

Patch release. One user-reported false positive.

### Fixed

- **`class:!font-semibold={cond}` and other Tailwind-sigil class
  directives no longer false-positive as TS2353.** The directive-name
  scanner used an alphanumeric/`-_:.$|`/`[` allowlist outside
  brackets, so a `!` byte (Tailwind v4's important-modifier prefix)
  truncated the name to `class:`. Recovery then re-parsed the rest
  as a plain DOM attribute, and tsgo correctly flagged it as an
  unknown prop. The fix mirrors upstream Svelte's `read_tag` rule
  (`compiler/phases/1-parse/state/element.js`): outside brackets,
  terminate only on `\s = / > " '` (plus `<` for malformed-tag
  recovery) — every other byte is part of the name. `!`, `*`, `&`,
  and any future Tailwind sigil now round-trip without per-character
  changes. Closes #14.

## [0.8.2]

Patch release. Two user-reported false positives.

### Fixed

- **`<!-- svelte-ignore <runtime_code> -->` no longer warns.** Codes
  in upstream's `IGNORABLE_RUNTIME_WARNINGS` set
  (`ownership_invalid_binding`, `ownership_invalid_mutation`,
  `await_waterfall`, `await_reactivity_loss`,
  `binding_property_non_reactive`, `state_snapshot_uncloneable`,
  `hydration_attribute_changed`, `hydration_html_changed`) are now
  recognised, matching upstream's `extract_svelte_ignore.js` union of
  compile + runtime codes. Closes #11.
- **TS2304 false positive on snippets referenced from `<script>` is
  gone.** `let x = mySnippet` referencing a top-level `{#snippet
  mySnippet(...)}` now resolves: the snippet's name is forward-
  declared at the `$$render` function-body scope (matching upstream
  svelte2tsx's `hoistSnippetBlock` behaviour). The inner-IIFE hoist
  also consolidated body + signature into one arrow, so the user's
  `(params)` site appears once in the overlay instead of twice —
  drops a duplicate `noImplicitAny` diagnostic under `strict: true`.
  Closes #10.

## [0.8.0]

Minor release. 149 commits of upstream-parity convergence. The
LS-diagnostic fixture suite (78 upstream language-server
diagnostic fixtures, strict `(file, line, character, code)`
matching) climbed from **35 → 53 passing** through 22 R-Conv
rounds. Bench parity held identical to the v0.7.0 baseline:
control-rigs at 1124/0/2/2 and 1357/0/49/17 throughout. No
regressions; every commit moved overlay shape closer to upstream
svelte2tsx.

### Added

- **`--include-suggestions` CLI flag.** Default off — preserves
  v0.7.x bench-parity bytes-identical. With it, hint-severity
  diagnostics (TS6133 / 6192 / 6196 / 6385 / 6387) flow through
  as `severity: "HINT"` in machine-output, matching upstream
  language-server's `getSuggestionDiagnostics` semantics.
  Required for editor integrations parity-checking against
  language-server expectations. Implementation: appends
  `--noUnusedLocals` and `--noUnusedParameters` to tsgo's argv
  when on, then post-classifies the surfaced codes to Hint with
  a same-line-import-error filter that mirrors upstream LS's
  behaviour (drops 6133 on `import` lines that ALSO carry
  TS2307 — matches upstream's expectation that unresolved-module
  symbols don't flag as unused).
- **Per-diagnostic bench parity mode.** `bench.mjs --mode parity
  --diagnostic-detail` now runs ours + upstream + upstream
  `--tsgo` with `--output machine-verbose` and prints symmetric
  diff per (file, line, col, code) tuple. Per-bench allowlist
  at `bench/.parity-exceptions.json` (only path under `bench/`
  tracked in git); stale entries decay with a warning so the
  file stays current.
- **SvelteKit test-app bench targets.**
  `scripts/bootstrap-kit-bench.mjs` shallow-clones
  `sveltejs/kit` into `bench/_kit/` and `pnpm install`s at the
  monorepo root. Each app under `packages/kit/test/apps/` then
  works as a `bench.mjs --target` arg — useful for
  framework-author-specific edge cases (`amp`, `dev-only`,
  `embed`) the real-world bench fleet doesn't exercise.

### Emit-shape parity gains

- **Event surface ported in full.** Replaces the pre-v0.7.2
  partial coverage with full upstream parity:
  `createEventDispatcher` detection moved to AST-based scanning
  (was substring scan); typed dispatcher event projection;
  untyped synthesis from string-literal calls; bubbled DOM events
  from `<Child on:NAME />`; `svelte:body` / `svelte:window` event
  projection; `<svelte:component>` / `<svelte:self>` /
  `<svelte:boundary>` instantiation through the same walker;
  `strictEvents`-attr and runes-mode `$$Events` synthesis;
  multi-import alias resolution; precise event-name typing on
  child-component event directives.
- **SlotHandler port (Stages 1-7).** Upstream's
  `SlotHandler.ts` (slot-attr expression rewriting + slot-def
  model + each/await/let-forwarded resolution) ported in seven
  stages. `$$Slots` interface override emission, multi-part attr
  emission, and slot-attr shadow-stack scoping all fall out of
  this work. Closes the LS fixture `$$slots` and unblocks
  consumer-side typed slot scenarios across the bench fleet.
- **Runes void-emit selectivity** (R-Conv #21, V5 Phase 4). For
  `$props()` destructure entries, only `$bindable()` props get
  the post-decl `void <name>;` reference — non-bindable entries
  are exposed for upstream-style TS6133 firing under user
  tsconfigs that opt into `noUnusedLocals: true`. Mirrors
  upstream `ExportedNames.ts:197-204` byte-for-byte.
- **`data-*` attribute `__svn_empty` wrap.** Closes a
  long-standing divergence: `should_skip` in
  `crates/emit/src/nodes/attribute.rs` previously dropped
  `data-*` attribute value expressions entirely. v0.7.2's
  blanket void emission masked the consequence; V5 Phase 4's
  selective void exposed it as TS6133 on identifiers used only
  via `data-foo={prop}`. Fix: new `__svn_empty` shim mirroring
  upstream `__sveltets_2_empty` (svelte-shims-v4.d.ts:139),
  emitted as `...__svn_empty({"data-foo": value})` —
  type-erasing spread that injects nothing into the strict
  typed-attr interface but keeps the value referenced.
  Carve-out for `data-sveltekit-*` (typed by svelte-jsx
  directly, no wrap) — matches upstream `Attribute.ts:86`
  predicate exactly.

### Architecture

- **`walk_statement_descend` canonical Statement visitor.**
  Extracted `crates/analyze/src/ast_walk.rs` with a single
  visitor + `WalkNode` enum; ported all 7 ad-hoc Statement
  walkers (dispatcher locals, source-order dispatcher,
  slot-attr rewriter, etc.) onto it. Compiler-enforced
  exhaustiveness on `Statement` variants closes the bug class P3
  of `notes/PARITY_TESTING_PLAN.md` calls out — every new oxc
  Statement variant we don't handle becomes a build error rather
  than a silent skip. Same discipline on the expression side via
  `collect_function_body_stmts`.

### LS-diagnostic suite — 22 R-Conv rounds (35 → 53 passing)

Each round closes one cluster of upstream-LS divergences,
locked by strict-position assertions. Selected highlights:

- **#1-#9 foundational**: component-bind name anchor, style-
  directive bare arm, `__svn_each_items` constraint,
  alt-language script suppression, `__svn_ensure_right_props`
  for `$$Props`, fallback `SvelteHTMLElements`, transition
  wrapper + TS2554 filter, shim infer-constraints.
- **#10-#13 D-iii slot-let port**: no-shadow scoping, TokenMap
  + void suppress, slot-let suppresses implicit children.
- **#14-#18**: snippet props post-instance destructure, cache
  ambient skip when user has one, JS overlay `@ts-check` hoist
  + JSDoc preserve, draw shim + transition token-map,
  `{#await}` promise expression token-map.
- **#19 D-ii**: Svelte-4 `export function` / `export class` as
  bindable prop, Component shim shape, literal `$$bindings`
  post-instance check.
- **#20 Batch 2**: pug post-filter, `<slot>` synthesis via
  `__svn_create_slot<$$Slots>()`, JS snippet hoist + JSDoc-aware
  destructure, `$$Generic` class-wrapper, drop blanket
  `def_assign_names` from typed-uninit lets, `svelte:element`
  bind:this narrows via createElement, TokenMap on component
  name in `__svn_ensure_component`.
- **#21-#22 V5 priority**: runes void-emit selectivity (Phase 4),
  hint-severity surfacing via `--include-suggestions` (Phase 5).
  Closes the V5 priority fixture set:  `snippet-js.v5`,
  `implicit-snippet.v5`, `$bindable-reassign.v5`.

Remaining 25 skipped fixtures cluster in three buckets — tracked
in `notes/LS_CONVERGENCE_*.md`:

- `svelte-shim-resolution` (4) — TS2307 cannot-find-module
  'svelte' in fixtures dir (highest leverage, cascades 4-6
  fixtures).
- `missing-code` (~6) — TS6385/6387 deprecation hints (tsgo
  CLI doesn't emit), parser-error path.
- `overlay-counts` (~10) — overlay-shape gaps + tsgo-divergence
  cases.

### Build hygiene note

`scripts/bench.mjs::wipeCaches` only wipes `.svelte-check/` and
`node_modules/.cache/svelte-check-native/`. SvelteKit-generated
`$types`/route metadata in `.svelte-kit/types/` can persist
across runs and silently poison overlay measurements. Wipe
`.svelte-kit/` manually before any release-time parity sweep —
recipe in `notes/BENCH.md` and `CLAUDE.md`. Tracked as the one
open item in `notes/OPEN.md`.

## [0.7.2]

Patch release. Five emit fixes that land on real-world SvelteKit
workspaces. The headline fix is parser support for Tailwind/UnoCSS
arbitrary-value class names like `class:mr-[1px]={cond}` —
previously these produced malformed TS output that triggered a
TS1109 parse error, which **aborts tsgo's program-wide
type-check**. A single such file in a workspace silenced every
TS error across the project; restoring the parse fix surfaces the
real diagnostics tsgo would otherwise report.

### Emit fixes

- **`class:` directive names with `[...]` arbitrary values.**
  `attributes.rs`'s name scanner now allows `[` / `]` plus the
  full Tailwind/UnoCSS payload set (parens, commas, `&`,
  underscores, `:`-chained variants, `var(--prop)`, etc.). Test
  coverage: `mr-[1px]`, `saturate-[.25]`, `w-1.5`, `[&_p]:mt-4`,
  `grid-cols-[1fr_500px_2fr]`, `grid-cols-[1fr_min-content_minmax(0,1fr)_auto]`,
  `dark:hover:focus:active:group-hover:md:lg:xl:bg-blue-500`,
  `bg-[var(--my-very-long-custom-property-name-from-somewhere)]`.
  `>` / quotes inside brackets stay rejected — upstream
  `svelte-check` rejects them too, so silently accepting them
  would diverge from parity.
- **Empty-Props default → `Record<string, never>`** (matches
  upstream svelte2tsx). `render_function.rs` previously fell back
  to using the `exports` object as the props type when no
  `$props()` declaration existed, which surfaced every
  `export function foo()` as a missing-required-prop at every
  consumer site (`<Comp bind:this={x} />` → "Property 'foo' is
  missing"). The fallback is now `Record<string, never>`,
  matching upstream's `runes-only-export.v5` expected output
  byte-for-byte. 53 emit snapshots regenerated.
- **`type $$ComponentProps = …` always body-local.** When the
  user-declared Props type references a body-local type alias
  (e.g. `state: TypeFilter | undefined` where
  `type TypeFilter = (typeof TYPE_FILTER)[number]`), a
  module-scope `$$ComponentProps` alias would silently resolve
  the reference to `unknown` and fire TS6133 on the body-local
  type for being "unused". Body-local placement keeps every
  reference in scope. Mirrors upstream's
  `ts-runes-bindable.v5` / `ts-runes-best-effort-types.v5` shape.
- **Snippet placeholder type signature.** Top-level
  `{#snippet foo(typedParams)}` declarations were emitted as
  `const foo: any = undefined`, losing the user's parameter
  annotations and forcing every callback at `{@render foo(cb)}`
  call sites through implicit-any. Now emitted as
  `const foo = (typedParams): any => null as any` so contextual
  typing flows through to caller arrows. Mirrors upstream
  svelte2tsx's `const foo = (params) => …` shape.
- **Template-only type-cast imports.** `{value as AppVideo}` in
  the template now reaches the `__svn_tpl_type_refs` emit even
  when the component uses the `__sveltets_2_fn_component`
  default-export shape. Previously the type-refs emission only
  ran on the iso-component path, so these imports fired TS6133
  on the `fn_component` shape (most pure-runes components).
- **`{#await} then v` narrowing across the async-arrow boundary.**
  The promise expression is now captured into a `$$_promise`
  local OUTSIDE the `(async () => { … })` template-check arrow.
  TS resets control-flow narrowing at function-expression
  boundaries; without the pre-capture, `{#await x.y then v}`
  inside `{#if x.y}` would re-widen `x.y` to its declared type
  and `await` would resolve to `Awaited<T | undefined>` instead
  of `T`.

### Real-world impact

On a 1360-file mid-migration SvelteKit workspace, `bun check:fast`
now reports the same 4 errors `bun check` (upstream tsc) reports
plus 1 additional real bug upstream missed (`disablePictureInPicture`
camelCase typo on `<video>`), with **zero false positives**.
Pre-fix the same workspace reported 0 errors — every diagnostic
was silenced by a single `class:mr-[1px]` directive in
`Track.svelte` whose broken emit aborted tsgo's whole-program
type-check.

## [0.7.1]

Patch release. Pure dependency refresh — every Rust dependency
bumped to its crates.io latest, including major versions. No
behavioral changes; bench parity unchanged.

### Dependency bumps

- **`oxc_*` 0.54 → 0.128** (74 minor versions on the JS/TS parser).
  Ported AST API changes:
  - `CallExpression.type_parameters` → `type_arguments`.
  - `BindingPattern` is now an enum directly; the old wrapper
    struct + `BindingPatternKind` collapsed. Every `pat.kind`
    match becomes a match on `pat`. The `type_annotation` field
    moved out of `BindingPattern` up to the parent declarator
    (`VariableDeclarator`, `FormalParameter`).
  - `SimpleAssignmentTarget` no longer carries
    `TSInstantiationExpression` (TS doesn't allow update-target
    instantiation expressions).
  - One emit snapshot regenerated:
    `ts-runes-best-effort-types.v5` — oxc 0.128's improved AST
    introspection lets `PropsInfo` correctly extract destructured
    prop types from defaults (`b = true` → `boolean`,
    `c = 1` → `number`, etc.) where the older oxc fell back to
    `any`. Net more accurate diagnostics on the same shape.
- **`smallvec` 1.15 → 2.0.0-alpha.12.** New API uses
  `SmallVec<T, N>` instead of `SmallVec<[T; N]>`. The four
  `TemplateSummary` fields updated; behaviour identical.
- **`smol_str` 0.3.2 → 0.3.6** (patch).

### Toolchain

- **MSRV 1.85 → 1.95.** Required by the dep bumps above.
  `rust-toolchain.toml` added so the workspace pins to 1.95
  stable.

### Lints

- **`clippy::collapsible_if` and `collapsible_match` allowed at
  the workspace level.** Both were promoted to default-warn in
  Rust 1.95 and flagged ~10 pre-existing nested-if sites across
  parser / svelte-compiler / template walker. The destructure-
  then-condition shape we use heavily reads better as nested
  `if`s than as let-chains, so opt out at the workspace level
  rather than rewrite swathes of pre-existing-clean code.

## [0.7.0]

Minor release. New emit type-checking for several Svelte 5 template
constructs that previously emitted as opaque, plus structural
decomposition of the emit crate's main file (`lib.rs`: 8028 → 1504
lines across the v0.6.x → v0.7.0 arc, ~600 lines this release).
Bench parity unchanged — 10/15 control benches stay byte-perfect on
errors+warnings+problems vs upstream `svelte-check --tsgo`; the 5
non-perfect benches are all wontfix-class (user-side type-unsoundness,
upstream-side synthetic tsconfig bug, CSS opt-in, removed
`moduleResolution: node10`).

### Type-checking — new emit shapes

- **`{#key EXPR}` expression checked (`5cb1b338`).** `{#key foo}…
  {/key}` now emits as `;(foo);` ahead of the body walk so a typo /
  out-of-scope reference fires TS2304 / TS2552 like any other
  `{expr}` interpolation.
- **`{@html}` / `{@render}` / `{@debug}` (`1f59a952`).** All three
  now type-check their expressions: `{@html foo}` types `foo` as
  `string | null | undefined`, `{@render snippet(args)}` checks the
  call against the snippet's declared params, `{@debug a, b, c}`
  references each identifier so wrong names surface as TS2304.
- **`animate:` / `transition:` / `in:` / `out:` directives
  (`b6aa0060`).** The directive's function gets a real call against
  its declared parameter type, so a wrong-shape options object
  fires TS2353 / TS2322. Mirrors upstream svelte2tsx's
  `__sveltets_2_ensureAnimation` / `_ensureTransition` pattern.
- **Action name source-mapping (`18c288de`).** `use:foo={params}`
  diagnostics now point at `foo`'s source bytes rather than the
  emit's synthetic call site.
- **Default-export shape branches for runes-no-slots-no-events
  (`7275fbd4`, `89f6f430`).** Components in this profile now emit
  through the `Component<P, X, B>` callable (Threlte's instancing
  pattern) instead of the iso-interface; consumer-side
  `Parameters<typeof Comp>` and `(typeof Comp)[]` work cleanly.
- **Arrow-form template-check + DOM `on:event` emission
  (`b804789b`).** `__svn_tpl_check` is an arrow expression
  statement now (vs a function declaration), letting TS's
  control-flow narrowing carry assignment-narrowed types into the
  template walk; `on:click={handler}` on DOM elements emits the
  real listener call so wrong-payload handlers fire TS2322.

### SvelteKit

- **Fallback ambients for `$app/*` virtual modules (`17217877`).**
  Projects without `@sveltejs/kit` types installed (or with a
  stale install) now pick up minimal `$app/state` / `$app/stores`
  / `$app/navigation` types from our overlay; closes the spurious
  TS2307 wave on fresh kit projects before `svelte-kit sync` has
  run.
- **Cross-workspace `../` import rewriting (`004d4d3a`).**
  Overlay-side `import x from '../sibling-pkg/...'` resolves to
  the sibling's source rather than its `dist/`, so monorepo
  layouts type-check against authoring sources.
- **Drop monorepo auto-discovery (`7c1218c9`).** Strict parity
  with upstream: users point at sub-apps explicitly. The
  auto-discovery shipped in v0.6.x was an innovation upstream
  doesn't have; removing it closes a divergence class.
- **Layout `children` is REQUIRED in synthesized props (`d8d4d97e`).**
  `+layout.svelte` route synth now includes `children:
  import('./$types.js').LayoutData['children']` as a required
  prop, matching what kit emits.

### Architecture — emit crate decomposed

The pre-existing `emit/lib.rs` (~8000 LOC at peak) gets aggressively
factored across this release. `emit_template_node` is now a pure
dispatch table with each per-node arm <10 lines:

- **Per-node modules (`b2572f4c`, `0c042c99`, `042cef32`,
  `37c22e5d`, `72096f99`, `36d2a428`).** Six rounds of `nodes/`
  factoring align our file layout with upstream's
  `htmlxtojsx_v2/nodes/` 1:1 — `each_block.rs`, `if_else_block.rs`,
  `await_pending_catch_block.rs`, `inline_component.rs`,
  `element.rs`, `attribute.rs`, `binding.rs`, `class.rs`,
  `style_directive.rs`, `transition.rs`, `animation.rs`,
  `action.rs`, `attach_tag.rs`, `let_directive.rs`,
  `mustache_tag.rs`, `raw_mustache_tag.rs`, `render_tag.rs`,
  `const_tag.rs`, `debug_tag.rs`, `key.rs`, `snippet_block.rs`,
  `event_handler.rs`, `spread.rs`, `text.rs`, `comment.rs`.
- **Top-level orchestration moves out (`fb622400`, `34f157ce`,
  `761942cb`, `579a1b62`, `b316937d`).**
  `hoisted_imports.rs`, `script_body_rewrites.rs`,
  `script_template_analysis.rs`, `void_block.rs`, `is_ts.rs`,
  `destructure_idents.rs` — five concerns each get their own
  module instead of sitting near each other in lib.rs.
- **`default_export.rs` + `props_emit.rs` + `render_function.rs`
  + `util.rs` + `htmlxtojsx_utils/` + `svelte2tsx_utils/`
  (`9df9dd13`, `fae3b232`, `72d69463`, `68c8bc32`).** Each carries
  a self-contained slice of the emit pipeline.
- **`svelte4/compat.rs` (`4c543c20`).** All Svelte-4 compat helpers
  collapse into one droppable module — when Svelte 4 retires the
  removal is mechanical.

`crates/typecheck/src/lib.rs` similarly split (2176 → 1300 LOC) into
`types.rs` / `position.rs` / `path_utils.rs` / `filters.rs`
(`c657f077`).

### Architecture — analyze + lint

- **`SemanticModel` bundle (`63ff986a`).** Aggregated analyze
  output for one component (PropsInfo + TemplateSummary) instead
  of consumers reaching for individual outputs by name. The
  previous "populates a SemanticModel" doc comment now matches
  reality.
- **JSDoc scanners lifted to analyze (`18796d66`).** `scan_jsdoc_typedef_name`,
  `scan_jsdoc_props_typedef_keys`, `should_synthesise_js_props`
  moved out of emit — emit now reads pre-computed answers.
- **PropsInfo is construction-once (`9571842d`).** Two post-build
  mutation sites in `lib.rs` eliminated; PropsInfo is read-only
  through the rest of emit, satisfying architecture rule #2.
- **`scope.rs` split (`1478c4f1`, `f9da2cae`).** Free helpers
  extracted into `scope_rune_detection.rs` (rune-call recognition)
  and `scope_util.rs` (AST/identifier helpers); public data types
  earlier moved into `scope_types.rs`. ~270 lines off `scope.rs`.

### Performance

- **`VoidRefRegistry` Vec → IndexSet (`80e188a8`).** Per-register
  linear-scan dedup was O(n²) on the void-ref hot path
  (~10⁴–10⁵ inserts per 1000-component bench). IndexSet is O(1)
  insert + iter-in-insertion-order.
- **`phf::Map` for ARIA tables (`ab75b8a4`).** ROLE_PROPS (127
  roles) + ARIA_PROP_BITS (51 props) — both lookups feed every
  aria-* lint rule, so the linear scan was per-element-per-rule
  waste. `phf::phf_map!` bakes the perfect-hash into the binary.
- **SmallVec for TemplateSummary (`6dbb7b0d`).** `bind_this_targets`
  / `at_const_names` / `action_directives` / `component_instantiations`
  are 0–2 elements per file in the typical case; SmallVec inline
  storage skips the heap alloc.
- **Zero-copy slot-attr ranges (`1f751364`).** `SlotDef.attrs`
  records an expression `Range` instead of a heap-cloned `String`;
  emit slices `&source[range]` at write time.
- **Emit helpers write into the buffer (`767e8c96`).**
  `build_slots_field_type` becomes `write_slots_field_type(&mut
  String, …)` — single call site splices directly into the emit
  buffer rather than allocating a temp; `generic_arg_names` keeps
  its String API but pre-sizes capacity to kill grow-reallocs.

### Bug fixes

- **`store_rune_conflict` skip on `let { props } = $props()`
  (`3cc48672`).** The destructure introduces a local named
  `props`, not a store named `$props`; was firing a false positive.
- **`TS7028` 'Unused label' on Svelte-4 `$:` reactive labels
  dropped (`2d4342f4`).** Reactive labels are syntactically labels
  but semantically reactive declarations; suppressing the
  diagnostic mirrors what upstream does.
- **Duplicate-key filter on synthesized destructure
  (`b804789b`).** Layout/page route synth no longer duplicates the
  same key when the user already has it in their `$props()`
  destructure.

### CLI

- **`--diagnostic-sources css,scss,sass,less,postcss` accepted as
  no-op (`93f92b49`).** Lets users pass upstream's CSS-source
  selectors without a flag-rejection error; we don't emit CSS
  diagnostics by default (out of scope per project charter), but
  the surface is now compatible.

### Testing

- **Source-map invariant test harness (`b0bea759`).** Generated
  overlays pass property-based invariants on line/column → byte
  offset round-trips, catching diagnostic-mapping regressions
  before they reach a real bench.
- **Slim test debug-info to `line-tables-only` (`5cb1b338`).**
  Linker-time across ~13 integration test binaries dropped ~50s
  — full debuginfo per binary was the bottleneck on
  `cargo test --workspace`. Backtraces in panics still work
  (line tables are sufficient).

## [0.6.5]

Patch release. Two architectural consolidations + four review-driven
bug-fix rounds. Bench parity unchanged — all 15 control benches keep
their byte-perfect counts against `svelte-check --tsgo`; c4 + c5
control rigs stay at 0 user errors and 1 ahead of upstream (which
still reports a synthetic tsconfig diagnostic on its own injected
`incremental: false` + `tsBuildInfoFile` combination).

### Architecture

- **SvelteKit path classification centralised
  (`269c1305`..`083c11bb`).** Five sites in this repo previously
  reimplemented overlapping subsets of "is this a kit file? what
  kind?" rules: `cli/kit_files`, `cli/svelte_config`,
  `emit/kit_inject`, `emit/sveltekit`, `typecheck/kit_types_mirror`.
  Round 3 F4 + Round 4 G4-G5 each fixed one site without touching
  the others. Six phases consolidate every site behind
  `svn_core::sveltekit::classify` / `normalise_path` /
  `user_source_needles`. Future SvelteKit-convention additions
  land in one place instead of five.
- **Template-scope walker unified (`478d6928`..`740780e5`).**
  Both `analyze::template_walker` and `svn-lint::scope` walked the
  same Fragment/Node tree and tracked the same scope-introducing
  constructs (`{#each}`, `{#snippet}`, await branches, let
  directives, `{@const}`) independently. Five phases collapse the
  recursion into `svn_analyze::template_scope::walk_with_visitor`,
  driven by a `TemplateScopeVisitor` trait that both crates
  implement. ~250 LOC of duplicated walker arms retire; future
  scope-related fixes land in one place.

### Correctness

- **Round 3 (F1-F16, `f0d8e93e`..`835d5925`).** Sixteen targeted
  fixes spanning parser bugs, scope drift, cache GC, UTF-16
  diagnostic mapping, and `kit.files` parsing. Notable: void HTML
  elements no longer push template-tag depth; files-only tsconfigs
  treat as closed-world; cache GC handles deleted/renamed sources;
  diagnostic mapping converts UTF-16 columns to byte offsets.
- **Round 4 (G1-G10, `4f9562fe`..`e272104c`).** Ten cleanups:
  `runes={false}` honours literal value; array-rest captured in
  template shadow; `{@const}` retag scoped to its own bindings;
  slot-attr shadow check on member/index expressions;
  `kit_types_mirror` GC + earliest-needle match; v5 fixture
  suites assert `skipped == 0`; bench parity gates on file-count
  drift; svelte.config parsed once and shared across extractors.
- **Round 5 (`2e281d99`, `232d9791`).** Seven findings: Windows
  path normalisation in `kit_files`; JS overlays now void
  `__svn_tpl_check`; emit_snapshots harness fails loud on missing
  corpora and discovers `+page.svelte` / `+layout.svelte`; bench
  parity forwards `--tsconfig` to upstream; types-mirror stops
  rewriting hooks/params chains (kit_inject doesn't materialise
  cache copies for them); runes scanner skips strings/comments
  inside template-literal interpolations; documented `kit.files.routes`
  parity with upstream.
- **Round 6 (`3438e72a`).** Four findings inside the new
  abstractions: await-branch context bindings declare as
  `Template` (not `Each`) so `bind_invalid_each_rest` doesn't
  misfire on `{:then {...rest}}`; destructure `{@const}` forms
  participate in analyze's shadow tracking; let-directive default-
  value expressions walk in parent scope; `classify` tolerates
  non-UTF-8 path components.

### Bug fixtures

Seven new locked fixtures in `fixtures/bugs/`:
`55-sveltekit-route-autotyping`, `56-sveltekit-layout-route-autotyping`,
`69-at-const-shadows-slot-attr`, plus the six existing fixtures the
emit-snapshots harness picked up after gaining `+page.svelte` /
`+layout.svelte` discovery. Snapshot count grows ~9.

## [0.6.1]

Patch release. Performance, code-quality, and architecture cleanups
across the workspace. Parity unchanged — c4 + c5 control benches
stay at 0 user errors and ahead of upstream `svelte-check --tsgo`
(which still over-reports by 1 error on each).

### Performance

- **Dropped per-file `dunce::canonicalize` in scope filter
  (`6a00af61`).** Workspace path was already canonicalized at
  startup, so the per-walker-entry canonicalize was redundant.
  Discovery phase: c4 warm 69 → 17ms (-75%), c5 warm 87 → 20ms (-77%).
- **Module script parsed once per component (`a8592307`).** Was
  parsed twice — once for `collect_top_level_bindings`, once for
  `collect_type_only_import_bindings`. Hoisted the allocator and
  AST so both consumers share a single parse.
- **Fused `@const` name collection into `walk_template`
  (`49b53198`).** Eliminates a second recursive fragment walk;
  collapses 75 LOC of duplicated traversal logic.
- **`HashSet<SmolStr>` instead of `HashSet<String>` for store/type
  ref dedup (`dfa9911a`).** Per-template-ref `to_string()` allocs
  replaced with `SmolStr` clone-bumps.
- **HashSet replaces O(n²) Vec dedup in overlay paths merge
  (`88f8d505`).**

### Code quality

- **`main.rs` split into focused modules (`abe9c32c`).** Discovery,
  output formatting, and `.svelte`-import collision rewriting moved
  to their own files; main.rs shrinks 2072 → 1446 LOC (-30%).
- **`core::walk_up_dirs` helper (`df4649f1`).** Six hand-rolled
  `while let Some(dir) = cur { … cur = dir.parent() }` loops in
  cli, typecheck, svn-lint, and svelte-compiler collapse onto a
  single closure-driven helper.
- **`core::synth_names` module (`e5e7c992`).** Single source of
  truth for `__svn_C_<hex>`, `__svn_inst_<hex>`, and the
  `__svn_tpl_check` constant — was scattered across 7 sites in
  emit and analyze.
- **`core::NODE_MODULES_DIR` const (`62591967`).** Replaces 10
  inline `"node_modules"` literals across path-construction sites.
- **Visibility hygiene across emit + svn-lint (`3f553e16`,
  `0261472d`).** `pub mod` → `mod` everywhere the items had no
  external callers; surfaced and removed three dead helpers
  (`scope::build`, `find_plain_attr`, `plain_attr_text`) plus an
  empty `analyze::svelte4` placeholder module and three unused
  `pub use oxc_*` re-exports in parser.
- **Emit-shape collapses.** Class-wrapper method emission loops
  five fields (`props` / `events` / `slots` / `bindings` /
  `exports`) instead of five `writeln!` chains (`ae2e8394`);
  `$$IsomorphicComponent` generic and non-generic arms collapse
  via a `g_prefix` substitution (`98bee54b`);
  `emit_default_export_declarations` splits into `_js` (2 params,
  pure JSDoc) and `_ts` (9 params, full TS machinery) —
  eliminates the six `let _ = X;` JS-branch sentinels that
  signalled the function was two functions stuck together
  (`c669fdfe`).

### CLI

- **Dropped `--no-tsconfig` and `--ignore` flags (`d001049d`).**
  `--no-tsconfig` was parsed but errored at runtime; `--ignore`
  was gated on it. Both unreachable in practice. The plumbing
  removal also dropped the `ignore: Option<&GlobSet>` parameter
  threaded through discovery + `run_typecheck`.

### CI

- **Dependabot + `cargo-deny` for supply-chain hygiene
  (`e889e4e8`, `f0723dd2`).** Cargo, npm, and GitHub Actions
  ecosystems on a weekly cadence; license/advisory gating via
  cargo-deny.

## [0.6.0]

Minor release. Closes the entire previously-tracked parity surface:
**10 / 15 benches now at byte-perfect parity** with upstream
`svelte-check --tsgo` on errors+warnings+files-with-problems. The
remaining 3 deltas reduce to one user-side type-unsoundness pattern
(palacms recursive `<Item>` self-reference), one upstream-side
synthetic-tsconfig diagnostic on its own injected file, and two
bench-config issues both sides hit differently.

### Emit — major ports

- **Slot-let consumer port (`8c81f13d`).** `<Inner slot="X" let:foo>`
  now destructures from `parent_inst.$$slot_def["X"]` at the parent's
  child-walk depth (BEFORE Inner's component-call) — `foo` is in scope
  for Inner's own `$on(...)` handler and children. Producer side:
  `<slot {x}={expr}>` flows typed entries through `$$render`'s `slots:`
  literal. Mirrors upstream svelte2tsx's `InlineComponent.ts:184-207`
  byte-for-byte.

- **Slot-let extends to `<svelte:fragment>` + DOM elements
  (`d3f3177f`).** Same wrap mechanics now accept all three element-shape
  kinds via a unified `slot_let_attrs` helper.

- **Isomorphic-component port stages 1+2+3 (`8de67ec0`).** Default-export
  emit unified to `$$IsomorphicComponent` interface for every component;
  `__svn_ensure_component` collapsed to one conditional-return overload;
  `$$render`'s `events:` field CustomEvent-wrapped.

- **`$set?: any; $on?: any` on iso-interface callable (`fd126e98`).**
  Matches upstream's `__sveltets_2_IsomorphicComponent` shape. Closes
  +4 `Component<{}, {}, string>` assignability over-fires.

### Emit — overlay correctness

- **`$$ComponentProps` annotation collapse preserves source line count
  (`d9a0d98d`).** Previously the `}: { multi-line literal } = $props()`
  rewrite collapsed to a single-line `: $$ComponentProps`, drifting
  every declaration after the destructure by `(literal-line-count - 1)`
  source lines in mapped diagnostics. Now pads newlines INSIDE the
  ignore-marker span so source line count is preserved.

- **`$$ComponentProps` alias in render-body scope when generics declared
  (`364f1078`).** `<script generics="T">` declares T on the render fn's
  binder. A Props literal referencing T (e.g. `Snippet<[LoadedPopup<T>]>`)
  emitted at module scope as `type $$ComponentProps = { … T … }` then
  fires TS2304. Move the alias INSIDE the render body. Closes 2
  `Cannot find name 'SomePopup'` over-fires.

- **`{@attach EXPR}` directive emit shape (`364f1078`).** Previously
  emitted as `...EXPR,` (re-using the spread shape). For arrow
  expressions like `{@attach el => el.focus()}` this left the parameter
  as implicit-any → TS7006. Switch to upstream's
  `[Symbol("@attach")]: EXPR,` form. The `[key: symbol]: Attachment<T>`
  index signature on `HTMLAttributes` types the arrow's parameter as
  the element type. Closes 3 implicit-any over-fires.

- **TokenMapEntry per component prop + lax events fallback
  (`bd0d0b7f`).** Closes FieldItem position drift +
  event-handler `detail` over-fires.

- **`$$ComponentProps` annotation reference (`51b54b50`).** Replaces
  multi-line literal annotation with a single `$$ComponentProps`
  reference. Line-count parity with upstream.

- **Component-call brace open across child walk (`cb96b0dd`).** Each
  component-call's `{ … }` block scope now stays open across child
  walks. `{@const X = …}` declarations live in the component's block
  scope; sibling components each have their own X without TS2451
  redeclare collisions.

### SvelteKit + tsconfig

- **Arrow-form `load` handler injection (`8495615`).** `+page.ts` /
  `+layout.ts` / `+page.server.ts` / `+layout.server.ts` arrow-form
  `load = async ({event}) => {…}` now receives the typed
  `PageLoadEvent` / `LayoutServerLoadEvent` etc. injection. Closes
  `+page.ts` Kit route-type gap.

- **Skip arrow-form load injection when user typed `load: Load`
  (`c156cc22`).** Splicing the narrower Kit-route event type onto an
  arrow already constrained to the broader `Load` signature created a
  contravariant param mismatch. Honour the user's explicit annotation
  via `declarator.id.type_annotation.is_none()`.

- **Drop forced `skipLibCheck=true` overlay override (`2fa6be5`).** Per
  CLAUDE.md ("not stricter or lax-er than upstream"), honour the user's
  tsconfig setting. Surfaced cryptgeon's `Invalidator` removed from
  `svelte/store` in `@zerodevx/svelte-toast`. Side-effect
  fix: removed an invalid `'*/css/*'` pattern from our own
  `svelte_shims_core.d.ts` (TS module patterns allow at most one `*`).

- **Drop forced `forceConsistentCasingInFileNames=false` overlay
  override (`ad98a966`).** Same rationale. Zero bench impact (the TS1149
  it dodged doesn't surface in real-world cache-mirror layouts).

### Diagnostic mapping

- **Lexical normalisation of diagnostic file paths (`6e1aab53`).**
  When tsgo emits relative paths with `..` segments, joining onto the
  canonical workspace produces a syntactically-`..`-bearing absolute
  path that misses the `map_data` HashMap lookup. Resolve `.` and `..`
  components without touching the filesystem.

### CLI

- **`--svelte-warnings native|bridge` flag (this release).** Exposes
  the native-vs-JS-bridge implementation choice. Default `native` (fast
  Rust lint port) skips `css_unused_selector`; opt-in `bridge` matches
  upstream byte-for-byte at +1.5-2s cold-start cost. |

## [0.5.0]

Minor release. Three diagnostic-correctness fixes driven by a
root-cause investigation that exposed a tsgo semantic-abort
masking errors across multiple bench workspaces, plus the
parity-push work accumulated since 0.4.2.

### Emit

- **SvelteKit `$types` injection for Svelte-4 `export let data`**
  on `+page.svelte` / `+layout.svelte` Kit-route files. Now
  injects `: import('./$types.js').PageData` (or LayoutData,
  ActionData, Snapshot) to match upstream svelte2tsx's
  `handleTypeAssertion` behavior
  (`svelte2tsx/src/svelte2tsx/nodes/ExportedNames.ts:424-440`).
  Closes a 130-error cluster on a charting-lib bench where
  `data.geojson.objects.states` was collapsing to `any` and
  routing `topojson-client`'s `feature()` overload to the
  wrong branch.

- **TS-overlay default export sources Props via
  `Awaited<ReturnType<typeof $$render>>['props']`** instead of
  the previous `Component<Record<string, any> & __SvnAllProps,
{exports}>` shape. The old shape put the actual prop type in
  the Exports slot (second generic of `Component<>`), leaving
  the Props slot as a loose record — which broke contextual
  typing on arrow-callback props at consumer sites. New shape
  routes through the render function's return object, matching
  upstream's `__sveltets_2_isomorphic_component($$render())`
  pattern. Restores `(e: MouseEvent) => void` contextual typing
  on patterns like `<Bar onclick={(e) => e.clientX} />`.

- **JS-overlay Svelte-4 ambient declarations use JSDoc casts
  instead of TS annotations.** Previously emitted `let $$props:
Record<string, any> = {};` directly into `.svn.js` overlays
  — tsgo fires TS8010 ("Type annotations can only be used in
  TypeScript files") on every such overlay AND silently
  aborts the project-wide semantic-check pass once TS8010
  surfaces anywhere. Now emits `let $$props = /** @type
{Record<string, any>} */ ({});`. Unblocks full semantic
  checking on projects with SVG icon libraries or other
  Svelte-4 `.js` component libraries — exposed real errors
  that had been silently suppressed.

- **Leading `@ts-ignore` / `@ts-expect-error` / `@ts-nocheck`
  hoists with its import.** Previously, when our overlay
  hoisted an `import QR from 'qrious'` statement with a
  preceding `// @ts-ignore`, the directive was stranded in
  the body and no longer suppressed its target error. The
  hoist now extends backwards through contiguous directive
  comments. Matches upstream `svelte2tsx`'s behavior (see
  `test/svelte2tsx/samples/import-leading-comment/`).

- **Leading `/** @ts-ignore \*/` handled\*\* across the whole
  import-leading-comment test family; snapshots reflect the
  corrected hoist shape.

### Typecheck — ignore-region diagnostic filter

- **New `/*svn:ignore_start*/…/*svn:ignore_end*/` marker
  pair.** Emit can wrap scaffolding bytes with the markers
  and the mapper drops any diagnostic whose overlay byte
  position falls inside a marked region. Mirrors upstream
  `language-server/src/plugins/typescript/features/utils.ts:86-109`
  `isInGeneratedCode`. First adopter site:
  `emit_component_bind_widen_trailers` — the
  `void (() => { target = __svn_any(null); })` scaffolding
  emitted after component instantiations with `bind:X`
  widen targets. More emit sites can adopt the markers
  incrementally.

### Parity push (cumulative since 0.4.2)

- JS-overlay default for `.svelte` without `<script lang="ts">`.
  JSDoc `@typedef Props` flows through `Awaited<ReturnType>`.
- `$$ComponentProps` synthesis (JS and TS) for `$props()`
  destructure without annotation. Per-key type inference
  from default values + user JSDoc Props.
- Class-wrapper emit: `$$IsomorphicComponent`,
  `__sveltets_2_isomorphic_component`,
  `__sveltets_2_with_any_event` wrapping. Props type refs
  resolve in render scope.
- `style:X` directive type-checked via
  `__svn_ensure_type(String|Number, expr)` pin.
- `bind:X` widening on simple-identifier component targets.
- Token-map coverage for shorthand DOM attrs, `{#each}` expr,
  hoisted JS-overlay imports.
- Blanket TS2695 filter removed; upstream-matching fires
  through.
- Conditional-distribution `__svn_ensure_component` — class
  passthrough first so generics bind; callable-form second
  for our overlays.

### Documentation & infrastructure

- Bench repo names scrubbed from source comments, design
  fixture READMEs, and CHANGELOG. Generic descriptors
  throughout (e.g. "a charting-lib bench", "our Svelte-4
  control"). Private working notes unaffected (gitignored).
- `classroomio` bench removed from the fleet (its tsconfig
  extends chain depends on `svelte-kit sync` output that
  isn't checked in; upstream can't run cleanly against it).

## [0.4.2]

Patch release. Closes the long-standing `.svelte` + `.svelte.ts`
sibling-collision bug (kampsy-ui / shadcn-svelte style component
libraries), lands a substantial internal emit refactor with zero
behavior change on the three parity-gate benches, and removes one
broken escape-hatch env var. No breaking changes; no new CLI
surface.

### Emit / overlay

- **`.svelte` + `.svelte.ts` sibling collision fixed.** When a
  user `.ts` file does `import X from './Foo.svelte'` and
  `Foo.svelte` sits next to a sibling `Foo.svelte.ts` runes
  module (Svelte 5 convention used by shadcn-svelte, bits-ui,
  kampsy-ui, and similar), tsgo's `rootDirs` resolution strips
  `.svelte`, checks `Foo.d.svelte.ts` (ours, in cache) — doesn't
  find it — then falls through to `Foo.svelte.ts` via bundler
  auto-extension, landing on the runes module. The runes module
  has named exports but no `default`, firing TS2305 "has no
  exported member 'default'".

  Fix: emit a mirror overlay of the user's `.ts` file at the
  cache path (same pattern as SvelteKit Kit-file overlays), with
  every collision-case `.svelte` specifier rewritten from
  `./Foo.svelte` → `./Foo.svelte.svn.js`. Bundler module
  resolution then resolves straight to the cache-side
  `Foo.svelte.svn.ts` overlay without the auto-extension
  fallthrough. Scoped narrowly: a rewrite only fires when BOTH
  `Foo.svelte` AND `Foo.svelte.ts` are present as siblings —
  standalone `.svelte.ts` runes modules (no component) resolve
  unchanged.

  Bench deltas: a UI-library bench 8 errors → 0 (exact match with
  upstream); a desktop-app bench -3 vs tsgo → 0 (exact match with
  upstream). No
  user source tree writes; no pollution of
  `allowArbitraryExtensions`-less tsconfigs or language-server
  consumers.

### Internal refactor (no behavior change)

Major cleanup of the emit crate, landed across 14 commits
between `4484c83` (phase 4.2.1) and `86e5fca` (default-export
extraction). Emit now uses a single `EmitBuffer` position-
tracking primitive instead of threading `String` +
`Vec<LineMapEntry>` + `Vec<TokenMapEntry>` through 20+ entry
points. Every TokenMapEntry is pushed at emit time (at the exact
byte position of the splice) instead of being reconstructed by
a post-walk scanner.

- **All six post-walk `collect_*_token_map` scanners deleted.**
  `collect_interpolation_token_map` (~140 LOC,
  paren-balance + sentinel lookup),
  `collect_action_directive_token_map` (~90 LOC,
  `const __svn_action_N =` + `__svn_map_element_tag(` +
  paren-balance), `collect_on_event_token_map` (~95 LOC,
  `__svn_inst_<hex>.$on(...)` + inst cursor),
  `collect_dom_binding_token_map` (~70 LOC, MID-anchor backtrack),
  `collect_bind_this_check_token_map` (~55 LOC, `/* bind:this */`
  anchor), `collect_satisfies_token_map` (~75 LOC,
  `new __svn_C_<hex>` + paren-balance). Replaced wholesale with
  `buf.append_with_source(text, source_range)` at each splice
  site (and `buf.push_token_map(...)` for the synthesized
  component-call span). ~530 LOC of character-level scanner
  code deleted.

- **Related markers removed.** The `/*svn_I*/` interpolation
  sentinel is gone (no more scanner anchoring, no more
  paren-balance). The `/* bind:this */` marker comment is gone
  (same reason).

- **DOM-element bind emit paths unified.**
  `emit_dom_binding_checks_inline` (`bind:value`, `bind:checked`,
  `bind:files`, `bind:group`, `bind:clientWidth`, …) and
  `emit_bind_this_element_check_inline` merged into one loop
  dispatching the target-type per directive name — both already
  emitted the same `EXPR = null as any as TYPE;` shape after
  the earlier direct-assignment alignment. 123 → 69 LOC in the
  emit block.

- **Default-export declarations extracted.**
  `emit_default_export_declarations` now owns the class-wrapper
  `declare class`, the 4-arm `declare const __svn_component_default`
  / type alias pair, the `type __svn_tpl_type_refs = [...]`
  alias, and the final `export default`. Drops
  `emit_document_with_render_name` from ~1110 LOC → 763 LOC
  toward the 400-LOC goal; default-export helper is self-
  contained in 239 LOC.

- **`state_referenced_locally` compat gate baked into `Binding`.**
  Previously the rule consulted `ctx.compat` at every binding
  (multiple version gates — `state_locally_fires_on_props`,
  `state_locally_rest_prop`, plus kind + reassigned + primitive-
  init). The resolved boolean is now pre-computed as
  `Binding::fires_state_referenced_locally` at scope-build time
  by a new `populate_compat_gated_fields` pass. The rule reads
  one flag; the scope tree is now version-invariant for this
  question.

### Removed

- **`SVN_TSGO_BUILDERS` env var removed.** Previously plumbed as
  a tuning knob alongside `SVN_TSGO_CHECKERS` and
  `SVN_TSGO_SINGLE_THREADED`. Setting it produced **fake
  speedups** of 3–6× on both cold and warm runs by silently
  hiding errors: `--builders` is a `tsgo --build` (project-
  references) flag, but our single-project invocation mode
  (`--project <overlay>`) rejects it with TS5093 and exits
  without diagnostics. The wrapper then treated the empty
  output as "0 errors", so any user who set the env var got
  zero-error runs across their entire workspace. Fixed by
  removing the plumbing entirely; if tsgo `--build` mode is
  ever adopted here, the flag comes back. `SVN_TSGO_CHECKERS`
  and `SVN_TSGO_SINGLE_THREADED` stay — both valid in single-
  project mode.

### Performance investigation (no code change)

Profiled cs-4 and cs-5 cold + warm with `samply` @ 4 kHz.
Findings captured in `notes/ts7-tracking.md`:

- **tsgo dominates.** 95% cold / 84% warm / 83% dirty of
  wall-clock on cs-5. Our Rust code consumes ~150–200 ms total
  in every scenario — a rounding error.
- **Parallelism underutilised.** user/real ~3× on 8-core; 5
  cores effectively idle. Not CPU-bound.
- **tsgo's own breakdown** (cs-5 warm, 1.28M lines across 8106
  files): Parse 568 ms, Check 4 ms (incremental), Changes
  compute 286 ms. Parse is the floor.
- Conclusion: no easy wins without tsgo-side changes; our
  overlay shape already uses `skipLibCheck`, incremental
  tsbuildinfo, scoped `include`. Content-addressable emit cache
  might save ~50 ms warm but adds infrastructure.

### Bench state at release

| Bench                          | Files | Errors | Warnings | FWP | vs upstream                                                                         |
| ------------------------------ | ----: | -----: | -------: | --: | ----------------------------------------------------------------------------------- |
| our Svelte-4 control admin-app |  1124 |      0 |        2 |   2 | exact parity                                                                        |
| our Svelte-5 control admin-app |  1357 |      0 |       49 |  17 | exact parity                                                                        |
| a charting-lib bench           |   348 |    211 |        0 |  59 | -1 file; +185 vs tsgo (see `notes/OPEN.md` — blocked on structural tsgo constraint) |
| a UI-library bench             |   183 |      0 |       30 |  17 | exact parity (was +8 errors pre-fix)                                                |
| a desktop-app bench            |   206 |      0 |        0 |   0 | exact parity (was -3 errors pre-fix)                                                |

## [0.4.1]

Patch release: error-side parity improvements targeting TS-emit-shape
gaps that `svelte-check --tsgo` handled and we didn't. No breaking
changes.

### Emit (Svelte 4 callable shape)

- **Contextual typing restored on callback-shaped prop values.**
  When a Svelte-4 `interface $$Props { foo?: typeof foo; … }`
  referenced body-local `typeof` targets, the callable-form
  default export collapsed its props slot to
  `Partial<Record<string, any> & …>`. Consumer sites like
  `<Foo labels={{ format: (value) => … }}/>` then lost
  contextual typing on the arrow parameter and fired TS7006
  implicit-any at every such destructure. The sanitized exports
  record now backs the props slot when the component uses
  `export let` (Svelte-4 `export let foo` is both a prop and an
  exported member — one record describes both). Runes components
  with `export function` methods keep the permissive fallback
  since their exports are methods, not props.

- **Arrow-signature synthesis for untyped function-valued
  `export let`.** `export let fn = (a: number) => …` now
  synthesizes `fn?: (a: number) => any` in the Props type
  instead of collapsing to `fn?: any`. Consumers passing arrow
  callbacks to these props keep their parameter typings.

- **ASI scan accepts multi-line type annotations.** Multi-line
  union annotations on `export let` were tripping
  `rewrite_definite_assignment_in_place`'s ASI scan — it broke
  at the first depth-0 newline inside the type and missed the
  trailing `= undefined` initializer, producing a `!` on a
  declarator that already had an initializer and firing TS1264.
  Scan now allows a depth-0 newline when the next non-whitespace
  is a union / intersection continuation.

### Overlay (project references)

- **Sibling projects' `compilerOptions.types` now flows through
  the overlay.** In workspaces that pull files from a referenced
  project via the sibling-include union, ambient-type entries
  declared only on the referenced project's tsconfig (e.g.
  `@types/chrome` on an extension sub-package) weren't reaching
  tsgo when those files were type-checked — producing TS2304
  "Cannot find namespace" and implicit-any on declarations
  written against the missing ambient. `FlattenedReference` now
  carries each reference's `types` + `lib` from its own extends
  chain; the overlay unions sibling `types` into the user
  workspace's entries when the user explicitly set theirs,
  filtered against `is_resolvable_types_entry` per sibling's
  project dir so unresolvable entries can't fatally TS2688.

## [0.4.0]

Minor release built on two themes: a native Rust compile-warning
lint replacing the Node/Bun bridge as the default, and a
cross-bench parity push that brought 13 of 16 bench workspaces
to exact Svelte-side-warnings parity with upstream `svelte-check`.

### Headline

- **`svn-lint` crate (new).** Native Rust port of
  `svelte/compiler`'s compile-warning pass. 66 of ~80 upstream
  warning codes implemented, 118/129 upstream validator fixtures
  enforced. Scope tree, a11y role tables, `svelte-ignore` stack,
  and `warningFilter` Tier 1 + Tier 2 (static analysis of
  `svelte.config.js`) all ship with it.
  `--svelte-warnings=native` is the default — no `bun`/`node`
  subprocess, warm-run wall-clock drops ~65% on benchmark
  workspaces vs bridge. `bridge` / `both` remain available for
  opt-in / parity testing.

### Version-gated rule behavior

The native pass reads the user's `node_modules/svelte/package.json`
at startup and gates rules whose behavior changed between svelte
minor releases:

- `a11y_pointer_touch_handlers` (svelte ≥ 5.48.3).
- `state_locally_fires_on_props` (svelte ≥ 5.45.3).
- `state_locally_rest_prop` (svelte ≥ 5.51.2).

Workspaces on older svelte see matching older rule behavior;
newer workspaces get the fixture-tested current ruleset. Adding
new gates is straightforward — see `crates/svn-lint/src/compat.rs`.

### Parity fixes (scope walker)

Reference-tracking holes that made props look unused / flagged
free-variable reads that were actually bound:

- `Expression::ChainExpression` now visited (was silently
  skipped — identifiers inside `obj?.foo(x)` were invisible).
- `ArrayExpressionElement::SpreadElement` and
  `ObjectPropertyKind::SpreadProperty` arguments walked.
- `class:foo` / `style:foo` / `use:foo` / `transition:foo` /
  `in:foo` / `out:foo` / `animate:foo` shorthand or directive
  NAMES recorded as implicit identifier reads.
- `{#snippet name(params)}` parameters declared as template-
  scope bindings visible to the body.
- `<!-- svelte-ignore CODE -->` immediately before the instance
  `<script>` now bridges into the script's ignore stack.
  `svelte-ignore` inside parenthesized expressions also
  propagates.
- Runes-mode inference requires the rune name to be followed by
  `(` (optionally through `.word` for `$state.raw` etc.) so
  Svelte-4 `$$props.class` no longer flips files to runes mode.
- `element_implicitly_closed` no longer unwinds the regular-
  element stack on component-close tags
  (`<Foo><div/></Foo>` no longer fires).
- `AriaType::Boolean` validator strict-checks on all boolean
  aria attributes including bare `aria-hidden`.
- `use:dndzone={{ x }}` and similar object-literal attribute
  values no longer parse-fail as `BlockStatement`; wrapped in
  parens to force expression parsing.

### Parser

Sections parser tracks tag-depth with mustache-aware skipping.
Nested `<script>` / `<style>` inside a template (e.g.
`<svelte:head>{#if}<script>…</script>{/if}</svelte:head>` for
analytics snippets) stays in the template as a regular element
instead of being extracted as the Svelte instance script. The
mustache skipper respects JS string / template-literal / line-
comment / block-comment structure so `<`, `>`, `{` inside
expressions don't desync depth.

### CLI

- `--svelte-warnings` defaults to `native`.
- Bridge survives Node's CJS-as-ESM import shape — falls back to
  `mod.default.compile` when Node returns only `{ default }`.
  Fixes `compile is not a function` on Node-only installs
  (issue #4).

### Tests

- 14 new tag-depth + mustache-scan tests
  (`crates/parser/src/sections.rs`) covering every edge shape
  surfaced during the parser iteration.
- 18 new regression tests
  (`crates/svn-lint/tests/rule_gate_regressions.rs`) for the
  scope-walker / version-gate / runes-inference fixes.
- `bench_snapshot_thresholds` pins each version gate against
  real bench versions.

### Bench state

13 of 16 bench workspaces at exact Svelte-side-warnings parity
(Svelte-4 control, Svelte-5 control, plus real-world CMS / chart /
component-lib / UI-lib / tabular-data / file-share / media / music-PWA /
desktop-app / reader / ML-playground workspaces). Remaining drift
is error-layer (TS emit-shape) only; focus list in local
`notes/OPEN.md`.

## [0.3.9]

Patch release: three parity fixes driven by a real-world user
report on a SvelteKit monorepo. Closes the
`use:enhance={({form,data,submit}) => …}` callback-typing miss
(TS2339 ×3 per site upstream, silent on ours), the
`{#if form?.success}{form.error}` narrowing miss, and — same
root cause — the paraglide `m['login.pin']` literal-key miss.
Parity on `our Svelte-5 control` goes from 2 errors to 8,
matching upstream `svelte-check --tsgo` exactly.

Full investigation trail in [`docs/parity-findings-2026-04-21.md`](https://github.com/harshmandan/svelte-check-native/blob/main/docs/parity-findings-2026-04-21.md).

### Fixed — `use:ACTION={PARAMS}` callback parameters no longer lose contextual typing

`use:enhance={({formData}) => …}` and every other user-defined
action directive emitted as a dead `let __svn_action_attrs_N: any =
{}` placeholder. The `PARAMS` expression was discarded, so
TypeScript never saw the callback and its parameter destructure was
never checked. Users writing `use:enhance={({form,data,submit}) => …}`
(confusing the action's `SubmitFunction` param shape with the
`$props()` destructure names) got zero diagnostics — upstream fires
3 TS2339 per site.

Emit now mirrors upstream svelte2tsx's `__sveltets_2_ensureAction`
shape with our `__svn_` namespace:

```ts
const __svn_action_0 = __svn_ensure_action(
  enhance(__svn_map_element_tag("form"), callback)
);
```

The inner `enhance(...)` is a real call, so TypeScript contextually
types the callback against `SubmitFunction`'s declared input shape
and fires TS2339 on every wrong destructure name. New shim helpers
`__svn_ensure_action` + `__svn_map_element_tag` in
`svelte_shims_core.d.ts`. Design fixture at
`design/action_directive/` (per CLAUDE.md rule #8) proves the shape
before Rust touched — Clean case 0 errors, Wrong case exactly 3
TS2339 at expected positions.

Commit `f91fa70`.

### Fixed — template `{EXPR}` interpolations now participate in type-checking

Plain `{EXPR}` interpolations were emitted as nothing. Our template
walker voided ROOT identifiers via `find_template_refs` to keep
TS6133 off our back, but the full expression never landed in the
overlay — TypeScript had no opportunity to check it against
enclosing control-flow narrowing, scope bindings, or literal-key
types.

Visible consequences users reported:

- `{#if form?.success}{form.error}{/if}` on a hand-typed
  discriminated union — upstream fires TS2339 on the wrong-branch
  `.error` access; we fired nothing.
- `{m['login.pin']()}` where `m` is paraglide's generated messages
  object — upstream fires TS7053 on the missing literal key; we
  fired nothing.

Emit each plain interpolation as an expression statement inside its
enclosing scope, prefixed with a sentinel comment the post-walk
scanner uses as a token-map anchor:

```ts
if (form?.success) {
  void [form?.success];
  /*svn_I*/ form.error;
}
```

`collect_interpolation_token_map` zips `/*svn_I*/` sentinels with
fragment-walk-order expression ranges and pushes a TokenMapEntry
per site so diagnostics surface at the user's `{EXPR}` position.
Paren-wrap protects against multi-clause expressions parsing as
statement heads. 110 existing emit-snapshot fixtures picked up
additive lines.

Note: SvelteKit's `ActionData` type (from generated `$types`) uses
`OptionalUnion<U>` which synthesizes `?: never` for every other
branch's keys — reading `form.error` under `{#if form?.success}`
returns `undefined` rather than firing TS2339. Upstream behaves
the same. Our fix correctly catches hand-typed discriminated
unions; Kit-standard `ActionData` reads as designed.

Commit `ae15e45`.

### Fixed — code-frame caret aligns under tab-indented source

Windows-reported cosmetic bug: tab-indented file fired
`bind:value={addAssemblyPrice}` TS2322 but the `^^^` caret rendered
several visual columns LEFT of the actual error (under
`type="number"` on the line above). Root cause was the caret line
being padded with literal spaces while the source line rendered
tabs verbatim — terminal expansion made the source wider than the
padding counted for.

Fix mirrors each whitespace character from the source line into
the caret prefix (tab→tab, anything else→space). Terminal applies
the same expansion to both lines so the caret lands under the
error regardless of the configured tab width. Extracted
`render_code_frame` as a pure helper with 4 regression tests.

Purely cosmetic — no change to diagnostic content, line:col
numbers, or machine/machine-verbose outputs (those don't render a
code frame).

Commit `fe12814`.

### Workflow — GitHub releases instead of manual tagging

`gh release create vX.Y.Z --latest=true` now owns tag creation —
no more separate `git tag` + `git push origin vX.Y.Z` steps.
Collapses to one command, keeps tag and release in sync by
construction (v0.3.8 drifted between them for a session until
force-reconciled). CLAUDE.md updated.

Commit `91f59d4`.

### Docs — parity-findings write-up

New `docs/` tree with an investigation log covering the three
fixes above, the explicit non-findings (ActionData OptionalUnion,
duplicate `</form>`), a SvelteKit typed-callback audit, and
parity numbers before/after.

Commit `ae7d365`.

## [0.3.8]

Patch release: Windows fixes plus two correctness bugs that affected
real-world monorepo and SvelteKit-Vite setups.

### Fixed — Windows workspace paths produced "0 errors in 0 files"

`std::fs::canonicalize` on Windows always returns the verbatim/UNC
form `\\?\D:\…`, even for plain drive paths. tsgo silently rejects a
workspace root passed in that form (it doesn't treat `\\?\D:\app` as
equivalent to `D:\app`), and our lexical glob matching — TS `include`
patterns use forward slashes — doesn't survive the prefix either.

Symptom seen in a user report: upstream `svelte-check` found 19
errors in 6 files on a SvelteKit project under `D:\…`; our tool
reported `0 errors and 0 warnings in 0 files` with no indication of
what went wrong. Banner gave it away — we printed
`\\?\D:\GitHub\…`, upstream printed `d:\GitHub\…`.

Swapped every runtime `canonicalize` call (9 sites across cli, core,
typecheck) for `dunce::canonicalize`, which returns the plain
`D:\…` form whenever it's representable. Test code unchanged.

Commit `7ce4d8e`.

### Fixed — JS runtime discovery ignored PATHEXT on Windows

The compiler-warning bridge's `which_in_path` did `dir.join(name)`
with bare `"node"` / `"bun"` and tested `.is_file()`. On Windows the
real filename is `node.exe` — a bare-name lookup never hits. The
bridge silently no-op'd on every Windows install even when
Node/Bun was on PATH, and users lost the `svelte/compiler`
diagnostic stream (`state_referenced_locally`,
`element_invalid_self_closing_tag`, accessibility warnings, and the
other dozens of compiler warnings).

Extended discovery to iterate PATHEXT suffixes after the bare-name
attempt. Refactored into a pure `which_in(path_var, pathext, name)`
helper so tests exercise the PATHEXT logic without mutating process
env. Bare-name lookup still wins on Unix and also when callers pass
`node.exe` directly.

Commit `f11711e`.

### Fixed — `vite/client` / `vitest/globals` silently dropped from overlay

`is_resolvable_types_entry` classified any unscoped `foo/bar` entry
as a relative filesystem path, tried to locate it on disk, failed,
and silently dropped the entry before tsgo saw it. Real-world
victims: `vite/client`, `vitest/globals`, `astro/client`,
`@sveltejs/kit/types`. Dropping them erased the ambient types those
packages provide (`import.meta.env`, CSS module side-effect imports,
Vitest globals) and produced spurious TS2304/TS2307 cascades against
user code that type-checks cleanly upstream.

Replaced the relative-path heuristic with a narrower test (entry
starts with `.` or `/`) plus a `split_package_entry` helper that
separates the package root from the subpath. Package-subpath entries
are kept when `node_modules/<pkg>/package.json` exists; tsgo's own
module resolver handles the subpath via the package's exports map /
typesVersions / bundled `.d.ts` — trying to second-guess which file
it resolves to is what got us dropping valid entries in the first
place.

Commit `f563021`.

### Fixed — solution-style tsconfig redirect missed real monorepo layouts

`escape_solution_tsconfig` is the hatch that redirects from a
solution-style root tsconfig (pure references, no `include`) to a
sub-project tsconfig that actually declares path aliases, so `$lib`
and friends resolve. Two holes in the classifier:

1. References pointing at a variant filename like
   `tsconfig.app.json` were resolved to the directory and then
   rejoined with `tsconfig.json` — discarding the explicit filename
   the user wrote. Depending on the layout, the redirect either
   landed on a different file or bailed out entirely.

2. The `paths`-presence check parsed the leaf config alone and
   missed the common monorepo pattern where `paths` is declared
   once in a shared `tsconfig.base.json` and inherited via
   `extends`. We'd see an empty `paths` on the leaf, skip the
   redirect, and leave the user stuck on the solution root.

Honor the reference's filename when it names a file. Walk the full
extends chain via `load_chain` for the paths-presence check. Both
regressions are locked by dedicated unit tests.

Commit `a7d6adb`.

### Fixed — pnpm/bun tsgo discovery sorted versions lexicographically

`find_in_package_store` picked the "newest" `@typescript+native-preview@<version>`
directory by string order and took the last. String compare
mis-orders every multi-digit boundary: `...9` beats `...10`, `9.0.0`
beats `10.0.0`, `1.9.0` beats `1.10.0`.

Current tsgo naming `7.0.0-dev.YYYYMMDD.N` is fine today because `N`
stays single-digit and the date is fixed-width, but each axis is one
cycle from silently downgrading users. Replaced with proper semver
compare via the `semver` crate.

Commit `507a08f`.

### Cleanup — removed dead `svn-lint` crate

`crates/lint` was five lines of module docs with zero code. The CLI
listed it in its dependencies, pulling it through the workspace
build for nothing. Deleted. We'll re-add when there's an actual
rule to ship.

Commit `28ba5fd`.

## [0.3.7]

Patch release: two correctness fixes that close ~30% of the a CMS bench
parity gap with upstream `svelte-check` (default mode). No emit-
shape surprises; no regression on any other bench.

### Fixed — component-instantiation scaffolding for dotted tag names

`<UI.TextInput>`, `<ui.MyButton>`, `<Foo.Bar>` and similar member-
expression component invocations were silently disqualified in the
analyze phase — the template-check body emitted nothing for them.
Consequence: any type mismatch on props or bindings at those sites
passed silently.

The disqualifier was a one-line early return (`if c.name.contains('.')
return`) carried over from a v0.1 scope cut. The emit path already
handled dotted names correctly: `__svn_ensure_component(UI.TextInput)`
is a valid TypeScript member-expression value, and the root
identifier (`UI`) is voided via the existing template-refs pass so
the barrel import doesn't trip TS6133.

Dropping the return unlocks the full component-check emission for
member-expression components. a CMS bench (which leans heavily on this
pattern in its `UI` barrel) picked up 20 real user-code bugs that
were previously invisible.

Snapshot `htmlx2jsx/component-name-dot` updated to the new emit
shape; upstream svelte2tsx's reference output for the same input
produces the equivalent construct call.

Commit `a654def`.

### Fixed — TS5097 parity on user-authored `.ts`-extension imports

The overlay builder had `allowImportingTsExtensions: true` hardcoded
on every run — carried from an earlier architecture where we briefly
rewrote `.svelte` imports to `.svelte.ts`. That rewrite was removed
long ago; the flag stayed. Side effect: when users wrote
`import { x } from './helper.ts'` in their own Svelte source
(explicit `.ts` extension), our overlay silenced the TS5097 upstream
fires by default.

Upstream's own overlay doesn't set the flag. Their overlay inherits
whatever the user's tsconfig declares. If the user opts into
`allowImportingTsExtensions` in their tsconfig, `.ts`-extension
imports are fine; otherwise TS5097 fires.

This release matches upstream's behavior exactly. The flag is now
inherited, not forced. Users who want `.ts`-extension imports set
it in their own tsconfig and our overlay picks it up through the
extends chain.

The flag was NOT load-bearing on our `.svelte` overlay resolution:

- `allowArbitraryExtensions: true` handles `.svelte` imports via
  the `.d.svelte.ts` ambient sidecar.
- The sidecar's `.ts` re-export is legal under declaration-file
  rules regardless of `allowImportingTsExtensions`.

Both of those still work after the change.

Fixture `43-user-include-patterns` updated: the test's deliberate
`import from './helper.ts'` line now expects TS5097 (matching
upstream behavior for a user whose tsconfig doesn't opt in). The
fixture's note explains the parity rule.

Commit `b912b77`.

### Scoreboard delta on bench/a CMS bench

| metric                     | pre-release | post-`a654def` |          post-`b912b77` |
| -------------------------- | ----------: | -------------: | ----------------------: |
| ours errors                |         321 |            340 |                 **384** |
| overlap with upstream      |         156 |            159 |                 **219** |
| upstream-only (our misses) |         176 |            173 |                 **113** |
| files_with_problems        |          64 |             73 | **115** (upstream: 116) |

Net: **63 upstream catches newly matched this release** (from 176
misses down to 113, or +60 on the overlap axis). No regressions on
the other four benches (our Svelte-4 control 1124/0/2/2,
our Svelte-5 control 1/1/0/1, a music-PWA bench 88/0/0/0, a component-lib bench
832/8/127/51 all unchanged).

### Not in this release (documented for context)

- **Template-attribute-expression preservation for DOM elements.**
  Investigated as a candidate for closing the remaining 113 a CMS bench
  misses. Source-location classification showed the reachable yield
  was only ~20-35 catches (18-30%), not the ~80 originally estimated:
  ~55 of the 113 misses are in component-callback contexts we
  ALREADY emit, where the blocker is tsgo's current limitations on
  JSDoc typedef inference and discriminated-union narrowing — not
  anything we can fix in emission. Deferred until tsgo matures or a
  clearer ROI appears. See `notes/NEXT.md` session notes for the
  full classification.

## [0.3.6]

Patch release: sibling-visibility fix for solution-style monorepos

- pnpm isolated-install tsgo discovery + docs-URL routing accuracy.

### Fixed — sibling-visibility on solution-style tsconfig redirects

When the CLI detected a project-references solution root
(`{"files": [], "references": [...]}`) and redirected the workspace
into a sub-project (typical SvelteKit monorepo shape), transitive
imports into sibling referenced projects fired tsgo's "File not
listed within the file list of project" error. The sub-project's
`include` patterns only covered its own tree; imports into
`../services/...` or `../packages/...` had no matching glob in the
overlay.

The overlay builder now consults a new helper,
`svn-core::tsconfig::flatten_references_from_chain`, which:

- Walks the redirect target's full extends chain and collects every
  `references[]` entry across the chain.
- **Transitively expands** each ref's own `references[]` via BFS
  with visited-set dedupe (capped at 256 hops). Critical for
  monorepos where `packages/types` references `packages/db`, and the
  sub-project imports from types but pulls db files transitively.
- Each resolved reference contributes its own `include` (anchored
  at that project's dir) + `exclude` (absolute-anchored) + `paths`
  (BFS per-pattern first-wins).

The overlay merges these into its own include/exclude/paths, with
the redirect target's declarations winning per-key for paths
conflicts (inner-wins). The solution root's own `references[]` is
_not_ walked — following coordinating-only refs (e.g. `functions`
alongside `console`) would pull in code the user didn't ask us to
type-check.

Concrete result on a big monorepo: solution-root redirect
now completes without the init.ts "not listed" error. For
`bench/our Svelte-5 control` specifically: 2 errors → 1 error (the
remaining one is a legit tsgo "Excessive stack depth" on a heavy
conditional type).

Commits: `bad54b4` (canonical-loader regression fixtures lock the
groundwork), `33ebd89` (the helper + 5 unit tests), `abc2b11` (the
overlay wiring + 2 integration tests + CacheLayout plumbing).

### Fixed — tsgo discovery under pnpm/bun isolated installs

Previously only walked the hoisted path
`node_modules/@typescript/native-preview/bin/tsgo.js`. Under pnpm
8+'s default `shamefully-hoist=false` (and bun's analogous `.bun/`
layout), that symlink is absent — tsgo lives in
`node_modules/.pnpm/@typescript+native-preview@<version>/...`
instead. Users had to set `TSGO_BIN` manually.

New resolution order at each ancestor: env var → hoisted native →
hoisted wrapper → `.pnpm/` store walk (newest version wins,
native-binary preferred) → `.bun/` store walk. Hoisted paths still
beat store-fallback, so happy-path users pay zero extra cost.

Commit `662b207`.

### Fixed — compiler-error docs URL routing

Bridge-reported diagnostics with `Severity::Error` (parse errors as
`compile_error`, forced-error overrides) were being given the
`svelte.dev/docs/svelte/compiler-warnings#<code>` URL — the
warnings-page anchor, which 404s for error codes. Upstream routes
those to `compiler-errors#<code>`.

New `compiler_code_docs_url(code, severity)` helper matches
upstream `svelte-check`'s `getCodeDescription` shape exactly:
route by severity, require first-char-lowercase + `_`-or-`-`
separator (filters out TS numeric codes, PascalCase identifiers,
opaque slugs), normalize `-` → `_` before joining with the URL.
7 unit tests.

Commit `a2b0fdf`.

### Scoreboard

| bench                             | before (0.3.5) | after (0.3.6) | vs upstream --tsgo                                                                                                                                                                                                                           |
| --------------------------------- | -------------- | ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| our Svelte-4 control              | 1124/0/2/2     | 1124/0/2/2    | exact parity                                                                                                                                                                                                                                 |
| our Svelte-5 control (redirected) | 2/2/0/2        | **1/1/0/1**   | **exact parity**                                                                                                                                                                                                                             |
| a component-lib bench             | 832/8/127/51   | 832/8/127/51  | +8 errors vs tsgo's 0, but upstream's tsgo run fatally bails on a missing `@types/node` (our overlay filters unresolvable types entries); upstream returns 0 from silent failure. Our 8 errors are real user-code bugs. We are more correct. |

## [0.3.5]

Patch release: two user-reported bugfixes + four code-review follow-ups.
Scoreboard unchanged from 0.3.0 (4/6 benches at exact `--tsgo` parity).

### Fixed — two user-reported bugs on real SvelteKit projects

- **Line numbers for diagnostics on hoisted imports were off by the
  count of synthetic `declare const` stubs.** When the emit crate
  prepends body-local stubs (`declare const <name>: ...;`) to the
  hoisted prelude, those lines have no entry in
  `hoisted_byte_offsets` — but the line-map walker was pairing each
  newline in `s.hoisted` with the next source offset anyway, shifting
  every real hoist's mapping N-stubs too far. Result: a TS6133 on a
  `type AppVideo` import pointed at the `}` of `interface Props` five
  lines below. Script-split now exposes `stub_prefix_len`; emit skips
  past the stubs before aligning with the first real offset. Root
  cause fix, no snapshot changes.
- **Type-only imports consumed only in template casts (`{fn(x as
AppVideo)}`) fired false-positive TS6133.** `AppVideo` is
  type-only, so `collect_top_level_bindings` correctly skipped it
  (voiding a type name fires TS2693), which meant template-ref
  intersection never matched it, which meant the void-refs block
  never referenced it — tsgo then flagged the import as unused. Fix:
  emit now intersects `find_template_refs` output with a new
  `collect_type_only_import_bindings` set and synthesizes
  `type __svn_tpl_type_refs = [AppVideo, …];` at module scope.
  Locked with bug fixture
  `60-type-only-import-used-in-template-cast`.

### Changed — code-review follow-ups

- **UTF-8-safe ANSI stripping in the tsgo output parser.** The
  byte-by-byte cast to `char` turned UTF-8 continuation bytes into
  U+0080–U+00FF individually, corrupting any Unicode filename or
  diagnostic message before the line-map and path-reverse stages
  saw them. Non-ESC runs are now copied as string slices; CSI
  introducer bytes and terminators are all ASCII so byte-indexed
  lookaheads still land on char boundaries.
- **Overlay builder now walks the canonical tsconfig loader.** The
  overlay had its own extends walker with a local `resolve_extends`
  that only did `dir.join(reference)` — missing package extends
  (`@tsconfig/svelte`), `.json` inference, node_modules walk-up,
  and implicit `${configDir}` substitution. Each of the five
  derived fields (`paths`, `rootDirs`, `include`, `exclude`,
  `types`) also re-read every tsconfig in the chain. A new
  `svn-core::tsconfig::load_chain` helper returns every visited,
  substituted config in BFS order; the overlay walks it once and
  aggregates per-field. Reinstates CLAUDE.md's "no parallel
  JSON-reading shortcuts" rule. Drops `json5` from `svn-typecheck`.
- **Instance script parsed once per document in the emit hot
  path.** `emit_document` was calling `parse_script_body` on the
  same `instance.content` in four separate places with four
  separate allocators. Consolidated to one top-of-function parse;
  every downstream analyze call reads from the single
  `&parsed.program`. Props-type annotation also cached once. Pure
  perf win — no semantic change, all snapshots unchanged.
- **Store auto-subscribe scanner skips strings, comments, and
  template-literal static segments.** Previously a `"$store"`
  inside a string literal was accepted as a potential store ref
  (documented limitation in a test). Mini lexer now skips
  `// line`, `/* block */`, `"…"`, `'…'`, and the static parts of
  template literals. `${…}` interpolations are re-scanned as code
  so a `$store` inside an interpolation still gets picked up. Brace
  counting per-level handles nested object literals and nested
  templates. Escape-aware.

### Scoreboard

Unchanged from 0.3.0. Warmed bench on a component-lib bench: 832/8/127/51,
matching pre-session.

## [0.3.0]

### Parity milestone

**4 of 6 real-world benches at exact parity with `svelte-check --tsgo`.**

| bench                                     | ours (F/E/W/P)   | svelte-check --tsgo | svelte-check default | Δ E                    |
| ----------------------------------------- | ---------------- | ------------------- | -------------------- | ---------------------- |
| our Svelte-4 control (1000-file monorepo) | 1124/**0**/2/2   | 1125/1/2/3          | **6511/0/2/2**       | **0** ✓                |
| our Svelte-5 control                      | 1359/**2**/44/17 | 1359/**2**/44/17    | 7290/1/44/16         | **0** ✓                |
| a music-PWA bench                         | 88/**0**/0/0     | 88/**0**/0/0        | 1410/0/0/0           | **0** ✓                |
| a reader bench/web                        | 113/**0**/0/0    | 113/**0**/0/0       | 724/0/0/0            | **0** ✓                |
| a CMS bench                               | 211/321/67/64    | 211/419/67/121      | 5501/331/67/116      | −10 vs default         |
| a component-lib bench                     | 832/8/127/51     | 750/0/127/48        | 5751/6/127/49        | +8 (ours more correct) |

### Added — component-prop + event typing

- **Required-prop enforcement direct from the `new $$_C(...)` site.**
  `__svn_ensure_component`'s `Component<P>` overload returns
  `new (options: { target?: any; props?: P }) => ...` — exact `P`
  (no Partial wrapping). Missing required props fire TS2741 at
  the component-name source position with the precise error code
  (Svelte 5 runes). Earlier v0.3 attempts used a
  `satisfies InstanceType<...>['$$prop_def']` trailer that fired
  TS1360 at wrong position; replaced by direct prop-type check +
  call-span `TokenMapEntry` source-map.
- **Typed event-handler narrowing via `$$Events`.** When a child
  component declares `interface $$Events` or `type $$Events`, the
  consumer's `<Child on:myevent={handler}>` narrows `handler`'s
  parameter to `(e: CustomEvent<E[K]>) => any`. Wrong-payload
  handlers fire TS2345 at the `on:event={handler}` directive
  position. Typed `createEventDispatcher<T>()` WITHOUT `$$Events`
  stays lax (matches upstream's `__sveltets_2_with_any_event`
  behavior — see DEFERRED notes).
- **DOM `bind:` coverage expanded.** In addition to the v0.2
  `bind:contentRect` / `bind:contentBoxSize` / etc. family:
  - HTMLImageElement: `naturalWidth`, `naturalHeight`.
  - HTMLMediaElement: `duration`, `seeking`, `ended`, `readyState`.
  - HTMLElement layout: `clientWidth`, `clientHeight`,
    `offsetWidth`, `offsetHeight` (emitted inline at the
    bind-site so block-scoped iterator names in
    `bind:clientWidth={items[i].width}` resolve correctly).
  - Bidirectional fixed-type: `bind:checked` (boolean),
    `bind:files` (FileList | null).
  - Bidirectional attribute-aware: `bind:value` on `<input
type="number">` / `<input type="range">` → number; on
    `<input>` default / `<input type="text">` / `<textarea>` →
    string.
- **`bind:this` on DOM elements.** Direct-assignment emit
  (`EXPR = null as any as HTMLElementTagNameMap['tag'];`) —
  not lambda-wrapped. TypeScript's control-flow analysis
  narrows `EXPR` from `T | null` to `T` for subsequent uses,
  matching upstream's `Binding.ts:86-93` semantics. Lets
  `let ref = $state<HTMLElement | null>(null)` flow as
  `HTMLElement` at downstream prop-passing sites.
- **`bind:this` on components** covers both simple-identifier
  and member-expression targets (`bind:this={refs.input}`).
- **`bind:X={getter, setter}` get/set form.** Svelte 5's
  two-function bind syntax modeled as `PropShape::GetSetBinding`
  emitting `name: (getter)()` so required props are seen present.
- **Byte-span source maps.** New `TokenMapEntry` alongside
  `LineMapEntry` in the typecheck mapper. Diagnostics in
  synthesized regions get remapped to tightest-matching source
  byte spans; drops only when neither token-map nor line-map
  covers. Per-feature post-scans for component calls,
  DOM-binding checks, `bind:this` assignments, `$on` event-name
  literals pair overlay sites 1:1 with user source.

### Added — shape alignment with upstream

- **Conditional Svelte-4 widen** matching upstream's
  `__sveltets_2_PropsWithChildren<Props, Slots>` +
  `__sveltets_2_with_any(…)` factory pattern:
  - No widen for pure-Svelte-5-runes components.
  - `& { children?: any }` when the component has `<slot>` usage.
  - `& { [index: string]: any }` (`__SvnAllProps`) when the
    component uses `$$props` / `$$restProps` (whole-document
    scan covers both script AND template `{...$$props}` spreads).
  - Both together when both apply.
    Previous version intersected `{slot?, class?, style?} &
{[index: string]: any}` unconditionally, contaminating tsgo's
    assignability check (missing-required-prop fired TS2322 top-
    level with TS2741 as sub-message instead of TS2741 directly).
    Now matches upstream's minimal widen pattern; TS2741 surfaces
    with the precise error code (Svelte 5 runes) or as upstream's
    TS2322+TS2741 chain (Svelte 4 widen cases — same underlying
    info, same visual position).

### Added — diagnostic method + fixture infrastructure

- **"Diff the real upstream artifact" method** codified in
  CLAUDE.md. Concrete 6-step process: anchor on a real failing
  file → read upstream's actual svelte2tsx output → read ours via
  `--emit-ts` → side-by-side diff at the diagnostic site → lock
  upstream's shape as a tsgo fixture → port. Used to close every
  bench parity delta this release.
- **Phase A fixture gate** (`design/phase_align_upstream/`).
  Six tsgo-validated TS files that anchor upstream's
  `Render<T>` + `isomorphic_component` pattern for Svelte 5
  runes components, typed dispatchers, and generic-bearing
  dispatchers. Regression anchor for future shape work.

### Added — bench tooling

- **`scripts/bench.mjs --mode parity`.** Runs our binary +
  upstream `svelte-check` + `svelte-check --tsgo` (when
  available) on the same workspace; prints a side-by-side
  comparison of FILES, ERRORS, WARNINGS, FILES_WITH_PROBLEMS
  counts. Exits non-zero on drift from the best-available
  upstream baseline. Solution-style tsconfig redirects detected
  - propagated. `findUpstreamSvelteCheck` walks
    `node_modules/.bin/`, `node_modules/.pnpm/`,
    `node_modules/.bun/svelte-check@X/`, and
    `node_modules/.pnpm/svelte-check@X/` layouts; prefers 4.4+
    (first `--tsgo`-capable release) when multiple candidates
    exist.

### Fixed — pre-existing test failures

- **SvelteKit kit-file diagnostics surface correctly.** Two bugs
  that silently dropped diagnostics on `+page.ts` / `+layout.ts`
  / `+server.ts` after `kit_inject` spliced `: T` annotations:
  - `CacheLayout::original_from_generated` was stripping `.ts`
    from kit mirror paths (`+page.ts` → `+page`), so tsgo's
    reported path failed reverse-mapping and the diagnostic
    never reached the user.
  - Kit overlays carry empty `line_map`/`token_map`; the
    position translator previously dropped any diagnostic
    without a map entry. `MapData` now carries an
    `identity_map: bool` flag (set for kit inputs) so positions
    pass through unchanged — correct because `kit_inject`
    splices only same-line `: T` annotations and never adds
    lines.
- **Hoisted-import columns match source.** `split_imports` now
  preserves each hoist span's leading same-line whitespace, so
  overlay imports keep the source indentation. Fixes column
  drift on TS2307 module-resolution errors: `import nope from
'../../outside'` reports col 21 (matching upstream's expected)
  instead of col 17 (overlay with stripped indent).
- **Hoisted-type stubs use richer type annotation.**
  `script_split`'s `declare const <body-local>` stub emitted for
  body-local names referenced by hoisted types now uses
  `{ [key: string]: any } & ((...args: any[]) => any)` instead
  of plain `any`. Preserves `keyof typeof <local> = string`
  (previously widened to `string | number | symbol`, tripping
  TS1023 on user `<local>[stringKey]` subscripts) and callable
  references (`typeof fn`). Closes two pre-existing test
  failures.
- **Doctest fence.** Illustrative TypeScript code in
  `emit_component_call`'s doc comment now lives in a
  ` ```text ` fenced block; rustdoc no longer tries to
  compile it as Rust.

### Fixed — corner cases

- **`bind:NAME` shorthand on components.** Bare-shorthand form
  (`<Child bind:items />` desugaring to `<Child
bind:items={items}>`) now emits as `PropShape::Shorthand`
  rather than being silently dropped.
- **`bind:X={getter, setter}` consumer-side.** Svelte 5's
  two-function bind form is now modeled; consumers of children
  with required props that the user passes via get/set no
  longer fire spurious "missing required prop" TS2741.
- **DOM-binding flow narrowing.** One-way DOM bindings
  (`bind:clientWidth`, `bind:contentRect`, etc.) previously wrapped
  the assignment in a never-called lambda — isolating the
  assignment from TS flow analysis. Now emits as a plain
  statement so the assignment's RHS type narrows EXPR for
  subsequent uses, matching upstream's `Binding.ts:86-93`
  semantics. Eliminates `our Svelte-4 control`'s last FP (1→0 errors).
- **`bind:this` on DOM elements: same narrowing fix.** Previously
  lambda-wrapped; now plain assignment. Closes the
  `let iconEl = $state<HTMLElement | null>(null)` →
  `<button bind:this={iconEl}>` → `<Child {iconEl}>` narrowing
  gap that caused a FP on our Svelte-5 control.

### Known limitations (match upstream behavior)

These are intentional gaps where upstream `svelte-check` is
deliberately permissive; our tool matches that laxity to
preserve drop-in parity. Every item below verified against
upstream source with file:line citations.

- **Typed `createEventDispatcher<T>()` consumer narrowing.**
  Child: `const d = createEventDispatcher<{change: {checked: boolean}}>()`,
  parent: `<Child on:change={({detail}) => ...}>` — `detail` is
  `any`, not narrowed. Upstream's `__sveltets_2_with_any_event`
  (svelte-shims.d.ts + addComponentExport.ts:417) deliberately
  widens consumer handlers unless `<script strictEvents>` or
  explicit `$$Events` is set. Our existing lax `$on` overload
  matches.
- **`bind:value` on `<select>`.** Accepts any type. Upstream's
  `svelte-jsx.d.ts:1342` declares `HTMLSelectAttributes['value']?:
any`. No `<option>` value-union inference anywhere upstream.
- **`bind:group` on `<input type="checkbox|radio">`.** Silent.
  Upstream's `Binding.ts:99-108` emits
  `EXPR = __sveltets_2_any(null);` (widen-to-any). Neither
  direction catches errors upstream either.
- **Cross-HTMLElement distinctions for `bind:this`.** TS's DOM lib
  treats element subtypes as structurally compatible. Upstream's
  `Binding.ts:71-94` accepts any HTMLElement subtype. Blocked on
  [TypeScript issue #45218](https://github.com/microsoft/TypeScript/issues/45218)
  (stale since 2021).

### Known bench discrepancies

- **Upstream default `svelte-check` reports 5-12× more FILES** on
  large workspaces (our Svelte-4 control: 6511 FILES vs ours 1124
  vs `svelte-check --tsgo` 1125). Upstream default crawls all
  `.svelte/.ts/.js/.d.ts` on disk via TypeScript's LanguageService
  (supporting hover/autocomplete paths), including declaration
  files unrelated to the type-check surface. Our FILES matches
  `svelte-check --tsgo` exactly on every verified bench (the
  meaningful "what was actually type-checked" count). Users
  wanting default-svelte-check denominator parity should run
  `--tsgo`.

### Performance

- our Svelte-4 control bench (1124 files): warm 2.31s median (v0.2.5
  baseline: 2.30s, within noise). Cold 3.4s, dirty 2.4s.

## [0.2.5]

### Fixed — monorepo parity

- **Monorepo-root parity closed.** Running `svelte-check-native
--workspace .` at the root of a TS project-references solution
  (`tsconfig.json` with `"files": []` + `"references": [...]` — the
  common SvelteKit-monorepo root shape) no longer misreports
  thousands of `Cannot find module '$lib/...'` errors. The CLI
  detects solution-style tsconfigs at resolve time and redirects
  the tsconfig and workspace to a sub-project's `tsconfig.json`
  that carries real `compilerOptions.paths`. Prints a diagnostic
  line on stderr explaining the redirect. Root-workspace runs now
  produce the same diagnostics as the app-scoped run
  (`cd src/apps/foo && svelte-check-native --workspace .`) on the
  reference SvelteKit monorepo — 0 user errors. Pass
  `--tsconfig <path>` to override the heuristic.
- **Diagnostic-mapper drop.** Overlay diagnostics whose position
  falls outside every `LineMapEntry` (synthesized scaffolding —
  component-call blocks, default-export type, template wrapper,
  void block) are now dropped rather than clamped to the nearest
  verbatim source line. Previously surfaced as FPs at positions
  the user's code doesn't occupy. Mirrors upstream svelte-check's
  source-map-driven filter. Biggest practical win: real-world
  codebases using bits-ui / shadcn / tailwind-variants no longer
  report "union type too complex" / "Omit'd prop doesn't exist"
  at synthesized component-call sites.

### Added — emit fidelity

- **Spread props into component literal** (#41 phase 1).
  `<Comp {...rest}>` emits `{...(rest)}` inside the props object
  so TS checks spread against the target Props.
- **Implicit children synthesis** (#41 phase 2). Component with
  non-snippet body content emits a synthesized
  `children: () => __svn_snippet_return()` key so Svelte-5
  components declaring `children: Snippet` (required) accept
  `<Comp>body</Comp>` cleanly.
- **`bind:this` on components** (#41 phase 3) emits
  `x = __svn_inst_N;` after construction. x's declared type now
  gets checked against the component's instance shape; previous
  `!` definite-assign rewrite handled the declaration side but
  missed the type-compatibility signal.
- **Svelte-4 with `<slot>`** (#41 phase 4) wraps default-export
  Props in `Partial<>` — mirrors upstream's
  `__sveltets_2_isomorphic_component_slots` vs plain variant.
- **Component `bind:NAME`** emits as a regular prop key (e.g.
  `bind:value={x}` → `value: x`), so child Props declarations
  catch type mismatches.
- **DOM one-way-not-on-element bindings** (`bind:contentRect`,
  `bind:contentBoxSize`, `bind:borderBoxSize`,
  `bind:devicePixelContentBoxSize`, `bind:buffered`,
  `bind:played`, `bind:seekable`) emit phantom
  `__svn_any_as<TYPE>(expr)` contract checks against the declared
  target type.

### Added — SvelteKit coverage

- `$types` injection for `+server.ts` handler signatures.
- `kit_inject` covers the full `+page.ts` / `+layout.ts` /
  `+page.server.ts` / `+layout.server.ts` family: `ssr` / `csr` /
  `prerender` / `trailingSlash` get their fixed-union types;
  `load`'s first parameter gets
  `{Page|Layout}{Server?}LoadEvent`.
- Import-following via overlay-for-every-Svelte. User code
  importing `type { Foo } from './Panel.svelte'` resolves to the
  overlay's hoisted type rather than getting silently erased.

### Added — tests + packaging

- **Full upstream sample corpus**. 22 previously-skipped
  htmlx2jsx samples unskipped (stale pre-v0.2 skip list); all 240
  `.svelte`-bearing svelte2tsx samples now run (was 57 `.v5`-only).
  387 emit snapshots total, pure emit-shape regression coverage.
- **Exact-shape baselines for v5 / v5-stores fixtures**.
  `baselines.json` now carries per-error
  `{code, line, column, message_contains?}` lists;
  `CAPTURE_BASELINES=1` regenerates on deliberate emit changes.
- **npm dist generator-driven** via `scripts/prepare-release.mjs`
  into a gitignored `dist-packs/pkgs/`; the repo no longer
  commits per-platform package directories.

## [0.2.0] — Svelte 4 + Svelte 5 parity

### Added

- **Svelte 4 surface support**: `export let`, `$:` reactive
  declarations + statements, `on:event` directives,
  `<slot>` / named slots with `let:` destructuring,
  `createEventDispatcher`, `bind:` on components,
  `bind:this={x}` on elements, renamed exports
  (`export { name as alias }`), `$$Props` / `$$Events` /
  `$$Slots` interfaces, `$$slots` / `$$props` / `$$restProps`
  ambients, `export function` / `export const`. Every
  Svelte-4-specific helper lives under
  `crates/*/src/svelte4/` with a `// SVELTE-4-COMPAT` marker so
  removal is mechanical when Svelte 4 is officially retired.
- **Parity gate**: 1000-file mid-migration SvelteKit workspace
  type-checks at 0 real errors, tying upstream
  `svelte-check --tsgo`.

## [0.1.2]

### Fixed

- **`$state<Promise<T>>(new Promise(() => {}))` no longer fires a
  spurious TS2769 "Promise<unknown> not assignable" diagnostic.** The
  `$state` shim now has two overloads (normal `T` + no-arg) instead of
  four; the `null` / `undefined` literal-type overloads collided with
  TypeScript's overload resolution on `$state<Promise<T>>(...)`, where
  an explicit `<T>` no longer propagates as contextual type to the
  argument when the overload set includes literal-type variants. The
  inner `new Promise(() => {})` then widens to `Promise<unknown>` and
  no overload matches. This is TypeScript behavior across tsc and
  tsgo. To keep the bind:this pattern the dropped overloads were
  protecting, the emit layer now rewrites
  `let X: Type = $state(null | undefined)` to
  `let X: Type = $state<Type>(null | undefined)` — explicit generic
  from the annotation replaces the literal-type overloads. Net:
  real-world parity bench picks up 2 errors on the reference
  SvelteKit project (which just landed a `$state<Promise<T>>(…)`
  trendline refactor) and 2 errors on `an ML-playground bench`.

## [0.1.1] — docs update

## [0.1.0] — first public release

First publishable cut: drop-in CLI replacement for upstream `svelte-check`,
restricted to Svelte 5+ syntax, powered by `tsgo` for TypeScript
diagnostics and the user's own `svelte/compiler` install for compiler
warnings.

### Features

- **CLI surface parity** with upstream `svelte-check` for the flags this
  project supports: `--workspace`, `--tsconfig`, `--output`,
  `--threshold`, `--fail-on-warnings`, `--diagnostic-sources`,
  `--compiler-warnings`, `--ignore`, `--color` / `--no-color`. Same
  exit codes (`0` clean, `1` problems, `2` invocation error).
- **All four output formats** — `human`, `human-verbose`, `machine`,
  `machine-verbose` — byte-equivalent to upstream so existing editor
  integrations / CI parsers / shell wrappers work without modification.
- **TypeScript diagnostics via `tsgo`** (`@typescript/native-preview`).
  No bundled tsgo — discovered in the user's `node_modules` chain.
  Override with `TSGO_BIN=/path/to/tsgo`.
- **Compiler warnings via the user's `svelte/compiler`** through a
  multi-worker `bun` / `node` bridge subprocess pool. Auto-detects the
  workspace's installed `svelte` package; bridge silently no-ops when
  no JS runtime is on `PATH`.
- **Per-region source maps** that translate every overlay diagnostic
  back to the precise `.svelte:line:column` it came from.
- **Real-world parity verified** against a heavy SvelteKit + TypeScript
  app (1206 `.svelte` files): byte-equivalent diagnostic content to
  upstream `svelte-check` with CSS disabled on both
  (`--diagnostic-sources 'js,svelte'` upstream, `'ts,svelte'` ours —
  semantically identical) → `0 errors / 44 warnings / 15 files with
issues` from both tools.
- **`--tsgo-version`** — print resolved tsgo binary path + its
  `--version` output, for verifying `@typescript/native-preview` is
  at the expected version.
- **`--tsgo-diagnostics`** — forward `--extendedDiagnostics` to tsgo
  and print its perf/memory stats block (file/line/symbol counts,
  memory, phase timings) after the run.
- **`--tsgo`** — accepted as a no-op for command-line compatibility
  with upstream `svelte-check` (tsgo is always on in our pipeline).
- **Partial Svelte 4 syntax compat** — `export let foo` and
  `export { name as alias }` specifier form are lifted into the
  synthesized `Props` type. Full Svelte 4 support (`<slot>`,
  `on:event`, `$:` reactive statements) lands in v0.2.
- **Coding-agent CLI auto-detection**: output defaults to `machine`
  when `CLAUDECODE=1`, `GEMINI_CLI=1`, or `CODEX_CI=1` is set.

### Performance

On the same ~1200-file workload (M-series 8-core, warm cache, median of
3 runs):

| Tool                     | Warm     |
| ------------------------ | -------- |
| `svelte-check-native`    | **~3 s** |
| `svelte-check --tsgo`    | ~13 s    |
| `svelte-check` (default) | ~40 s    |

Cold (no cache, fresh `bun` import): ~7–8 s.

The speed comes from a multi-worker `svelte/compiler` bridge (`cores/2`
parallel `bun` / `node` subprocesses each importing `svelte/compiler`
once), `rayon`-parallel parse + analyze + emit, OXC for JS/TS parsing,
and tsgo's incremental `tsbuildinfo` reused across runs.

### Distribution

- **npm package** with platform-specific binaries: `svelte-check-native`
  (the wrapper) plus `svelte-check-native-{darwin-arm64, darwin-x64,
linux-arm64, linux-x64, win32-x64}` (the binaries). npm picks the
  matching platform package automatically via `optionalDependencies` +
  `os` / `cpu` fields.
- **Cross-built locally** via `cargo-zigbuild` (Zig as the C linker)
  from a single macOS host.

### Cache layout

Generated overlay TypeScript and tsgo's incremental build state live at:

- `<workspace>/node_modules/.cache/svelte-check-native/` (default —
  gitignored everywhere by the standard `node_modules/` ignore rule),
  with
- `<workspace>/.svelte-check/` as the fallback for fresh-clone or
  no-deps fixtures.

### Out of scope (will not implement)

- Watch mode (`--watch`, `--preserveWatchOutput`) — pair with
  `watchexec` or your editor.
- LSP server, autocomplete, hover, go-to-definition — use the official
  Svelte for VS Code extension.
- Svelte 4 syntax (`export let`, `$:`, `<slot>`, `on:` directives).
- `tsc` fallback — tsgo is the only TypeScript backend.
- CSS linting — `--diagnostic-sources css` is hard-rejected with a hint.
