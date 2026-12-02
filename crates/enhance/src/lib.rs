//! # `svn-enhance` — tsgo-mode enhancements that diverge from upstream
//!
//! This crate is the isolated home for checks that go **beyond** what
//! `svelte-check --tsgo` can do, so that we match the behaviour of the
//! **default** `svelte-check` (the in-process language-server engine)
//! rather than the reduced `--tsgo` command surface we otherwise mirror.
//!
//! ## Why it exists — and why it is temporary
//!
//! Upstream's default engine owns an in-process `LanguageServiceHost` and
//! can install a custom module-resolution host (`svelte-sys` /
//! `DocumentSnapshot`) that resolves `.svelte` files and strips svelte's
//! `declare module '*.svelte'` wildcard, so a missing `.svelte` import
//! surfaces as `TS2307`. The `--tsgo` path (which we mirror) drives tsgo
//! as a subprocess and **cannot** alter its module resolution, so it falls
//! back to that wildcard — which resolves every `.svelte` specifier,
//! including missing ones, to `any` and swallows the error.
//!
//! The upstream maintainer states the constraint directly on
//! `sveltejs/language-tools#2733`:
//!
//! > "The main problem is that there is no way for us to alter the module
//! > resolution to resolve Svelte files."
//!
//! That capability is expected to arrive as a stable TypeScript-Go
//! resolution API only **after TypeScript 7 ships**. Once it lands and
//! `svelte-check --tsgo` resolves `.svelte` natively, everything in this
//! crate becomes redundant.
//!
//! ## Runtime kill-switch
//!
//! Because this layer intentionally diverges from `svelte-check --tsgo`,
//! it can be turned off at runtime — without recompiling — via the CLI's
//! `--disable-enhance` flag or the `SVN_DISABLE_ENHANCE` env var. Both
//! route through `SvelteImportResolver::disabled()` and skip
//! `package_import_aliases`.
//!
//! ## What is here
//!
//! - `missing_svelte_imports`: TS2307 for a `.svelte` import that
//!   resolves to no file — in components and in plain `.ts`/`.js`
//!   modules alike, at every kind of reference — plus the stub that
//!   keeps svelte's `*.svelte` wildcard from typing the missing module.
//! - `package_imports`: `.svelte` files imported through package.json
//!   `imports` (SvelteKit 3's `#lib`), which `--tsgo` sends to svelte's
//!   `*.svelte` wildcard instead of the component's types.
//! - `external_components`: components the program reaches outside the
//!   workspace (a monorepo's other packages, `node_modules`), which
//!   `--tsgo` leaves untyped and the default engine types from their
//!   props. They get overlays of their own.
//! - `parse_rejection`: components svelte2tsx can't convert. `--tsgo`
//!   drops them without a word (its Svelte pass only visits components
//!   svelte2tsx converted); the default engine reports the compiler's
//!   error and svelte2tsx's. Upstream: sveltejs/language-tools#3185.
//!
//! ## Removal is mechanical
//!
//! Every callsite in the core pipeline is tagged `// TSGO-ENHANCEMENT`
//! (the analogue of the Svelte-4 layer's `// SVELTE-4-COMPAT` marker).
//! When upstream catches up: delete this crate, drop the `svn-enhance`
//! dependency, and `grep -r TSGO-ENHANCEMENT` to remove the (few) marked
//! callsites. Nothing in the core crates depends on this one's types.

#![cfg_attr(test, allow(clippy::expect_used, clippy::unwrap_used))]
mod external_components;
mod missing_svelte_imports;
mod package_imports;
mod parse_rejection;
mod rejected_imports;
mod svelte_refs;

pub use external_components::{
    ExternalComponents, component_specifiers, external_components, module_specifiers,
};
pub use missing_svelte_imports::{
    EnhancementDiagnostic, MISSING_MODULE_STUB, MissingImports, StubTarget, SvelteImportResolver,
    components_imported_by, missing_svelte_import_diagnostics,
    missing_svelte_import_diagnostics_in_script, module_stubs,
};
pub use package_imports::package_import_aliases;
pub use parse_rejection::{
    ParseRejection, ParseRejections, RejectionDiagnostic, RejectionKind, parse_rejections,
};
pub use rejected_imports::{RejectedImports, rejected_import_diagnostics};
