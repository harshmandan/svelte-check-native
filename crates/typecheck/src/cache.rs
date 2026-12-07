//! Cache directory management for generated `.svelte.ts` files.
//!
//! Layout:
//!
//! ```text
//! <cache root>/
//!   tsconfig.json                        overlay tsconfig
//!   tsbuildinfo.json                     tsgo incremental build info
//!   svelte/<mirrored relative path>/
//!     Foo.svelte.ts                      generated TypeScript for Foo.svelte
//! ```
//!
//! The cache root is chosen by [`CacheLayout::for_workspace`]:
//!
//!   1. `<workspace>/node_modules/.cache/svelte-check-native/` — preferred
//!      when `node_modules/` exists. This directory is gitignored
//!      everywhere (it's the convention used by eslint, prettier,
//!      vite, vitest, ts-loader, etc.) so the cache is invisible to
//!      git without the user having to add anything to `.gitignore`.
//!
//!   2. `<workspace>/.svelte-check/` — fallback when there is no
//!      `node_modules/` (rare; mostly fresh-clone or no-deps test
//!      fixtures). Users who hit this path are expected to add
//!      `.svelte-check/` to their `.gitignore` themselves.
//!
//! `write_if_changed` skips disk writes when the new content matches what's
//! already on disk — keeps tsgo's `.tsbuildinfo` happy and avoids touching
//! mtimes pointlessly.

use std::path::{Path, PathBuf};

/// Where the cache lives, plus path conventions.
#[derive(Debug, Clone)]
pub struct CacheLayout {
    /// Workspace root the cache belongs to.
    pub workspace: PathBuf,
    /// Cache root: usually `<workspace>/node_modules/.cache/svelte-check-native/`
    /// (gitignored by convention), with `<workspace>/.svelte-check/` as a
    /// fallback when there is no `node_modules`. See [`Self::for_workspace`].
    pub root: PathBuf,
    /// Generated-TS subdir: `<root>/svelte/`.
    pub svelte_dir: PathBuf,
    /// Overlay tsconfig path: `<root>/tsconfig.json`.
    pub overlay_tsconfig: PathBuf,
    /// `.tsbuildinfo` path passed to tsgo.
    pub tsbuildinfo: PathBuf,
    /// Svelte type shims `.d.ts` path: `<root>/svelte-shims.d.ts`.
    /// Re-emitted on every check from `svelte_shims.d.ts` baked into the
    /// typecheck crate. Provides minimal type definitions for `svelte/*`
    /// imports so projects without the real `svelte` package installed
    /// (e.g. the upstream test fixtures) don't fire TS2307.
    pub svelte_shims: PathBuf,
}

impl CacheLayout {
    /// Compute the layout for a workspace. Doesn't create directories.
    ///
    /// Picks `<workspace>/node_modules/.cache/svelte-check-native/` when
    /// `node_modules/` already exists (the common case in any real
    /// Svelte project), and falls back to `<workspace>/.svelte-check/`
    /// otherwise — see the module docs for why.
    pub fn for_workspace(workspace: impl Into<PathBuf>) -> Self {
        let workspace = workspace.into();
        let node_modules = workspace.join(svn_core::NODE_MODULES_DIR);
        let root = if node_modules.is_dir() {
            node_modules.join(".cache").join("svelte-check-native")
        } else {
            workspace.join(".svelte-check")
        };
        let svelte_dir = root.join("svelte");
        let overlay_tsconfig = root.join("tsconfig.json");
        let tsbuildinfo = root.join("tsbuildinfo.json");
        let svelte_shims = root.join("svelte-shims.d.ts");
        Self {
            workspace,
            root,
            svelte_dir,
            overlay_tsconfig,
            tsbuildinfo,
            svelte_shims,
        }
    }

    /// Map an original `.svelte` source path to its generated overlay
    /// inside the cache (the file that holds the actual emitted TS).
    ///
    /// `<workspace>/lib/Foo.svelte` → `<cache>/svelte/lib/Foo.svelte.svn.ts`.
    ///
    /// The `.svn.ts` middle segment is what keeps this overlay from
    /// colliding with a user's same-named `.svelte.ts` runes module
    /// (Svelte 5 convention: `Foo.svelte` paired with `Foo.svelte.ts`
    /// for shared runes logic — widely used across the Svelte UI
    /// component-library ecosystem). A plain `.svelte.ts` overlay would live at the exact
    /// virtual path as the user's runes module; with `rootDirs`
    /// cache-first, the overlay shadowed the runes module and
    /// consumers writing `import { useFoo } from './Foo.svelte.js'`
    /// lost the named exports.
    ///
    /// Consumer resolution:
    ///   - `import Foo from './Foo.svelte'` in our own emitted overlay
    ///     code: the emit pass rewrites the specifier to
    ///     `./Foo.svelte.svn.ts`, so it lands here directly.
    ///   - `import Foo from './Foo.svelte'` in USER-controlled files
    ///     (barrel re-exports, `.ts` modules, etc.) that we don't
    ///     touch: TS's `allowArbitraryExtensions` looks for
    ///     `Foo.d.svelte.ts` ambient — see `ambient_path` below,
    ///     which re-exports from this overlay.
    pub fn generated_path(&self, source: &Path) -> PathBuf {
        self.generated_path_with_lang(source, true)
    }

    /// Make `source` relative to the workspace for use as a cache-mirror
    /// suffix. A source OUTSIDE the workspace mirrors under
    /// [`EXTERNAL_DIR`] by its absolute path, root dropped:
    /// `/repo/packages/ui/src/X.svelte` →
    /// `__external/repo/packages/ui/src/X.svelte`. Two external files
    /// keep the layout they have on disk, so a relative import between
    /// them works in the mirror, and none can land on a mirror path of
    /// the workspace's own. (A Windows drive prefix `C:` becomes the
    /// component `C`.)
    fn relativize(&self, source: &Path) -> PathBuf {
        if let Ok(rel) = source.strip_prefix(&self.workspace) {
            return rel.to_path_buf();
        }
        let mut out = PathBuf::from(EXTERNAL_DIR);
        for c in source.components() {
            match c {
                std::path::Component::RootDir | std::path::Component::CurDir => {}
                std::path::Component::Prefix(prefix) => {
                    let drive = prefix.as_os_str().to_string_lossy();
                    out.push(drive.trim_start_matches(r"\\?\").trim_end_matches(':'));
                }
                other => out.push(other),
            }
        }
        out
    }

    /// The cache-mirror counterpart of `path` (a file or a directory):
    /// the same place under [`Self::svelte_dir`], with sources outside
    /// the workspace under [`EXTERNAL_DIR`] (see [`Self::relativize`]).
    pub fn mirror_path(&self, path: &Path) -> PathBuf {
        self.svelte_dir.join(self.relativize(path))
    }

    /// The source a mirror-relative path stands for: the inverse of
    /// [`Self::relativize`].
    fn derelativize(&self, rel: &Path) -> PathBuf {
        let Ok(external) = rel.strip_prefix(EXTERNAL_DIR) else {
            return self.workspace.join(rel);
        };
        #[cfg(windows)]
        {
            let mut parts = external.components();
            if let Some(drive) = parts.next() {
                let drive = drive.as_os_str().to_string_lossy();
                return Path::new(&format!("{drive}:\\")).join(parts.as_path());
            }
        }
        Path::new(std::path::MAIN_SEPARATOR_STR).join(external)
    }

    /// Like [`generated_path`] but lets the caller pick the overlay's
    /// extension based on the source's effective script language.
    /// `is_ts = true` → `.svelte.svn.ts`; `is_ts = false` → `.svelte.svn.js`.
    ///
    /// Mirroring upstream svelte-check's incremental.ts: the overlay
    /// extension is what tells tsgo whether to apply TS-strict
    /// inference (empty array → `never[]`, null literal → `null`) or
    /// JS-loose inference (both → `any` under `noImplicitAny: false`).
    /// On JS-Svelte sources the user's tsconfig usually carries
    /// `noImplicitAny: false`, and emitting a `.ts` overlay forces
    /// strict inference that the user never opted into.
    pub fn generated_path_with_lang(&self, source: &Path, is_ts: bool) -> PathBuf {
        let rel = self.relativize(source);
        let parent = rel.parent().unwrap_or_else(|| Path::new(""));
        let file_stem = rel
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown.svelte");
        let ext = if is_ts { "ts" } else { "js" };
        let renamed = format!("{file_stem}.svn.{ext}");
        self.svelte_dir.join(parent).join(renamed)
    }

    /// Mirror path for a Kit `.ts` source (route modules, hooks,
    /// params). `<workspace>/src/routes/+server.ts` →
    /// `<cache>/svelte/src/routes/+server.ts`. Same basename, same
    /// extension — tsgo loads this via the overlay tsconfig's
    /// `files` list, and the original source path is added to
    /// `exclude` so tsgo doesn't pick up BOTH the original (untyped
    /// handler destructures) and the overlay (with injected
    /// RequestEvent / Load types) and produce duplicate-declaration
    /// noise.
    pub fn kit_overlay_path(&self, source: &Path) -> PathBuf {
        let rel = self.relativize(source);
        self.svelte_dir.join(rel)
    }

    /// Cache mirror of the user's `.svelte-kit/types/` tree:
    /// `<root>/svelte-kit/types/`. Per-route `$types.d.ts` files are
    /// written here with their `'../(…/)src/routes/…/+page.js'`
    /// import chains rewritten to `'../(…/)svelte/src/routes/…/+page.js'`
    /// so the chain lands in our typed Kit-file copy under
    /// [`Self::svelte_dir`] instead of the user's untyped source.
    ///
    /// Wins over the real user-tree `.svelte-kit/types/` via the
    /// overlay tsconfig's `rootDirs` priority (this dir listed FIRST).
    /// Closes the implicit-any cascade at every `data: PageData`
    /// consumer site that would otherwise resolve through the user
    /// `+page.ts` and get widened to `any`.
    pub fn kit_types_mirror_dir(&self) -> PathBuf {
        self.root.join("svelte-kit").join("types")
    }

    /// Ambient-declaration path for a `.svelte` source, sibling to the
    /// overlay. `<workspace>/lib/Foo.svelte` →
    /// `<cache>/svelte/lib/Foo.d.svelte.ts`.
    ///
    /// The `.d.svelte.ts` shape is what TypeScript's
    /// `allowArbitraryExtensions` looks for when resolving
    /// `import './Foo.svelte'` as a non-standard extension. The file
    /// just re-exports from the real overlay
    /// (`export { default } from './Foo.svelte.svn.ts'; export *
    /// from './Foo.svelte.svn.ts';`) so user-controlled modules that
    /// reference `./Foo.svelte` pick up the overlay's types without
    /// our emit having to rewrite their specifiers.
    pub fn ambient_path(&self, source: &Path) -> PathBuf {
        let rel = self.relativize(source);
        let parent = rel.parent().unwrap_or_else(|| Path::new(""));
        let file_stem = rel
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown.svelte");
        // Strip the `.svelte` suffix then add `.d.svelte.ts`.
        let bare = file_stem.strip_suffix(".svelte").unwrap_or(file_stem);
        self.svelte_dir
            .join(parent)
            .join(format!("{bare}.d.svelte.ts"))
    }

    /// Reverse the [`generated_path`] / [`ambient_path`] mapping —
    /// given a path inside the cache, return the corresponding
    /// original `.svelte` source path (or `None` if the input doesn't
    /// match the cache layout).
    ///
    /// Used by the diagnostic-mapping pass to translate tsgo's output
    /// filenames back to user-facing source paths. Handles the current
    /// `.svelte.svn.ts` / `.svelte.svn.js` overlay forms and the
    /// `.d.svelte.ts` ambient; all other cache files (Kit mirrors) reverse
    /// to the same basename.
    pub fn original_from_generated(&self, generated: &Path) -> Option<PathBuf> {
        let rel = generated.strip_prefix(&self.svelte_dir).ok()?;
        let parent = rel.parent().unwrap_or_else(|| Path::new(""));
        let file = rel.file_name().and_then(|s| s.to_str())?;
        let original_name = if let Some(stem) = file.strip_suffix(".svelte.svn.ts") {
            format!("{stem}.svelte")
        } else if let Some(stem) = file.strip_suffix(".svelte.svn.js") {
            // JS-overlay form (emitted when the source has no
            // `<script lang="ts">`). Same reverse map as the TS form —
            // the source basename is the prefix before `.svelte.svn.js`.
            format!("{stem}.svelte")
        } else if let Some(stem) = file.strip_suffix(".d.svelte.ts") {
            format!("{stem}.svelte")
        } else {
            // Kit mirror files (`+page.ts`, `hooks.server.ts`,
            // `src/params/foo.ts`) live at the same basename in cache
            // as in source — see `kit_overlay_path`. The inverse is
            // identity: no extension rewrite.
            file.to_string()
        };
        Some(self.derelativize(parent).join(original_name))
    }

    /// Reverse the [`Self::kit_types_mirror_dir`] mapping — given a
    /// path inside the cache's kit-types mirror, return the user's
    /// real `.svelte-kit/types/...` path (or `None` if the input isn't
    /// a mirror path).
    ///
    /// The mirror (see [`crate::kit_types_mirror`]) is a byte-level
    /// copy of the user's `.svelte-kit/types/` tree with import chains
    /// redirected into the cache; diagnostics tsgo attributes to a
    /// mirror file (only possible under `skipLibCheck: false`) belong
    /// to the user-tree original — upstream svelte-check reports them
    /// there because its program loads the user tree directly. The
    /// rewrite never adds or removes lines, so positions carry over.
    pub fn original_from_kit_types_mirror(&self, generated: &Path) -> Option<PathBuf> {
        let rel = generated.strip_prefix(self.kit_types_mirror_dir()).ok()?;
        Some(self.workspace.join(".svelte-kit").join("types").join(rel))
    }
}

/// Mirror subdirectory, under [`CacheLayout::svelte_dir`], for sources
/// outside the workspace: components a workspace file imports from
/// another package of a monorepo.
pub const EXTERNAL_DIR: &str = "__external";

/// Basename of the version-stamp file written at the cache root.
const VERSION_STAMP_FILE: &str = "version";

/// The stamp content the running binary expects: crate version plus
/// the overlay-emit schema counter. Either changing means every
/// cached overlay (and the `.tsbuildinfo` tsgo built against them)
/// may describe emit shapes this binary no longer produces.
fn expected_version_stamp() -> String {
    format!(
        "svelte-check-native {} emit-schema {}\n",
        env!("CARGO_PKG_VERSION"),
        svn_emit::EMIT_SCHEMA_VERSION
    )
}

/// Validate the cache root's version stamp, wiping the whole root on
/// mismatch before it is used.
///
/// Upstream svelte-check versions its incremental manifest
/// (`MANIFEST_VERSION` in `incremental.ts`) and discards state written
/// by another version; without an equivalent, a binary upgrade that
/// changes emit shape leaves a stale `.tsbuildinfo` (and stale
/// overlays / kit-types mirror) from the previous version in place —
/// tsgo then trusts build info describing files the new binary would
/// emit differently. Cost per run is one small file read; the wipe
/// only triggers across binary/emit-schema changes.
///
/// Handles all three states:
/// - fresh root (doesn't exist) → create + stamp;
/// - stamped with the current version → no-op;
/// - missing or mismatching stamp (older binary, or a future binary's
///   format) → `remove_dir_all` the root, recreate, stamp.
pub fn ensure_version_stamp(root: &Path) -> std::io::Result<()> {
    let stamp_path = root.join(VERSION_STAMP_FILE);
    let expected = expected_version_stamp();
    match std::fs::read_to_string(&stamp_path) {
        Ok(existing) if existing == expected => return Ok(()),
        _ if !root.exists() => {}
        _ => {
            // Stale, unreadable, or absent stamp on an existing root:
            // the contents were written by some other binary. Wipe.
            std::fs::remove_dir_all(root)?;
        }
    }
    std::fs::create_dir_all(root)?;
    std::fs::write(&stamp_path, expected)?;
    Ok(())
}

/// Write a file only if `contents` differs from what's currently on disk.
///
/// Returns `Ok(true)` if a write happened, `Ok(false)` if the file was
/// already up to date.
pub fn write_if_changed(path: &Path, contents: &str) -> std::io::Result<bool> {
    if let Ok(existing) = std::fs::read_to_string(path) {
        if existing == contents {
            return Ok(false);
        }
    }
    write_creating_dirs(path, contents)?;
    Ok(true)
}

/// Write `contents` to `path` without looking at what is there: for a
/// cache known to be empty, where the read [`write_if_changed`] starts
/// with can only fail.
pub fn write_new(path: &Path, contents: &str) -> std::io::Result<()> {
    write_creating_dirs(path, contents)
}

/// Write the file, creating its directory only when the write finds it
/// missing: most files land in a directory an earlier one created, and
/// asking for it to be created first costs a walk up its ancestors for
/// every file.
fn write_creating_dirs(path: &Path, contents: &str) -> std::io::Result<()> {
    match std::fs::write(path, contents) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, contents)
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn layout_paths_are_under_workspace_when_no_node_modules() {
        // `/projects/foo` doesn't exist on disk, so `node_modules.is_dir()`
        // returns false and the fallback `.svelte-check` root kicks in.
        let layout = CacheLayout::for_workspace("/projects/foo");
        assert_eq!(layout.root, Path::new("/projects/foo/.svelte-check"));
        assert_eq!(
            layout.svelte_dir,
            Path::new("/projects/foo/.svelte-check/svelte")
        );
        assert_eq!(
            layout.overlay_tsconfig,
            Path::new("/projects/foo/.svelte-check/tsconfig.json")
        );
        assert_eq!(
            layout.tsbuildinfo,
            Path::new("/projects/foo/.svelte-check/tsbuildinfo.json")
        );
        assert_eq!(
            layout.svelte_shims,
            Path::new("/projects/foo/.svelte-check/svelte-shims.d.ts")
        );
    }

    #[test]
    fn layout_picks_node_modules_cache_when_present() {
        let tmp = tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("node_modules")).unwrap();
        let layout = CacheLayout::for_workspace(tmp.path().to_path_buf());
        let expected_root = tmp
            .path()
            .join("node_modules")
            .join(".cache")
            .join("svelte-check-native");
        assert_eq!(layout.root, expected_root);
        assert_eq!(layout.svelte_dir, expected_root.join("svelte"));
        assert_eq!(layout.overlay_tsconfig, expected_root.join("tsconfig.json"));
    }

    #[test]
    fn layout_falls_back_to_dot_svelte_check_when_no_node_modules() {
        let tmp = tempdir().unwrap();
        // No node_modules created.
        let layout = CacheLayout::for_workspace(tmp.path().to_path_buf());
        assert_eq!(layout.root, tmp.path().join(".svelte-check"));
    }

    #[test]
    fn generated_path_mirrors_source_basename_under_overlay_svelte_dir() {
        let layout = CacheLayout::for_workspace("/p");
        let gen_path = layout.generated_path(Path::new("/p/src/Foo.svelte"));
        assert_eq!(
            gen_path,
            Path::new("/p/.svelte-check/svelte/src/Foo.svelte.svn.ts")
        );
    }

    #[test]
    fn generated_path_for_workspace_root_file() {
        let layout = CacheLayout::for_workspace("/p");
        let gen_path = layout.generated_path(Path::new("/p/Index.svelte"));
        assert_eq!(
            gen_path,
            Path::new("/p/.svelte-check/svelte/Index.svelte.svn.ts")
        );
    }

    #[test]
    fn generated_path_with_lang_emits_js_extension_for_js_sources() {
        let layout = CacheLayout::for_workspace("/p");
        let gen_ts = layout.generated_path_with_lang(Path::new("/p/src/Foo.svelte"), true);
        assert_eq!(
            gen_ts,
            Path::new("/p/.svelte-check/svelte/src/Foo.svelte.svn.ts")
        );
        let gen_js = layout.generated_path_with_lang(Path::new("/p/src/Foo.svelte"), false);
        assert_eq!(
            gen_js,
            Path::new("/p/.svelte-check/svelte/src/Foo.svelte.svn.js")
        );
    }

    #[test]
    fn original_from_generated_inverts_js_overlay_path() {
        let layout = CacheLayout::for_workspace("/p");
        let gen_js = layout.generated_path_with_lang(Path::new("/p/src/Foo.svelte"), false);
        let back = layout.original_from_generated(&gen_js).unwrap();
        assert_eq!(back, Path::new("/p/src/Foo.svelte"));
    }

    #[test]
    fn original_from_generated_inverts_generated_path() {
        let layout = CacheLayout::for_workspace("/p");
        let gen_path = layout.generated_path(Path::new("/p/src/Foo.svelte"));
        let back = layout.original_from_generated(&gen_path).unwrap();
        assert_eq!(back, Path::new("/p/src/Foo.svelte"));
    }

    #[test]
    fn original_from_generated_tolerates_legacy_dts_form() {
        let layout = CacheLayout::for_workspace("/p");
        // Legacy `.d.svelte.ts` shape — emit no longer writes these,
        // but the inverse mapping still recognizes them so a stale
        // cache from an older binary is handled gracefully.
        let dts = Path::new("/p/.svelte-check/svelte/src/Foo.d.svelte.ts");
        let back = layout.original_from_generated(dts).unwrap();
        assert_eq!(back, Path::new("/p/src/Foo.svelte"));
    }

    #[test]
    fn original_from_generated_inverts_kit_overlay_path() {
        let layout = CacheLayout::for_workspace("/p");
        let kit = Path::new("/p/.svelte-check/svelte/src/routes/+page.ts");
        let back = layout.original_from_generated(kit).unwrap();
        assert_eq!(back, Path::new("/p/src/routes/+page.ts"));
    }

    #[test]
    fn original_from_generated_preserves_kit_hooks_extension() {
        let layout = CacheLayout::for_workspace("/p");
        let kit = Path::new("/p/.svelte-check/svelte/src/hooks.server.ts");
        let back = layout.original_from_generated(kit).unwrap();
        assert_eq!(back, Path::new("/p/src/hooks.server.ts"));
    }

    #[cfg(unix)]
    #[test]
    fn sources_outside_the_workspace_mirror_under_the_external_dir() {
        let layout = CacheLayout::for_workspace("/repo/apps/web");
        let source = Path::new("/repo/packages/ui/src/LinkList.svelte");
        let gen_path = layout.generated_path(source);
        assert_eq!(
            gen_path,
            Path::new(
                "/repo/apps/web/.svelte-check/svelte/__external/repo/packages/ui/src/LinkList.svelte.svn.ts"
            )
        );
        assert_eq!(
            layout.ambient_path(source),
            Path::new(
                "/repo/apps/web/.svelte-check/svelte/__external/repo/packages/ui/src/LinkList.d.svelte.ts"
            )
        );
        assert_eq!(
            layout.mirror_path(Path::new("/repo/packages/ui")),
            Path::new("/repo/apps/web/.svelte-check/svelte/__external/repo/packages/ui")
        );
        assert_eq!(
            layout.original_from_generated(&gen_path).as_deref(),
            Some(source)
        );
    }

    #[test]
    fn original_from_generated_returns_none_for_non_cache_paths() {
        let layout = CacheLayout::for_workspace("/p");
        let outside = Path::new("/p/src/Foo.svelte");
        assert!(layout.original_from_generated(outside).is_none());
    }

    #[test]
    fn kit_types_mirror_reverses_to_user_svelte_kit_tree() {
        // Diagnostics tsgo attributes to the kit-types MIRROR copies
        // (`<cache>/svelte-kit/types/**/*.d.ts`, written by
        // `kit_types_mirror::sync_mirror`) must be re-attributed to the
        // user's real `.svelte-kit/types/...` path — that's where
        // upstream svelte-check reports them (its program loads the
        // user tree directly; only we redirect through a cache mirror).
        let layout = CacheLayout::for_workspace("/p");
        let mirror = layout
            .kit_types_mirror_dir()
            .join("src/routes/foo/$types.d.ts");
        assert_eq!(
            layout.original_from_kit_types_mirror(&mirror),
            Some(PathBuf::from(
                "/p/.svelte-kit/types/src/routes/foo/$types.d.ts"
            ))
        );
    }

    #[test]
    fn kit_types_mirror_reverse_rejects_non_mirror_paths() {
        let layout = CacheLayout::for_workspace("/p");
        // A regular overlay path is NOT a mirror path.
        assert!(
            layout
                .original_from_kit_types_mirror(Path::new(
                    "/p/.svelte-check/svelte/src/Foo.svelte.svn.ts"
                ))
                .is_none()
        );
        // Neither is the user's real .svelte-kit tree.
        assert!(
            layout
                .original_from_kit_types_mirror(Path::new(
                    "/p/.svelte-kit/types/src/routes/$types.d.ts"
                ))
                .is_none()
        );
    }

    #[test]
    fn write_if_changed_creates_parent_dirs() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("a/b/c/file.txt");
        let wrote = write_if_changed(&path, "hello").unwrap();
        assert!(wrote);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello");
    }

    #[test]
    fn write_if_changed_skips_when_content_unchanged() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("file.txt");
        write_if_changed(&path, "v1").unwrap();
        let wrote_again = write_if_changed(&path, "v1").unwrap();
        assert!(!wrote_again);
    }

    #[test]
    fn write_if_changed_writes_when_content_changes() {
        let tmp = tempdir().unwrap();
        let path = tmp.path().join("file.txt");
        write_if_changed(&path, "v1").unwrap();
        let wrote_again = write_if_changed(&path, "v2").unwrap();
        assert!(wrote_again);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "v2");
    }

    #[test]
    fn version_stamp_creates_fresh_root() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("cache");
        ensure_version_stamp(&root).unwrap();
        let stamp = std::fs::read_to_string(root.join(VERSION_STAMP_FILE)).unwrap();
        assert_eq!(stamp, expected_version_stamp());
    }

    #[test]
    fn version_stamp_match_preserves_cache_contents() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("cache");
        ensure_version_stamp(&root).unwrap();
        let overlay = root.join("svelte").join("Foo.svelte.svn.ts");
        std::fs::create_dir_all(overlay.parent().unwrap()).unwrap();
        std::fs::write(&overlay, "cached").unwrap();
        ensure_version_stamp(&root).unwrap();
        assert!(
            overlay.exists(),
            "a matching stamp must not wipe cached overlays"
        );
    }

    #[test]
    fn version_stamp_mismatch_wipes_root() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("cache");
        std::fs::create_dir_all(root.join("svelte")).unwrap();
        std::fs::write(
            root.join(VERSION_STAMP_FILE),
            "svelte-check-native 0.0.1 emit-schema 0\n",
        )
        .unwrap();
        let stale = root.join("tsbuildinfo.json");
        std::fs::write(&stale, "{}").unwrap();
        ensure_version_stamp(&root).unwrap();
        assert!(!stale.exists(), "a stale stamp must wipe the whole root");
        assert_eq!(
            std::fs::read_to_string(root.join(VERSION_STAMP_FILE)).unwrap(),
            expected_version_stamp()
        );
    }

    #[test]
    fn version_stamp_missing_on_existing_root_wipes() {
        // A root written by a pre-stamp binary has contents but no
        // stamp file — same stale-state treatment.
        let tmp = tempdir().unwrap();
        let root = tmp.path().join("cache");
        std::fs::create_dir_all(&root).unwrap();
        let stale = root.join("tsbuildinfo.json");
        std::fs::write(&stale, "{}").unwrap();
        ensure_version_stamp(&root).unwrap();
        assert!(!stale.exists());
        assert!(root.join(VERSION_STAMP_FILE).exists());
    }
}
