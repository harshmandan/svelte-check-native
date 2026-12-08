//! Implicit-store auto-subscribe: detect `$store` references in a
//! script body and mark `store` as a Writable/Readable for typing.
//!
//! Mirrors upstream svelte2tsx's
//! `language-tools/packages/svelte2tsx/src/svelte2tsx/nodes/ImplicitStoreValues.ts`.
//!
//! **Status: handled by `analyze::store`.**
//!
//! Upstream's `ImplicitStoreValues` walks the script AST collecting
//! `$NAME` references (Svelte's auto-subscribe sigil), then ensures
//! the underlying `NAME` local is typed as a store
//! (`Writable<T>` / `Readable<T>`) so `$NAME` reads compile against the
//! unwrapped value type. Output is consumed by the render-body emit
//! to add definite-assignment / type-narrow scaffolding.
//!
//! Our equivalent lives in [`svn_analyze::find_store_refs_with_bindings`]
//! (`crates/analyze/src/store.rs`). An oxc visitor (`StoreRefProbe`)
//! collects every `$NAME` identifier reference whose base name is a
//! top-level binding and returns the names, `$` included, as a
//! `Vec<SmolStr>`. `lib.rs` strips the `$` into `store_bases`; the emit
//! consumes the result via:
//!
//! - The default-export shape's `Awaited<ReturnType<typeof
//!   $$render>>['exports']` projection naturally preserves the
//!   `Writable<T>` shape via the body-local `typeof <name>` reference.
//!
//! No separate "ImplicitStoreValues" struct exists in our tree; the
//! base names are threaded through `apply_script_body_rewrites` in
//! `script_body_rewrites.rs`.
//!
//! This file exists for parity navigation.
