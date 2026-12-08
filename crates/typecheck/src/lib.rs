//! tsgo integration + tsconfig overlay.
//!
//! ### Pipeline
//!
//! 1. The CLI hands us a list of `.svelte` source files plus the matching
//!    emitted TypeScript (one string per source).
//! 2. We write each generated `.svelte.ts` into the cache directory using
//!    [`cache::write_if_changed`] (so unchanged files don't perturb tsgo's
//!    incremental build info).
//! 3. We write a `.d.svelte.ts` re-export stub for each component so
//!    `import Foo from './Foo.svelte'` resolves at the type level.
//! 4. We generate an overlay tsconfig that extends the user's tsconfig
//!    and lists every generated file via `files`, plus the tsgo-mandatory
//!    `allowArbitraryExtensions: true` and `noEmit: true`.
//! 5. We spawn tsgo with `--project <overlay>.json --pretty true
//!    --noErrorTruncation`, capture combined stdout+stderr, and parse with
//!    [`output::parse`].
//! 6. We map diagnostics back to original `.svelte` paths via the cache
//!    layout, translating overlay positions to source positions through
//!    the per-file line/token maps the emitter produces (see
//!    [`position`] and `map_diagnostic`) — not a fixed offset.

#![cfg_attr(test, allow(clippy::expect_used, clippy::unwrap_used))]

pub mod cache;
pub mod discovery;
mod filters;
pub mod kit_types_mirror;
pub mod output;
pub mod overlay;
mod package_imports;
mod path_utils;
mod position;
mod replay;
pub mod runner;
mod template_nodes;
pub use template_nodes::pug_template_content;
pub mod ts7;
pub mod ts_version;
mod types;
mod upstream_overlay;

use std::path::{Path, PathBuf};

use rayon::prelude::*;

pub use cache::{CacheLayout, write_if_changed};
pub use discovery::{DiscoveryError, Engine, TsgoBinary, discover, discover_engine};
pub use filters::workspace_svelte_major;
pub use output::{RawDiagnostic, Severity, parse as parse_output};
pub use runner::{RunError, run as run_tsgo};
pub use types::{
    CheckDiagnostic, CheckError, CheckInput, CheckOutput, DiagnosticCode, DiagnosticSource,
    IGNORE_END_MARKER, IGNORE_START_MARKER, InputKind, LazyText, MapData,
};

/// Svelte type shims — single source of truth for everything we ship
/// into the cache. Structure:
///
/// - Always-shipped core: rune ambients (`$state`, `$derived`, …),
///   emit helpers (`__svn_store_get`, `__svn_type_ref`), the
///   `svelteHTML` / `svelte-jsx` intersection shapes, asset-module
///   ambients (`*.svg` / `*.css` / …).
/// - `@@FALLBACK_BEGIN@@` … `@@FALLBACK_END@@` block: stand-in
///   `declare module 'svelte/*'` declarations for environments
///   without a real `svelte` install. Stripped before writing to the
///   cache when a real `svelte` IS reachable — otherwise the fallback
///   would shadow the richer real types (`HTMLAnchorAttributes` from
///   `svelte/elements` etc.) and fire false-positive TS2305 errors.
const SVELTE_SHIMS: &str = include_str!("svelte_shims_core.d.ts");

const FALLBACK_BEGIN: &str = "// @@FALLBACK_BEGIN@@";
const FALLBACK_END: &str = "// @@FALLBACK_END@@";
const STATE_AMBIENTS_BEGIN: &str = "// @@STATE_AMBIENTS_BEGIN@@";
const STATE_AMBIENTS_END: &str = "// @@STATE_AMBIENTS_END@@";
const SVELTE_HTML_BEGIN: &str = "// @@SVELTE_HTML_BEGIN@@";
const SVELTE_HTML_END: &str = "// @@SVELTE_HTML_END@@";

/// Marker pair used by emit to wrap emit-synthesised scaffolding
/// bytes that should never produce user-visible diagnostics. Mirrors
/// upstream svelte2tsx's `/*Ωignore_startΩ*/…/*Ωignore_endΩ*/` pair
/// (see `language-tools/packages/language-server/src/plugins/
/// typescript/features/utils.ts:86-109`) but uses an ASCII-only
/// spelling so byte-offset arithmetic stays simple.
///
/// The filter lives in [`map_diagnostic`]: when a diagnostic's
/// overlay byte offset falls between a `IGNORE_START_MARKER` and
/// the next matching `IGNORE_END_MARKER`, the diagnostic is
/// dropped. Lets emit mark regions like component-instantiation
/// scaffolding (`$$bindings = '...'` trail, intermediate helper
/// locals) as "this is our code, not the user's — don't surface
/// errors here".
/// Return the shim text with the fallback `declare module 'svelte/*'`
/// block AND our rune ambient declarations stripped when
/// `keep_fallback` is false (i.e. real svelte is installed). Line
/// count is preserved — stripped ranges are replaced with blank lines
/// so diagnostic positions in the shim stay stable.
///
/// Why strip the runes: Svelte 5 declares them itself, and keeping both
/// turns each into a two-overload set — a mismatch then reports TS2769
/// "No overload matches this call" instead of the direct assignability
/// diagnostic upstream reports.
///
/// The vendored `svelteHTML` namespace is stripped separately, when
/// `keep_svelte_html` is false: the installed svelte's own
/// `svelte-html.d.ts` (see [`svelte_html_types`]) declares it instead.
fn resolve_shim_text(keep_fallback: bool, keep_svelte_html: bool) -> String {
    let mut out = SVELTE_SHIMS.to_string();
    if !keep_fallback {
        out = strip_range_blanking(&out, FALLBACK_BEGIN, FALLBACK_END);
        out = strip_range_blanking(&out, STATE_AMBIENTS_BEGIN, STATE_AMBIENTS_END);
    }
    if !keep_svelte_html {
        out = strip_range_blanking(&out, SVELTE_HTML_BEGIN, SVELTE_HTML_END);
    }
    out
}

/// Replace the text between `begin` and `end` markers (inclusive)
/// with blank lines, preserving line count so diagnostic positions in
/// the shim stay stable.
fn strip_range_blanking(text: &str, begin_marker: &str, end_marker: &str) -> String {
    let Some(begin) = text.find(begin_marker) else {
        return text.to_string();
    };
    let Some(end_offset) = text[begin..].find(end_marker) else {
        return text.to_string();
    };
    let end = begin + end_offset + end_marker.len();
    let stripped = &text[begin..end];
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..begin]);
    for _ in 0..stripped.bytes().filter(|&b| b == b'\n').count() {
        out.push('\n');
    }
    out.push_str(&text[end..]);
    out
}

/// Walk up from `workspace` looking for `node_modules/svelte/package.json`.
/// Returns `true` iff the user has the real `svelte` package installed
/// somewhere in the resolution chain.
pub(crate) fn has_real_svelte(workspace: &Path) -> bool {
    svn_core::walk_up_dirs(workspace, |dir| {
        dir.join(svn_core::NODE_MODULES_DIR)
            .join("svelte")
            .join("package.json")
            .is_file()
            .then_some(())
    })
    .is_some()
}

/// The installed svelte's `svelte-html.d.ts`, which declares the
/// `svelteHTML` namespace element emit type-checks against. svelte-check
/// loads it in place of svelte2tsx's `svelte-jsx-v4.d.ts` whenever the
/// package ships one, so elements are typed from `svelte/elements` —
/// `<svelte:boundary>`, and any `SvelteHTMLElements` augmentation the
/// user declares, included. The file is deliberately left out of the
/// package's `exports` map, so it is found on disk, not resolved.
///
/// The path is the real one, symlinks resolved, as `require.resolve`
/// returns it. Under pnpm `node_modules/svelte` is a symlink, and the
/// compiler resolves `svelte/elements` to the real file: listing this
/// one by its symlinked path would load a second copy of
/// `elements.d.ts` beside it, and a user augmentation of
/// `SvelteHTMLElements` would reach only the copy elements aren't
/// typed from.
pub(crate) fn svelte_html_types(workspace: &Path) -> Option<PathBuf> {
    svn_core::walk_up_dirs(workspace, |dir| {
        let svelte = dir.join(svn_core::NODE_MODULES_DIR).join("svelte");
        svelte.join("package.json").is_file().then_some(svelte)
    })
    .and_then(|svelte| dunce::canonicalize(svelte.join("svelte-html.d.ts")).ok())
}

pub use svn_emit::{LineMapEntry, TokenMapEntry};

/// Walk `svelte_dir` and delete every regular file not present in
/// `written_paths`. Used as the cache GC step after the per-input
/// write loop in [`check`]. Errors during traversal or deletion are
/// swallowed — a stale orphan is recoverable next run, and we
/// shouldn't fail a type-check over a transient filesystem issue
/// (Windows file locks, antivirus, NFS lag).
fn gc_orphaned_overlays(svelte_dir: &Path, written_paths: &std::collections::HashSet<PathBuf>) {
    if !svelte_dir.is_dir() {
        return;
    }
    for entry in walkdir::WalkDir::new(svelte_dir)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
    {
        let path = entry.path();
        if !written_paths.contains(path) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Run the full type-check pipeline.
///
/// `workspace` is the user's project root; `user_tsconfig` is the absolute
/// path to their `tsconfig.json` (or `jsconfig.json`); `inputs` is the list
/// of files-to-check with their generated TS.
///
/// Consumes `inputs` so each `generated_ts` string drops as soon as it has
/// been written to the cache — the bridge phase that runs after this call
/// can hold ~100 MB of bun heaps; we don't also want to keep a duplicate
/// of every overlay TS in our own RSS waiting to be GC'd at end-of-fn.
/// The diagnostic mapper reloads overlay text lazily from the cache for
/// the (typically few) files that actually receive diagnostics; only
/// overlays whose on-disk copy diverges from emit space stay in memory
/// (see [`emit_space_overlay_text`]).
///
/// Callers that produce inputs inside their own parallel pipeline
/// should prefer the split-phase [`CheckSession`] API — this one-shot
/// form still requires the whole overlay corpus to be in memory at
/// the call boundary.
///
/// Returns mapped diagnostics + the count of files in tsgo's program
/// (used for the COMPLETED line's `<N> FILES` denominator so it
/// matches upstream svelte-check's number — upstream prints the
/// LanguageService program count, not just the `.svelte` walker
/// count). On success with no problems the diagnostics vec is empty.
static INCREMENTAL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `--incremental`: let tsgo keep a build-info cache between runs. Off by
/// default, as upstream runs it; tsgo's incremental mode can also miss
/// edits to a `types` declaration file and report the previous result.
pub fn set_incremental(on: bool) {
    INCREMENTAL.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn incremental() -> bool {
    INCREMENTAL.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the previous run's type check of `workspace` still stands:
/// nothing the compiler reads has changed since. Judged against the
/// overlay that run left in the cache, so it holds only for a caller
/// that knows a fresh overlay would be the same (none of the sources the
/// overlay is generated from has changed).
pub fn type_check_is_current(
    workspace: &Path,
    user_tsconfig: &Path,
    include_suggestions: bool,
) -> bool {
    replay::is_current(
        &CacheLayout::for_workspace(workspace),
        user_tsconfig,
        include_suggestions,
    )
}

pub fn check(
    workspace: &Path,
    user_tsconfig: &Path,
    inputs: Vec<CheckInput>,
    extended_diagnostics: bool,
    include_suggestions: bool,
) -> Result<CheckOutput, CheckError> {
    let session = CheckSession::new(workspace)?;
    // Step 1: the per-input write fan-out. The work per input is 5-6
    // blocking filesystem ops (read-compare writes, sibling remove,
    // ambient stats) plus pure compute, with no shared mutable state —
    // fan it out over rayon so tsgo isn't gated on a serial pass over
    // the whole corpus. The indexed collect preserves input order, so
    // every order-sensitive consumer (`generated_paths` → overlay
    // tsconfig `files`, `kit_overlay_sources` → `exclude`) sees the
    // same sequence a serial loop would produce. On error, one of the
    // failures is propagated — same exit path as a serial `?`.
    let prepared: Vec<PreparedInput> = inputs
        .into_par_iter()
        .map(|input| session.prepare(input))
        .collect::<Result<Vec<PreparedInput>, CheckError>>()?;
    session.finish(
        prepared,
        user_tsconfig,
        extended_diagnostics,
        include_suggestions,
    )
}

/// Per-input product of [`CheckSession::prepare`] — the overlay (and
/// ambient sidecar) already written to the cache plus the mapping
/// data the diagnostic mapper needs. Folded into the corpus-level
/// collections by [`CheckSession::finish`] in input order.
#[derive(Debug)]
pub struct PreparedInput {
    gen_path: PathBuf,
    map_data: MapData,
    /// Ambient sidecar written for this input (Svelte kinds
    /// without a user-owned ambient) — joins `written_paths`.
    ambient_path: Option<PathBuf>,
    /// Original source of a mirror-overlay kind — joins the
    /// overlay tsconfig's `exclude` via `kit_overlay_sources`.
    kit_overlay_source: Option<PathBuf>,
    /// Whether `gen_path` is listed in the overlay tsconfig's
    /// `files` array.
    list_in_files: bool,
    /// A JS overlay of an in-scope component: listed in `files` only
    /// when the project allows JavaScript (see `overlay::build`).
    js_in_scope: bool,
}

/// Split-phase variant of [`check`] for callers that produce inputs
/// inside their own parallel pipeline.
///
/// [`check`] takes the whole corpus of [`CheckInput`]s at once, which
/// forces the caller to hold every generated overlay string in memory
/// simultaneously before the write fan-out starts draining them — on
/// a 1000-file workspace that's the full emitted-TS corpus (2-4x the
/// source bytes) resident across the phase barrier. With a session
/// the caller invokes [`CheckSession::prepare`] right where each
/// input is emitted (e.g. inside its own rayon fan-out task), so each
/// overlay string is written to the cache and dropped within the task
/// that created it; peak RSS holds a thread-count's worth of overlay
/// text instead of the corpus. [`CheckSession::finish`] then runs the
/// corpus-level steps (cache GC, kit mirror join, overlay tsconfig,
/// tsgo spawn, diagnostic mapping).
///
/// Constructing the session performs the cache-global setup up front
/// (cache dir creation, type-shim write) and starts the
/// `.svelte-kit/types/` mirror sync in the background so it overlaps
/// the caller's emit pipeline.
pub struct CheckSession {
    layout: CacheLayout,
    /// Background `.svelte-kit/types/` mirror sync (Step 1b). It
    /// depends only on the layout — it reads the USER's
    /// `.svelte-kit/types/` tree and writes the cache's
    /// `svelte-kit/types/` mirror, both disjoint from everything the
    /// Step-1 overlay fan-out touches (`svelte/` subtree) — so it can
    /// overlap the whole emit + overlay-write phase instead of adding
    /// its serial walk (tens of milliseconds on large Kit route
    /// trees) to the pre-tsgo critical path. Joined in [`Self::finish`]
    /// right before the overlay tsconfig build consumes the result.
    kit_types_mirror_task: std::thread::JoinHandle<std::io::Result<Option<PathBuf>>>,
    /// Extra `paths` entries for the overlay tsconfig; see
    /// [`Self::set_path_aliases`].
    path_aliases: Vec<(String, PathBuf)>,
    /// Stub files [`Self::add_module_stubs`] wrote, kept by the cache GC.
    stub_paths: Vec<PathBuf>,
    /// Extra `rootDirs` entries the stubs need; see
    /// [`Self::add_module_stubs`].
    stub_root_dirs: Vec<PathBuf>,
    /// TSGO-ENHANCEMENT: directories outside the workspace holding
    /// components that get overlays; see [`Self::set_external_roots`].
    external_roots: Vec<PathBuf>,
    /// TSGO-ENHANCEMENT: whether the copies of SvelteKit's generated
    /// `$types.d.ts` take the place of the originals; see
    /// [`Self::set_typed_route_data`].
    typed_route_data: bool,
    /// TSGO-ENHANCEMENT: specifiers rewritten in the overlays of
    /// components outside the workspace; see
    /// [`Self::set_external_import_rewrites`].
    external_import_rewrites:
        std::sync::OnceLock<std::collections::HashMap<PathBuf, Vec<(String, String)>>>,
    /// TSGO-ENHANCEMENT: the `package.json` copies
    /// [`Self::link_external_packages`] wrote, kept by the cache GC.
    external_package_files: std::sync::OnceLock<Vec<PathBuf>>,
    /// Whether the project accepts JavaScript; see
    /// [`Self::set_allow_js`].
    allow_js: bool,
    /// The cache held no overlays when the session began, so each one
    /// is written without first reading what is there.
    fresh: bool,
    /// The cache files of the inputs prepared so far, being written.
    writes: OverlayWrites,
}

/// Writes of the inputs' cache files, done by a few threads of their
/// own while the caller goes on. Creating thousands of files takes the
/// filesystem longer than generating their text takes the CPU, and
/// nothing reads them before the compiler starts: [`OverlayWrites::finish`]
/// waits for the last one right before that.
struct OverlayWrites {
    /// `None` when no thread could be started: files are then written
    /// as they are queued.
    queue: Option<std::sync::mpsc::Sender<(PathBuf, String)>>,
    workers: Vec<std::thread::JoinHandle<std::io::Result<()>>>,
    fresh: bool,
}

impl OverlayWrites {
    fn start(fresh: bool) -> Self {
        let (queue, queued) = std::sync::mpsc::channel::<(PathBuf, String)>();
        let queued = std::sync::Arc::new(std::sync::Mutex::new(queued));
        let count = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(2, 4));
        let workers: Vec<_> = (0..count)
            .filter_map(|_| {
                let queued = std::sync::Arc::clone(&queued);
                std::thread::Builder::new()
                    .name("svn-overlay-write".into())
                    .spawn(move || {
                        // The first failure is the one reported; the rest
                        // of the queue is still drained.
                        let mut outcome = Ok(());
                        loop {
                            let next = match queued.lock() {
                                Ok(queued) => queued.recv(),
                                Err(_) => break,
                            };
                            let Ok((path, text)) = next else { break };
                            let written = Self::write(fresh, &path, &text);
                            if outcome.is_ok() {
                                outcome = written;
                            }
                        }
                        outcome
                    })
                    .ok()
            })
            .collect();
        Self {
            queue: (!workers.is_empty()).then_some(queue),
            workers,
            fresh,
        }
    }

    /// Unconditionally into a cache that began empty, and only when the
    /// text differs otherwise, so an unchanged file keeps its
    /// modification time.
    fn write(fresh: bool, path: &Path, text: &str) -> std::io::Result<()> {
        if fresh {
            cache::write_new(path, text)
        } else {
            write_if_changed(path, text).map(|_| ())
        }
    }

    /// Hand a file over to be written.
    fn add(&self, path: PathBuf, text: String) -> std::io::Result<()> {
        match &self.queue {
            Some(queue) => match queue.send((path, text)) {
                Ok(()) => Ok(()),
                // Every worker is gone: write it here.
                Err(std::sync::mpsc::SendError((path, text))) => {
                    Self::write(self.fresh, &path, &text)
                }
            },
            None => Self::write(self.fresh, &path, &text),
        }
    }

    /// Wait until every file handed over is on disk; the first write
    /// that failed is the error.
    fn finish(self) -> std::io::Result<()> {
        drop(self.queue);
        let mut outcome = Ok(());
        for worker in self.workers {
            match worker.join() {
                Ok(written) => {
                    if outcome.is_ok() {
                        outcome = written;
                    }
                }
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        outcome
    }
}

/// TSGO-ENHANCEMENT: a declaration standing in for a module that does
/// not exist, so the compiler resolves the import to it instead of a
/// `declare module` wildcard. The text comes from the caller.
pub enum ModuleStub {
    /// A missing `.svelte` file named by a relative specifier: written
    /// where that component's generated declaration would be, which the
    /// overlay's `rootDirs` already reaches from every importer.
    SvelteFile { source: PathBuf, text: String },
    /// An aliased or bare specifier: written under the cache and mapped
    /// with an exact-match `paths` entry, which takes precedence over
    /// wildcard patterns.
    Specifier { specifier: String, text: String },
}

impl CheckSession {
    /// Set up the cache and start the background kit-types mirror
    /// sync. See the struct docs for the phase layout.
    pub fn new(workspace: &Path) -> Result<Self, CheckError> {
        let layout = CacheLayout::for_workspace(workspace);

        // Version-stamp gate BEFORE anything touches the root (the kit
        // mirror task below writes under it): a cache written by a
        // different binary version or emit schema is wiped wholesale,
        // discarding overlays and .tsbuildinfo that describe emit
        // shapes this binary no longer produces. Mirrors upstream's
        // MANIFEST_VERSION invalidation.
        cache::ensure_version_stamp(&layout.root)?;

        let kit_types_mirror_task = {
            let layout = layout.clone();
            std::thread::spawn(move || kit_types_mirror::sync_mirror(&layout))
        };

        let fresh = !layout.svelte_dir.exists();
        std::fs::create_dir_all(&layout.svelte_dir)?;

        // Ship the svelte type shims into the cache. Core (runes + helper
        // types + shim-wide ambients) is always written. The fallback
        // `declare module 'svelte/*'` block — marked in-source with
        // @@FALLBACK_BEGIN@@ / @@FALLBACK_END@@ — is stripped when a real
        // svelte install is reachable; otherwise its minimal declarations
        // would shadow the richer real types (e.g. svelte/elements
        // re-exports HTMLAnchorAttributes, HTMLInputAttributes, ClassValue
        // from clsx, etc., none of which the fallback enumerates).
        let shim_text = resolve_shim_text(
            /* keep_fallback */ !has_real_svelte(workspace),
            /* keep_svelte_html */ svelte_html_types(workspace).is_none(),
        );
        write_if_changed(&layout.svelte_shims, &shim_text)?;

        Ok(Self {
            layout,
            kit_types_mirror_task,
            path_aliases: Vec::new(),
            stub_paths: Vec::new(),
            stub_root_dirs: Vec::new(),
            external_roots: Vec::new(),
            typed_route_data: true,
            external_import_rewrites: std::sync::OnceLock::new(),
            external_package_files: std::sync::OnceLock::new(),
            allow_js: false,
            fresh,
            writes: OverlayWrites::start(fresh),
        })
    }

    /// Extra `paths` entries — pattern and absolute target, `*` kept —
    /// for the overlay tsconfig. Each gets the treatment the user's own
    /// entries get: its target, then that target's mirror in the
    /// overlay, so a `.svelte` file reached through the alias resolves
    /// to its generated types. A pattern the user's `paths` already maps
    /// is left to the user's entry.
    pub fn set_path_aliases(&mut self, aliases: Vec<(String, PathBuf)>) {
        self.path_aliases = aliases;
    }

    /// Whether the project accepts JavaScript (`allowJs`, or `checkJs`,
    /// which implies it). A JavaScript component's sidecar then
    /// references its overlay, so an import loads the overlay although
    /// the cache sits under `node_modules`.
    pub fn set_allow_js(&mut self, allow_js: bool) {
        self.allow_js = allow_js;
    }

    /// TSGO-ENHANCEMENT: directories outside the workspace that hold
    /// components prepared as [`InputKind::SvelteAuxiliary`] inputs.
    /// Their overlays mirror under the cache's external directory; each
    /// directory joins the overlay's `rootDirs` with its mirror, and a
    /// `paths` target inside one gets a mirror candidate, as targets in
    /// the workspace do.
    /// TSGO-ENHANCEMENT: SvelteKit's generated `$types.d.ts` reads a
    /// JavaScript load function (`+page.js`, `+layout.js`) by a relative
    /// path to the user's source. svelte-check `--tsgo` resolves that to
    /// the untyped source, so the route's `data` is loosely typed and
    /// callbacks over it are implicit-any errors; the default engine
    /// types the load function and `data` with it. On by default, the
    /// program reads copies of those files whose paths lead to our typed
    /// copies of the load modules, which gives the default engine's
    /// types. `false` leaves the originals in place, as `--tsgo` has
    /// them.
    pub fn set_typed_route_data(&mut self, on: bool) {
        self.typed_route_data = on;
    }

    pub fn set_external_roots(&mut self, roots: Vec<PathBuf>) {
        self.external_roots = roots;
    }

    /// TSGO-ENHANCEMENT: package specifiers in the overlays of
    /// components outside the workspace to write as the relative paths
    /// they resolve to from the component itself (its package's
    /// `imports` map and references to itself), by component source.
    /// Set once, before those components are prepared.
    pub fn set_external_import_rewrites(&self, rewrites: Vec<(PathBuf, Vec<(String, String)>)>) {
        let _ = self
            .external_import_rewrites
            .set(rewrites.into_iter().collect());
    }

    /// TSGO-ENHANCEMENT: make the imports of components outside the
    /// workspace resolve from their overlays the way they do from the
    /// components themselves. The overlay sits at the component's
    /// mirror in the cache, so the compiler's `node_modules` lookup and
    /// `package.json` scope start there. Beside the mirror of every
    /// directory above each component that holds a `node_modules`, a
    /// link to it; beside the mirror of every one that holds a
    /// `package.json`, a copy. Best effort: a link that can't be made
    /// leaves that lookup as it was.
    ///
    /// `components` are all the components outside the workspace that
    /// get overlays. Only those outside any `node_modules` get links, and
    /// no link stands where one of them has its mirror, or the cache's
    /// files would be written through it into the real `node_modules`.
    /// Call before those components are prepared.
    pub fn link_external_packages(&self, components: &[PathBuf]) {
        let in_node_modules = |path: &Path| {
            path.components()
                .any(|c| c.as_os_str() == svn_core::NODE_MODULES_DIR)
        };
        let mut done: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        let mut written: Vec<PathBuf> = Vec::new();
        for component in components {
            if component.starts_with(&self.layout.workspace) || in_node_modules(component) {
                continue;
            }
            let Some(dir) = component.parent() else {
                continue;
            };
            for ancestor in dir.ancestors() {
                if !done.insert(ancestor.to_path_buf()) {
                    break;
                }
                let mirror = self.layout.mirror_path(ancestor);
                let package_json = ancestor.join("package.json");
                if let Ok(text) = std::fs::read_to_string(&package_json) {
                    let copy = mirror.join("package.json");
                    if write_if_changed(&copy, &text).is_ok() {
                        written.push(copy);
                    }
                }
                let node_modules = ancestor.join(svn_core::NODE_MODULES_DIR);
                let at = mirror.join(svn_core::NODE_MODULES_DIR);
                if components.iter().any(|c| c.starts_with(&node_modules)) {
                    if std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
                        let _ = std::fs::remove_file(&at).or_else(|_| std::fs::remove_dir(&at));
                    }
                } else if node_modules.is_dir() {
                    let _ = std::fs::create_dir_all(&mirror);
                    link_directory(&node_modules, &at);
                }
            }
        }
        let _ = self.external_package_files.set(written);
    }

    /// TSGO-ENHANCEMENT: the stub files [`Self::add_module_stubs`] wrote.
    pub fn module_stub_paths(&self) -> &[PathBuf] {
        &self.stub_paths
    }

    /// TSGO-ENHANCEMENT: write declaration stubs for missing modules (see
    /// [`ModuleStub`]). Specifier stubs are numbered in the order given,
    /// so a stable input order keeps the overlay tsconfig stable.
    pub fn add_module_stubs(&mut self, stubs: Vec<ModuleStub>) -> Result<(), CheckError> {
        let mut specifier_count = 0usize;
        for stub in stubs {
            match stub {
                ModuleStub::SvelteFile { source, text } => {
                    let path = self.layout.ambient_path(&source);
                    write_if_changed(&path, &text)?;
                    self.stub_paths.push(path);
                    // A target outside the workspace is under no
                    // `rootDirs` entry, so the compiler never looks in
                    // the cache for it. Its stub sits at the target's
                    // mirror, the absolute path under the cache's
                    // external directory, which is where the filesystem
                    // root and its mirror as a `rootDirs` pair map the
                    // target. The compiler matches the longest root, so
                    // paths under the other roots resolve as before.
                    if !source.starts_with(&self.layout.workspace)
                        && let Some(root) = source.ancestors().last()
                        && !self.stub_root_dirs.iter().any(|r| r == root)
                    {
                        self.stub_root_dirs.push(root.to_path_buf());
                        self.stub_root_dirs.push(self.layout.mirror_path(root));
                    }
                }
                ModuleStub::Specifier { specifier, text } => {
                    let path = self
                        .layout
                        .svelte_dir
                        .join("__svn_missing")
                        .join(format!("{specifier_count}.d.ts"));
                    specifier_count += 1;
                    write_if_changed(&path, &text)?;
                    self.path_aliases.push((specifier, path.clone()));
                    self.stub_paths.push(path);
                }
            }
        }
        Ok(())
    }

    /// Write one input's generated TS (and ambient sidecar) into the
    /// cache and build its diagnostic-mapping data. Safe to call from
    /// parallel tasks — every write targets a path derived from the
    /// input's own source path, and the layout is read-only.
    ///
    /// Skips identical writes so unchanged files don't perturb tsgo's
    /// incremental build info.
    ///
    /// Note: no separate `.d.svelte.ts` re-export stub is written. The
    /// generated `<name>.svelte.ts` IS the type definition for
    /// `<name>.svelte` — emit rewrites every `import './X.svelte'` to
    /// `import './X.svelte.js'` so TS's standard `.js`→`.ts` resolver
    /// lands on our generated file rather than the `*.svelte` ambient
    /// declaration that the `svelte` package ships.
    ///
    /// `input` is consumed — `generated_ts` and `line_map` move out of
    /// the `CheckInput` and the string usually drops before returning
    /// (retained only when the disk copy isn't emit-space — see
    /// `emit_space_overlay_text`).
    pub fn prepare(&self, mut input: CheckInput) -> Result<PreparedInput, CheckError> {
        let layout = &self.layout;
        let gen_path = match input.kind {
            InputKind::Svelte | InputKind::SvelteAuxiliary => {
                layout.generated_path_with_lang(&input.source_path, input.is_ts_overlay)
            }
            InputKind::KitFile => layout.kit_overlay_path(&input.source_path),
        };
        // When the source's script-lang toggles between JS and TS
        // across runs, the previously-written sibling (`.svn.ts` when
        // we now emit `.svn.js`, or vice versa) becomes stale. TS's
        // bundler resolver prefers `.ts` when `./foo.svelte.svn.js` is
        // imported, so a stale `.svn.ts` wins and tsgo reads outdated
        // emit. Remove the other-extension sibling on every write —
        // cheap `fs::remove_file` ignored-not-found.
        if !self.fresh && matches!(input.kind, InputKind::Svelte | InputKind::SvelteAuxiliary) {
            let sibling = layout.generated_path_with_lang(&input.source_path, !input.is_ts_overlay);
            let _ = std::fs::remove_file(&sibling);
        }
        // The DISK copy gets the external-import rewrite; everything
        // the diagnostic mapper reads stays in emit space. See
        // [`overlay_disk_text`] for the space invariant and
        // [`emit_space_overlay_text`] for how the emit text is either
        // dropped here (lazily reloadable from the identical disk
        // copy) or retained (rewrite changed bytes).
        let disk_text = overlay_disk_text(
            &input,
            &gen_path,
            &layout.workspace,
            self.external_import_rewrites
                .get()
                .and_then(|rewrites| rewrites.get(&input.source_path)),
        );
        // A kit file's typed copy is mapped back by its splices alone,
        // so the external-import rewrite joins them and the mapper reads
        // the copy exactly as written.
        if matches!(input.kind, InputKind::KitFile) {
            let prefixes = path_utils::external_import_prefixes(
                &input.generated_ts,
                &input.source_path,
                &gen_path,
                &layout.workspace,
            );
            if !prefixes.is_empty() {
                input.kit_col_shifts =
                    add_kit_splices(&input.generated_ts, &input.kit_col_shifts, &prefixes);
                input.generated_ts = splice_all(&input.generated_ts, &prefixes);
            }
            input.overlay_line_starts = svn_emit::compute_line_starts(&input.generated_ts);
        }
        let (overlay_text, on_disk) = emit_space_overlay_text(
            std::mem::take(&mut input.generated_ts),
            disk_text,
            &gen_path,
        );
        self.writes.add(gen_path.clone(), on_disk)?;
        let ambient_path: Option<PathBuf> = match input.kind {
            InputKind::Svelte | InputKind::SvelteAuxiliary => {
                // Ambient `.d.svelte.ts` sidecar next to the overlay.
                // Makes `import './Foo.svelte'` in user-controlled files
                // (barrel re-exports, plain `.ts` modules we don't
                // rewrite, Svelte files OUTSIDE the tsconfig scope that
                // are imported by in-scope ones) resolve to the
                // overlay's types via TS's `allowArbitraryExtensions`
                // mechanism. Content is a one-shot re-export from the
                // overlay; no diagnostic should ever fire on this file.
                //
                // Written for SvelteAuxiliary inputs too — those exist
                // PRECISELY so tsgo's import-following can reach an
                // out-of-scope Svelte file and pick up our overlay's
                // types.
                //
                // A `Foo.svelte.ts` runes module beside `Foo.svelte` wins
                // over this sidecar for a `./Foo.svelte` import from a
                // source file: the compiler probes `Foo.svelte.ts` in the
                // importer's own directory before any `rootDirs`
                // alternative, exactly as it does under svelte-check.
                let ambient_path = layout.ambient_path(&input.source_path);
                // Written even beside a hand-written `Foo.svelte.d.ts` or
                // `Foo.d.svelte.ts`, as svelte-check writes its own: the
                // cache comes first in `rootDirs`, so this re-export is what
                // an import of `./Foo.svelte` from another component sees,
                // and a named import the user's file declares is TS2614.
                let overlay_file_name = gen_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("unknown.svelte.svn.ts");
                // The compiler loads a `.js` file found through an
                // import under `node_modules` only up to
                // `maxNodeModuleJsDepth`, 0 by default, and our cache
                // lives there: the re-export alone leaves a JavaScript
                // component typed `any` wherever it isn't in `files`
                // (outside the tsconfig's `include`). svelte-check's
                // cache isn't under `node_modules`, so the import loads
                // its overlay. A referenced file loads whatever its
                // directory, and only when this sidecar does — when
                // something imports the component. Without `allowJs`
                // the overlay stays out, as svelte-check's does.
                let reference = if self.allow_js && !input.is_ts_overlay {
                    format!("/// <reference path=\"./{overlay_file_name}\" />\n")
                } else {
                    String::new()
                };
                let ambient_text = format!(
                    "{reference}// generated by svelte-check-native; do not edit\n\
                     export {{ default }} from './{overlay_file_name}';\n\
                     export * from './{overlay_file_name}';\n"
                );
                self.writes.add(ambient_path.clone(), ambient_text)?;
                Some(ambient_path)
            }
            InputKind::KitFile => {
                // Mirror overlay: the original source path goes into the
                // overlay tsconfig's `exclude` so tsgo reads only our
                // version, which carries the injected route / hooks types.
                None
            }
        };

        // Source text for the position mapper. For Svelte / Aux
        // overlays the source is the user's `.svelte` file — shared
        // via `Arc` with the caller's in-memory corpus, so no disk
        // re-read and no duplicate copy. For kit overlays
        // the original layout is preserved through the inject and
        // rewrite paths so we can reuse the overlay text as the source
        // view (identity_map=true on those kinds already handles the
        // line/col pass-through, but having the text on hand keeps
        // position_to_byte / byte_to_position's UTF-16 conversion
        // correct on non-ASCII content).
        let source_text = match input.kind {
            InputKind::Svelte | InputKind::SvelteAuxiliary => input.source.clone(),
            // Identity-map kinds preserve the original layout, so the
            // overlay text doubles as the source view. The position
            // helpers read `overlay_text` for both sides when
            // `identity_map` is true, so there's no need to clone a
            // second copy here.
            InputKind::KitFile => std::sync::Arc::from(""),
        };
        let pug_template = template_nodes::pug_template_content(&source_text);
        let map_data = MapData {
            line_map: input.line_map,
            token_map: input.token_map,
            overlay_line_starts: input.overlay_line_starts,
            source_line_starts: input.source_line_starts,
            overlay_text,
            source_text,
            identity_map: matches!(input.kind, InputKind::KitFile),
            // For Svelte inputs this IS the script's language; the
            // other kinds are always TS overlays and are decided by
            // their source path's extension instead.
            svelte_script_is_ts: input.is_ts_overlay,
            kit_col_shifts: input.kit_col_shifts,
            pug_template,
        };
        // `.svn.ts` (TS) Svelte overlays + Kit-file overlays land in
        // the tsconfig's `files` list directly. `.svn.js` (JS overlays
        // — script-less `.svelte` or `<script>` without `lang="ts"`)
        // join `files` only when the project allows JavaScript —
        // listing a `.js` file makes tsgo fire TS6504 under
        // `allowJs: false`, fatal at the program-config layer (issue
        // #16). `overlay::build` decides, from the extends chain.
        //
        // `SvelteAuxiliary` overlays — out-of-scope `.svelte` files
        // pulled in by transitive imports — also stay out of `files`.
        // Listing them unconditionally re-introduces the
        // out-of-scope-error noise the tsconfig scope filter exists
        // to prevent. They reach via the `.d.svelte.ts` ambient
        // sidecar chain when an in-scope file imports them.
        //
        // Why `.svn.ts` overlays stay in `files` (not in include via
        // a `.d.svelte.ts` re-export glob, which would mirror upstream
        // svelte-check's structure exactly): the
        // `export { default } from './File.svelte.svn.ts'; export *
        // from './File.svelte.svn.ts';` re-export chain doesn't
        // preserve enough type info for tsgo to type-check Svelte 5
        // snippet props at the consumer site (observed on shadcn-docs:
        // 0 → 111 spurious TS7031 errors when overlays were dropped
        // from `files` in commit a6a77bce; reverted here while keeping
        // the rest of the overlay-parity refactor). Ours diverges
        // from upstream's structure here for correctness — same
        // class of intentional-divergence as `kit_types_mirror`
        // and the `.svn` infix.
        let is_js_overlay = matches!(input.kind, InputKind::Svelte | InputKind::SvelteAuxiliary)
            && !input.is_ts_overlay;
        let in_scope = !matches!(input.kind, InputKind::SvelteAuxiliary);
        let list_in_files = in_scope && !is_js_overlay;
        let js_in_scope = in_scope && is_js_overlay;
        let kit_overlay_source = match input.kind {
            InputKind::Svelte | InputKind::SvelteAuxiliary => None,
            InputKind::KitFile => Some(input.source_path),
        };
        Ok(PreparedInput {
            gen_path,
            map_data,
            ambient_path,
            kit_overlay_source,
            list_in_files,
            js_in_scope,
        })
    }

    /// Corpus-level tail of the pipeline: fold the prepared inputs,
    /// GC orphaned cache files, join the kit-types mirror, build the
    /// overlay tsconfig, spawn tsgo, and map its diagnostics back to
    /// source positions. `prepared` must be in input order — the fold
    /// sequences the overlay tsconfig's `files` / `exclude` arrays.
    pub fn finish(
        self,
        prepared: Vec<PreparedInput>,
        user_tsconfig: &Path,
        extended_diagnostics: bool,
        include_suggestions: bool,
    ) -> Result<CheckOutput, CheckError> {
        // Everything below reads the cache: the orphan sweep, the replay
        // fingerprint's walk, the compiler.
        self.writes.finish()?;
        let layout = &self.layout;
        let mut generated_paths: Vec<PathBuf> = Vec::with_capacity(prepared.len());
        let mut kit_overlay_sources: Vec<PathBuf> = Vec::new();
        let mut map_data: std::collections::HashMap<PathBuf, MapData> =
            std::collections::HashMap::with_capacity(prepared.len());
        // Track every cache file this run touched. Anything in
        // `svelte_dir` not in this set after the fold is orphaned (the
        // source `.svelte` was deleted or renamed) and gets garbage-
        // collected so stale overlays / ambients don't keep masking real
        // "module not found" errors at later imports.
        let mut written_paths: std::collections::HashSet<PathBuf> =
            std::collections::HashSet::with_capacity(prepared.len() * 2);

        written_paths.extend(self.stub_paths.iter().cloned());
        written_paths.extend(
            self.external_package_files
                .get()
                .into_iter()
                .flatten()
                .cloned(),
        );
        let mut js_overlay_paths: Vec<PathBuf> = Vec::new();
        // Fold the per-input results in input order.
        for p in prepared {
            written_paths.insert(p.gen_path.clone());
            if let Some(ambient) = p.ambient_path {
                written_paths.insert(ambient);
            }
            if let Some(kit_source) = p.kit_overlay_source {
                kit_overlay_sources.push(kit_source);
            }
            map_data.insert(p.gen_path.clone(), p.map_data);
            if p.list_in_files {
                generated_paths.push(p.gen_path);
            } else if p.js_in_scope {
                js_overlay_paths.push(p.gen_path);
            }
        }

        // Step 1a: garbage-collect orphaned overlay files. A `.svelte`
        // source that was deleted or renamed leaves its stale overlay
        // (`Foo.svelte.svn.ts`) and ambient sidecar (`Foo.d.svelte.ts`)
        // behind in the cache; subsequent runs see them resolve as if
        // the source still existed, masking the user's real "module not
        // found" error at the import site.
        //
        // Walk the cache's `svelte/` subtree and delete any file that
        // wasn't written this run. `written_paths` accumulated every
        // gen_path + ambient_path the loop above produced; anything else
        // under `svelte_dir` is orphaned. Best-effort delete — a held
        // file (Windows process lock, antivirus scan) leaves the orphan
        // for next run and doesn't break this one.
        // A cache that began empty holds only what this run wrote.
        if !self.fresh {
            gc_orphaned_overlays(&layout.svelte_dir, &written_paths);
        }

        // Step 1b: collect the synthetic `.svelte-kit/types/` mirror the
        // background thread has been writing since the session was
        // created — it makes the `$types.d.ts` chain
        // `'../(…/)src/routes/…/+page.js'` resolve through our typed
        // Kit-file copies instead of the user's untyped source.
        // Some(mirror_dir) when the user actually has a
        // svelte-kit-generated types tree (the common SvelteKit case),
        // None for non-Kit projects. The overlay builder uses this signal
        // to enable rootDirs priority + include-glob redirect; without it
        // the overlay degrades cleanly to today's behavior.
        let kit_types_mirror = match self.kit_types_mirror_task.join() {
            Ok(result) => result?,
            // Re-raise a mirror-thread panic on this thread, exactly as if
            // `sync_mirror` had run inline here.
            Err(panic) => std::panic::resume_unwind(panic),
        };
        // TSGO-ENHANCEMENT: without it the generated types are read
        // where SvelteKit wrote them (see `set_typed_route_data`).
        let kit_types_mirror = kit_types_mirror.filter(|_| self.typed_route_data);

        // Step 2: write overlay tsconfig.
        let overlay = overlay::build(
            layout,
            user_tsconfig,
            &generated_paths,
            &js_overlay_paths,
            &kit_overlay_sources,
            kit_types_mirror.as_deref(),
            &self.path_aliases,
            &self.stub_root_dirs,
            &self.external_roots,
        );
        let overlay_text = serde_json::to_string_pretty(&overlay)?;
        write_if_changed(&layout.overlay_tsconfig, &overlay_text)?;

        // Step 3: spawn tsgo — unless nothing it reads has changed
        // since the previous run, in which case that run's raw
        // diagnostics replay through the live mapping pipeline below
        // (see `replay` module docs; `SVN_DISABLE_REPLAY` opts out).
        let tsgo = discover(&layout.workspace)?;
        let mut replay_ctx = replay::ReplayContext::compute(
            layout,
            &overlay_text,
            user_tsconfig,
            &tsgo,
            include_suggestions,
            extended_diagnostics,
        );
        let mut replayed = false;
        let run = match replay_ctx.as_mut().and_then(|ctx| ctx.try_load()) {
            Some((diagnostics, program_files)) => {
                replayed = true;
                runner::RunOutput {
                    diagnostics,
                    extended_diagnostics: None,
                    // A replay stands in for a previously-completed run;
                    // treat it as having nothing unexplained to account for.
                    nonzero_exit: false,
                    program_files,
                }
            }
            None => {
                if let Some(ctx) = replay_ctx.as_mut() {
                    ctx.hash_before_run();
                }
                let run = run_tsgo(
                    &tsgo,
                    &layout.overlay_tsconfig,
                    &layout.workspace,
                    extended_diagnostics,
                    include_suggestions,
                )?;
                if let Some(ctx) = replay_ctx {
                    ctx.save(&run.diagnostics, &run.program_files);
                }
                run
            }
        };

        // Kit originals that received a mirror overlay: any
        // diagnostic tsgo attributes to one of these paths is dropped in
        // `map_diagnostic` (see its docs — `exclude` doesn't stop
        // import-following, so the untyped originals can still enter the
        // program).
        let excluded_kit_sources: std::collections::HashSet<PathBuf> = kit_overlay_sources
            .iter()
            .map(|p| path_utils::lexical_normalise(p))
            .collect();

        // Step 4: map diagnostics back to source paths + apply line map.
        // Every diagnostic the compiler attributes to the overlay
        // tsconfig is surfaced — a compiler-option validation error
        // there is inherited from the user's tsconfig via `extends`,
        // and upstream `svelte-check --tsgo` surfaces it too.
        //
        // Guard against a silently-empty run: when ANY file in the
        // program fails to parse, TypeScript suppresses every semantic
        // diagnostic program-wide and reports only the syntax errors —
        // so a single malformed generated overlay would make the whole
        // workspace read as clean. Detect TS1xxx syntax errors whose
        // file is one of OUR generated overlays and surface a loud
        // internal-error diagnostic per affected source file, so the
        // run can't be mistaken for a real result. Syntax errors in
        // user-authored files are not an internal error and pass
        // through the normal mapping instead.
        let overlay_syntax_failures = overlay_syntax_failures(&run.diagnostics, layout, &map_data);
        // Probed once per run: upstream's message adjustments differ
        // between pre-5 and 5+ Svelte (see `adjust_message_if_necessary`).
        let svelte5_plus = filters::workspace_svelte_is_5_plus(&layout.workspace);
        // Diagnostics the compiler produced against files OUTSIDE our
        // cache — i.e. the user's own sources. The guard after the
        // pipeline compares this against what survived.
        //
        // Diagnostics on cache files are excluded because a healthy run
        // routinely produces them and they are legitimately dropped: our
        // generated `.d.svelte.ts` sidecars draw TS7016 for re-exporting
        // a `.svn.js` overlay, on every project. Counting those made
        // "everything was filtered" the normal case rather than the
        // alarming one. The excluded kit originals are out for the same
        // reason: `map_diagnostic` drops them by design, so a run whose
        // only raw diagnostics sit on those files is healthy, not
        // suspicious.
        // tsgo emits paths relative to its cwd, which `run_tsgo` sets to
        // the workspace — resolve AND lexically normalise before
        // comparing, exactly as `map_diagnostic` does: tsgo's relative
        // paths can carry `..` segments, and an unnormalised join never
        // prefix-matches `layout.root`.
        // Bare-form diagnostics (no file or position — e.g. TS2688 for
        // an unresolvable `types` entry, or TS18068 for `contentMappers`
        // without `--runExternalCode`) are reported on the user's
        // tsconfig at 1:1, as svelte-check does: its parser accepts a
        // header with no location and its mapper falls back to the
        // project tsconfig (`diagnostic.filePath ?? tsconfigPath`).
        // They skip `map_diagnostic` — no filter there applies to a
        // tsconfig — and always surface, so counting them as user
        // diagnostics leaves the everything-was-filtered guard as it
        // was.
        let (bare, located): (Vec<RawDiagnostic>, Vec<RawDiagnostic>) = run
            .diagnostics
            .into_iter()
            .partition(|d| d.file.as_os_str().is_empty());
        let raw_user_diagnostic_count = bare.len()
            + located
                .iter()
                .filter(|d| counts_as_user_diagnostic(&d.file, layout, &excluded_kit_sources))
                .count();
        let user_tsconfig_path =
            path_utils::lexical_normalise(&layout.workspace.join(user_tsconfig));
        let reanchored_types = if bare.iter().any(|d| d.code == 2688) {
            overlay::reanchored_types_entries(layout, user_tsconfig)
        } else {
            Vec::new()
        };
        let bare = bare.into_iter().map(|mut d| {
            if d.code == 2688 {
                restore_types_entry_spelling(&mut d.message, &reanchored_types);
            }
            bare_diagnostic(d, &user_tsconfig_path)
        });
        let mut diagnostics: Vec<CheckDiagnostic> = located
            .into_iter()
            .filter_map(|d| {
                map_diagnostic(d, layout, &map_data, &excluded_kit_sources, svelte5_plus)
            })
            .filter(|d| !filters::is_svelte4_reactive_noop_comma(d))
            .map(|mut d| {
                // Reclassify suggestion-style codes as Hint when the caller
                // asked for them. tsgo doesn't emit hint severity from CLI;
                // it emits these codes as Error when `--noUnusedLocals` /
                // `--noUnusedParameters` are on (which we set in the runner
                // when `include_suggestions` is true). The reclassification
                // is what makes the machine-output writer label them HINT
                // instead of ERROR, matching upstream LS's
                // `getSuggestionDiagnostics` semantics.
                //
                // Codes:
                //   6133 — declared but never read (locals, params)
                //   6192 — all imports unused
                //   6196 — declared but never used (looser than 6133)
                //   6385 — `<X>` is deprecated
                //   6387 — function decorator deprecated
                //
                // 6385/6387 don't fire from tsgo CLI (no flag exposes
                // them); kept here for symmetry once they do.
                if include_suggestions
                    && let DiagnosticCode::Numeric(n) = &d.code
                    && matches!(*n, 6133 | 6192 | 6196 | 6385 | 6387)
                {
                    d.severity = output::Severity::Hint;
                }
                d
            })
            .chain(bare)
            .collect();

        // A diagnostic on our overlay tsconfig is reported where
        // svelte-check reports it: on its own overlay path, at the line
        // its overlay layout gives the same entry.
        let overlay_config = path_utils::lexical_normalise(&layout.overlay_tsconfig);
        if diagnostics.iter().any(|d| d.source_path == overlay_config) {
            let chain = svn_core::tsconfig::load_chain(user_tsconfig).unwrap_or_default();
            let mut emitted_sources: Vec<PathBuf> = map_data
                .iter()
                .filter(|(_, data)| !data.identity_map)
                .filter_map(|(gen_path, _)| layout.original_from_generated(gen_path))
                .collect();
            emitted_sources.sort();
            emitted_sources.extend(kit_overlay_sources.iter().cloned());
            let theirs = upstream_overlay::overlay(&upstream_overlay::Inputs {
                workspace: &layout.workspace,
                user_tsconfig,
                chain: &chain,
                emitted_sources: &emitted_sources,
            });
            let their_lines = upstream_overlay::line_entries(&theirs);
            let our_lines = upstream_overlay::line_entries(&overlay);
            let display_path = upstream_overlay::cache_dir(&layout.workspace).join("tsconfig.json");
            for d in diagnostics
                .iter_mut()
                .filter(|d| d.source_path == overlay_config)
            {
                if let Some(line) =
                    upstream_overlay::translate_line(&our_lines, &their_lines, d.line)
                {
                    d.end_line = d.end_line + line - d.line;
                    d.line = line;
                }
                d.source_path = display_path.clone();
            }
        }

        // Drop unused-import / unused-local hints whose source position
        // sits on an import statement that ALSO has a module-resolution
        // error (TS2307 cannot-find-module / TS2305 missing export /
        // TS2306 not a module). Mirrors upstream tsgo's
        // getSuggestionDiagnostics behaviour: when a symbol's import
        // source can't be resolved, the unused-locals checker can't
        // safely conclude the symbol is unused (its type is unknown,
        // so any usage analysis is moot). Upstream LS surfaces only
        // the resolution error, not the spurious unused-decl hint
        // (verified against `pug` fixture's expected JSON which has
        // 2307×2 + 2322 only, no 6133/6192 on the same import lines).
        if include_suggestions {
            let mut suppressed: std::collections::HashMap<PathBuf, std::collections::HashSet<u32>> =
                std::collections::HashMap::new();
            for d in diagnostics
                .iter()
                .filter(|d| matches!(d.code, DiagnosticCode::Numeric(2305..=2307)))
            {
                suppressed
                    .entry(d.source_path.clone())
                    .or_default()
                    .insert(d.line);
            }
            diagnostics.retain(|d| {
                if !matches!(d.code, DiagnosticCode::Numeric(6133 | 6192 | 6196)) {
                    return true;
                }
                !suppressed
                    .get(&d.source_path)
                    .is_some_and(|lines| lines.contains(&d.line))
            });
        }
        // Surface the internal-error diagnostics for overlays that
        // failed to parse (computed above, before mapping). Appended
        // last so the syntax errors themselves — mapped back to
        // source positions like any other diagnostic — stay adjacent
        // to their file's other output.
        diagnostics.extend(overlay_syntax_failures);

        // Guard against a filtered-to-nothing run. `run` already rejects
        // an abnormal exit that produced no diagnostics at all, but a
        // fatal config error is a diagnostic — tsgo reports it, abandons
        // the program, and prints nothing else. Attributed to our overlay
        // tsconfig (it is the root config tsgo compiled), it can then be
        // dropped as overlay noise, leaving an abnormal exit reported as
        // a clean run: `0 ERRORS`, exit 0, indistinguishable from a
        // healthy check. That is the worst failure mode this tool has —
        // it was how a mis-anchored `types` entry hid every error in a
        // project for two releases.
        //
        // Keying on the exit code rather than on a list of fatal codes is
        // deliberate: any code we haven't enumerated is exactly the one
        // that will bite next.
        if diagnostics.is_empty() && run.nonzero_exit && raw_user_diagnostic_count > 0 {
            return Err(CheckError::Run(RunError::AllDiagnosticsFiltered(format!(
                "the compiler reported {raw_user_diagnostic_count} diagnostic(s) against your \
                 own files and every one of \
                 them was filtered out, leaving nothing to show for a run that exited non-zero.\n\n\
                 Reporting 0 errors here would be wrong. The usual cause is a compiler-option \
                 error: it lands on the generated overlay tsconfig, because that is the root \
                 config the compiler is given, and it makes the compiler abandon the program \
                 before checking anything — so nothing was actually checked. Run the compiler \
                 directly against {} to see it.",
                layout.overlay_tsconfig.display()
            ))));
        }

        // The user's files in the program: an overlay or its ambient
        // stands for its `.svelte` source; the cache's other files (shims,
        // stubs, Kit mirrors) are ours.
        let mut program_files: Vec<PathBuf> = Vec::new();
        let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        for file in &run.program_files {
            let file = if path_utils::is_within(file, &layout.svelte_dir) {
                match layout.original_from_generated(file) {
                    Some(source) if source.extension().is_some_and(|e| e == "svelte") => source,
                    _ => continue,
                }
            } else if path_utils::is_within(file, &layout.root) {
                continue;
            } else {
                file.clone()
            };
            if seen.insert(file.clone()) {
                program_files.push(file);
            }
        }

        Ok(CheckOutput {
            diagnostics,
            extended_diagnostics: run.extended_diagnostics,
            program_files,
            replayed,
        })
    }
}

/// Overlay text to write to the cache for `input`, or `None` when the
/// emit text goes to disk unchanged (the kit mirror kind).
///
/// For Svelte overlays this applies the cross-workspace import
/// rewrite (`path_utils::rewrite_external_imports`): `../`-starting
/// specifiers that resolve outside the workspace are re-based onto
/// the overlay's cache directory, because the overlay lives under
/// `<workspace>/node_modules/.cache/svelte-check-native/svelte/...`
/// while the source lives at `<workspace>/src/...` — a component
/// importing a sibling-package file via `../../../sibling/src/lib/foo`
/// (Threlte/xr → Threlte/extras pattern) resolves from the SOURCE dir
/// but fails from the overlay dir. Mirrors upstream svelte2tsx's
/// `helpers/rewriteExternalImports.ts`.
///
/// INVARIANT — the rewrite exists ONLY in the on-disk copy. Everything
/// the diagnostic mapper reads (`MapData`: `overlay_text`,
/// `overlay_line_starts`, `token_map` byte spans)
/// stays in EMIT space, i.e. the text exactly as the emitter produced
/// it, with the byte-offset tables emit computed for it. A rewritten
/// specifier usually changes byte length, so mixing spaces — e.g.
/// scanning ignore regions from the rewritten text while resolving
/// diagnostic positions through emit-computed line starts — silently
/// desynchronizes every offset-based probe downstream of the changed
/// import (ignore regions, the TS7028 / TS1117 / TS2554 byte scans).
/// The two texts stay position-compatible for mapping because the
/// rewrite never adds or removes lines and never touches bytes outside
/// a specifier string, so a tsgo `(line, column)` reported against the
/// disk text lands on the same content in the emit-space text. (The
/// one incompressible exception — a column after a rewritten specifier
/// on the same physical line — only arises for mid-expression dynamic
/// `import()` of an external path and was equally untranslatable
/// before the disk/emit split.)
fn overlay_disk_text(
    input: &CheckInput,
    gen_path: &Path,
    workspace: &Path,
    import_rewrites: Option<&Vec<(String, String)>>,
) -> Option<String> {
    if !matches!(input.kind, InputKind::Svelte | InputKind::SvelteAuxiliary) {
        return None;
    }
    // TSGO-ENHANCEMENT: specifiers of a component outside the
    // workspace that resolve into its own package.
    let rewritten = import_rewrites.map(|r| path_utils::rewrite_specifiers(&input.generated_ts, r));
    Some(path_utils::rewrite_external_imports(
        rewritten.as_deref().unwrap_or(&input.generated_ts),
        &input.source_path,
        gen_path,
        workspace,
    ))
}

/// A directory link at `at` to `target`, replacing a link that points
/// elsewhere. A symbolic link, or on Windows, where one needs a
/// privilege, a junction when it can't be made.
fn link_directory(target: &Path, at: &Path) {
    if std::fs::read_link(at).is_ok_and(|current| current == target) {
        return;
    }
    if std::fs::symlink_metadata(at).is_ok_and(|m| m.file_type().is_symlink()) {
        let _ = std::fs::remove_file(at).or_else(|_| std::fs::remove_dir(at));
    } else if at.exists() {
        // Something of the cache's own (a mirrored directory) is there.
        return;
    }
    #[cfg(unix)]
    {
        let _ = std::os::unix::fs::symlink(target, at);
    }
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_dir(target, at).is_err() {
            let _ = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(at)
                .arg(target)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

/// `text` with each `(byte offset, insertion)` spliced in; offsets are
/// ascending and refer to `text`.
fn splice_all(text: &str, insertions: &[(usize, String)]) -> String {
    let mut out =
        String::with_capacity(text.len() + insertions.iter().map(|(_, t)| t.len()).sum::<usize>());
    let mut cursor = 0;
    for (at, inserted) in insertions {
        out.push_str(&text[cursor..*at]);
        out.push_str(inserted);
        cursor = *at;
    }
    out.push_str(&text[cursor..]);
    out
}

/// Merge further insertions into a kit copy's `(line, column, length)`
/// splice list (columns 1-based UTF-16, in the text the list describes).
/// `insertions` are ascending byte offsets into `text`, which the
/// existing splices already describe; every splice after an insertion
/// on its line moves right by the inserted length.
fn add_kit_splices(
    text: &str,
    shifts: &[(u32, u32, u32)],
    insertions: &[(usize, String)],
) -> Vec<(u32, u32, u32)> {
    let starts = svn_emit::compute_line_starts(text);
    let mut added: Vec<(u32, u32, u32)> = insertions
        .iter()
        .map(|(at, inserted)| {
            let line_idx = match starts.binary_search(&(*at as u32)) {
                Ok(i) => i,
                Err(i) => i.saturating_sub(1),
            };
            let line_start = starts.get(line_idx).copied().unwrap_or(0) as usize;
            let col = text
                .get(line_start..*at)
                .unwrap_or("")
                .chars()
                .map(|c| c.len_utf16() as u32)
                .sum::<u32>()
                + 1;
            (line_idx as u32 + 1, col, inserted.len() as u32)
        })
        .collect();
    let moved = |line: u32, col: u32, own: Option<usize>| -> u32 {
        added
            .iter()
            .enumerate()
            .filter(|&(i, &(l, c, _))| l == line && (c < col || (c == col && Some(i) < own)))
            .map(|(_, &(_, _, len))| len)
            .sum()
    };
    let mut merged: Vec<(u32, u32, u32)> = shifts
        .iter()
        .map(|&(line, col, len)| (line, col + moved(line, col, None), len))
        .collect();
    let finals: Vec<(u32, u32, u32)> = added
        .iter()
        .enumerate()
        .map(|(i, &(line, col, len))| (line, col + moved(line, col, Some(i)), len))
        .collect();
    added = finals;
    merged.extend(added);
    merged.sort_unstable();
    merged
}

/// The emit-space overlay text handle the diagnostic mapper reads,
/// chosen so that no overlay string is retained across the tsgo phase
/// unless correctness requires it:
///
/// - When the on-disk copy is byte-identical to the emit text — no
///   rewrite ran ([`overlay_disk_text`] returned `None` for the
///   kit kind) or the external-import rewrite was a no-op (the
///   overwhelmingly common case) — the emit string drops here and the
///   mapper lazily reloads the identical bytes from `gen_path` on the
///   first diagnostic hit for the file.
/// - When the rewrite changed bytes, the disk copy is rewrite-space
///   and reloading it would desynchronize every offset-based probe
///   (see the invariant on [`overlay_disk_text`]) — the emit text is
///   retained in memory for just those files.
///
/// Returns that handle with the text to write to `gen_path`.
fn emit_space_overlay_text(
    emit_text: String,
    disk_text: Option<String>,
    gen_path: &Path,
) -> (LazyText, String) {
    match disk_text {
        Some(rewritten) if rewritten != emit_text => (LazyText::eager(emit_text), rewritten),
        _ => (LazyText::on_disk(gen_path.to_path_buf()), emit_text),
    }
}

/// `excluded_kit_sources` is the set of original (lexically
/// normalised, absolute) source paths that received a kit
/// mirror overlay. Diagnostics tsgo attributes to those originals are
/// dropped wholesale: the overlay tsconfig excludes them, but
/// `exclude` does not stop import-following, so a user file importing
/// the original directly pulls the untyped source into the program and
/// fires diagnostics upstream never shows. Upstream svelte-check drops
/// these the same way (`excludedSourcePaths` in `incremental.ts` — its
/// comment notes the originals can be re-included "through code in
/// .svelte-kit/types importing them"). The typed mirror's diagnostics
/// are attributed to the MIRROR path and re-map to the original via
/// `original_from_generated`, so real problems on those files still
/// surface.
/// One internal-error diagnostic per source file whose GENERATED
/// overlay tsgo failed to parse (TS1xxx syntax class, error severity).
/// See the callsite in [`CheckSession::finish`] for why this must be
/// loud: one unparseable file suppresses every semantic diagnostic in
/// the program. Syntax errors in user-authored files don't qualify —
/// those pass through the normal mapping as the user's own errors —
/// and neither does one reported on overlay text mapped to the user's
/// source: svelte2tsx writes some malformed input through verbatim
/// (`<slot name="">` becomes an argument-less call), so upstream's
/// overlay fails to parse at the same place and reports it there.
fn overlay_syntax_failures(
    raw_diagnostics: &[RawDiagnostic],
    layout: &CacheLayout,
    map_data: &std::collections::HashMap<PathBuf, MapData>,
) -> Vec<CheckDiagnostic> {
    // Codes the PARSER emits — the class whose presence makes
    // TypeScript drop semantic diagnostics program-wide. The 1xxx
    // range also contains checker-phase grammar errors (TS1117
    // duplicate object keys, TS1184 modifiers-not-allowed, …) that
    // do NOT suppress anything and legitimately occur on generated
    // overlays that mirror upstream's emit (duplicate `on:click`
    // keys, for one); those must not trip the guard. Allowlist the
    // parser-level codes rather than denylist grammar codes: a
    // missed parser code degrades to the status quo (silent empty
    // run), while a false fire would fabricate an internal error on
    // a healthy run.
    const PARSER_SYNTAX_CODES: &[u32] = &[
        1002, // unterminated string literal
        1003, // identifier expected
        1005, // '<token>' expected
        1009, // trailing comma not allowed
        1010, // '*/' expected
        1011, // element access expression needs an argument
        1109, // expression expected
        1110, // type expected
        1124, // digit expected
        1126, // unexpected end of text
        1127, // invalid character
        1128, // declaration or statement expected
        1131, // property or signature expected
        1134, // variable declaration expected
        1135, // argument expression expected
        1136, // property assignment expected
        1137, // expression or comma expected
        1138, // parameter declaration expected
        1141, // string literal expected
        1160, // unterminated template literal
        1161, // unterminated regular expression literal
        1434, // unexpected keyword or identifier
        1435, // unknown keyword or identifier
        1436, // decorators must precede name and all keywords
    ];
    let overlay_path = |d: &RawDiagnostic| {
        let abs = if d.file.is_absolute() {
            d.file.clone()
        } else {
            layout.workspace.join(&d.file)
        };
        path_utils::lexical_normalise(&abs)
    };
    let lands_on_user_text = |abs: &Path, d: &RawDiagnostic| {
        map_data.get(abs).is_some_and(|data| {
            position::translate_line(&data.line_map, d.line).is_some()
                || position::overlay_byte_offset(data, d.line, d.column).is_some_and(|byte| {
                    position::find_tightest_token(&data.token_map, byte).is_some()
                })
        })
    };
    let syntax_errors: Vec<&RawDiagnostic> = raw_diagnostics
        .iter()
        .filter(|d| {
            matches!(d.severity, output::Severity::Error) && PARSER_SYNTAX_CODES.contains(&d.code)
        })
        .collect();
    // A file with a syntax error on the user's own text (a bare comma
    // sequence in an attribute value, say) has its parse fail there
    // first; errors TypeScript's recovery then reports on generated
    // text are knock-on effects, dropped as svelte-check drops them.
    let user_text_has_syntax_error: std::collections::HashSet<PathBuf> = syntax_errors
        .iter()
        .filter_map(|d| {
            let abs = overlay_path(d);
            lands_on_user_text(&abs, d).then_some(abs)
        })
        .collect();
    let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    syntax_errors
        .into_iter()
        .filter_map(|d| {
            let abs = overlay_path(d);
            // Only component overlays are our own TypeScript. A kit
            // mirror is the user's script with upstream's annotations
            // spliced in, so it fails to parse exactly where upstream's
            // copy does (a user syntax error, or an annotation after a
            // parameter default) and its errors are reported as-is.
            let generated_name = abs.file_name()?.to_str()?;
            if ![".svelte.svn.ts", ".svelte.svn.js", ".d.svelte.ts"]
                .iter()
                .any(|suffix| generated_name.ends_with(suffix))
            {
                return None;
            }
            // A syntax error on a line copied verbatim from the user's
            // script is the user's own (a `<script lang="coffee">` body,
            // say), reported through the normal mapping as upstream
            // reports it — not a fault in what we generated.
            let source = layout.original_from_generated(&abs)?;
            if user_text_has_syntax_error.contains(&abs) || user_script_fails_to_parse(&source) {
                return None;
            }
            seen.insert(source.clone()).then(|| CheckDiagnostic {
                source_path: source,
                line: 1,
                column: 1,
                end_line: 1,
                end_column: 1,
                severity: output::Severity::Error,
                code: DiagnosticCode::Slug("overlay-syntax-error".into()),
                message: format!(
                    "internal error: the generated TypeScript for this file \
                     failed to parse (TS{} at overlay {}:{}). TypeScript \
                     suppresses all semantic diagnostics while any file in \
                     the program has a syntax error, so type errors across \
                     the entire workspace are hidden until this is resolved. \
                     Please report this at \
                     https://github.com/harshmandan/svelte-check-native/issues",
                    d.code, d.line, d.column
                ),
                source: DiagnosticSource::Js,
                code_description_url: None,
                position_unknown: false,
            })
        })
        .collect()
}

/// Whether one of the component's own `<script>` bodies is not valid
/// script. The overlay copies the body in, so the syntax error is the
/// user's: svelte-check reports its TypeScript error where it maps, and
/// drops it where it lands on generated text, without any report of a
/// fault in the generated code.
fn user_script_fails_to_parse(source_path: &Path) -> bool {
    let Ok(source) = std::fs::read_to_string(source_path) else {
        return false;
    };
    let (doc, _) = svn_parser::parse_sections(&source);
    [doc.instance_script.as_ref(), doc.module_script.as_ref()]
        .into_iter()
        .flatten()
        .any(|script| {
            let alloc = oxc_allocator::Allocator::default();
            let parsed = svn_parser::parse_script_body(&alloc, script.content, script.lang);
            !parsed.errors.is_empty() || parsed.panicked
        })
}

/// Which language a diagnostic is attributed to — the `(ts)` / `(js)`
/// suffix in human output and the `source` field in machine output.
///
/// Mirrors upstream svelte-check, which decides it per reported file:
/// a script file by its extension (`isTypescriptFile`, `incremental.ts`),
/// and a `.svelte` file by its own `<script>` language
/// (`DiagnosticsProvider.mapAndFilterDiagnostics`, keyed on the
/// snapshot's `ScriptKind`) — the extension can't say for a component,
/// since every `.svelte` file shares one.
///
/// Note this is upstream's `--tsgo` behaviour specifically. Its default
/// engine labels everything `js`, which is what we used to do
/// unconditionally; the CLI surface we mirror is the `--tsgo` one.
pub fn diagnostic_source(path: &Path, svelte_script_is_ts: bool) -> DiagnosticSource {
    match path.extension().and_then(|e| e.to_str()) {
        Some("ts" | "tsx" | "mts" | "cts") => DiagnosticSource::Ts,
        Some("svelte") if svelte_script_is_ts => DiagnosticSource::Ts,
        _ => DiagnosticSource::Js,
    }
}

/// Does a raw diagnostic sit on the user's own sources (as opposed to
/// our cache tree or an excluded kit original)? Feeds the
/// all-diagnostics-filtered guard: only diagnostics that count here can
/// legitimately demand a survivor after mapping.
///
/// Path handling must mirror `map_diagnostic` exactly — absolutise
/// against the workspace, then lexically normalise, because tsgo's
/// relative paths can carry `..` segments that would otherwise never
/// prefix-match `layout.root`.
fn counts_as_user_diagnostic(
    file: &Path,
    layout: &CacheLayout,
    excluded_kit_sources: &std::collections::HashSet<PathBuf>,
) -> bool {
    let abs = if file.is_absolute() {
        file.to_path_buf()
    } else {
        layout.workspace.join(file)
    };
    let abs = path_utils::lexical_normalise(&abs);
    !abs.starts_with(&layout.root) && !excluded_kit_sources.contains(&abs)
}

/// A diagnostic tsgo printed with no file or position, reported on the
/// user's tsconfig at 1:1. svelte-check reads the missing position as
/// line 0, column 0 and gives every diagnostic a length of 1 when no
/// underline follows; we count from 1.
fn bare_diagnostic(raw: RawDiagnostic, user_tsconfig: &Path) -> CheckDiagnostic {
    CheckDiagnostic {
        source: diagnostic_source(user_tsconfig, false),
        source_path: user_tsconfig.to_path_buf(),
        line: 1,
        column: 1,
        end_line: 1,
        end_column: 2,
        severity: raw.severity,
        code: DiagnosticCode::Numeric(raw.code),
        message: raw.message,
        code_description_url: None,
        position_unknown: true,
    }
}

/// Put the user's spelling of a re-anchored `types` entry back into a
/// TS2688 message ("Cannot find type definition file for '…'.").
fn restore_types_entry_spelling(message: &mut String, reanchored: &[(String, String)]) {
    for (written, original) in reanchored {
        for spelling in [written.clone(), written.replace('\\', "/")] {
            let quoted = format!("'{spelling}'");
            if message.contains(&quoted) {
                *message = message.replacen(&quoted, &format!("'{original}'"), 1);
                return;
            }
        }
    }
}

fn map_diagnostic(
    mut raw: RawDiagnostic,
    layout: &CacheLayout,
    map_data: &std::collections::HashMap<PathBuf, MapData>,
    excluded_kit_sources: &std::collections::HashSet<PathBuf>,
    svelte5_plus: bool,
) -> Option<CheckDiagnostic> {
    // tsgo emits paths relative to the working directory when the input
    // tsconfig path is itself relative (which it usually is). Absolutize
    // against the workspace root so cache-layout lookups work uniformly.
    //
    // tsgo's relative paths can include `..` segments — e.g. when the
    // overlay tsconfig lives below the workspace, tsgo reports
    // `../../node_modules/.cache/svelte-check-native/svelte/Foo.svelte.svn.ts`.
    // After `workspace.join(raw.file)`, the resulting path is
    // syntactically `/ws/../../node_modules/.cache/.../Foo.svelte.svn.ts`
    // — the `map_data` HashMap key (registered as the canonical cache
    // path) won't lex-match the unnormalised join. Lexically resolve
    // `..` and `.` components so both sides converge.
    let absolute_file = if raw.file.is_absolute() {
        raw.file.clone()
    } else {
        layout.workspace.join(&raw.file)
    };
    let absolute_file = path_utils::lexical_normalise(&absolute_file);
    // Injected kit originals drop before any mapping — see the fn docs.
    if excluded_kit_sources.contains(&absolute_file) {
        return None;
    }
    // The tuple carries `svelte_script_is_ts` out of the overlay arm so
    // the `ts`/`js` label can be decided below without a second
    // `map_data` lookup — only that arm has the snapshot that knows.
    // Upstream reads the span length from the compiler's `~~~` underline
    // and takes 1 when there is none.
    let span = raw.span_length.unwrap_or(1);
    let (source_path, (line, column), (end_line, end_column), svelte_script_is_ts) = match layout
        .original_from_generated(&absolute_file)
    {
        Some(orig) => {
            // For overlay files, require the position to resolve to a
            // verbatim user-source origin OR a token-map entry.
            // Diagnostics against synthesized scaffolding with no map
            // entry (component ctor calls, default-export type,
            // wrapper, void blocks) are dropped — mirrors upstream
            // svelte-check's source-map-driven filter. Without this,
            // bench repos using libraries with complex Prop unions
            // (bits-ui, shadcn-style) surface dozens of false
            // positives against synthesized `new $$_C({...})` sites
            // that upstream silently filters.
            let data = map_data.get(&absolute_file)?;
            // Ignore-region filter: if the diagnostic's overlay byte
            // position falls inside a `/*svn:ignore_start*/…
            // /*svn:ignore_end*/` region, drop it. Mirrors upstream
            // `isInGeneratedCode` at
            // `language-server/src/plugins/typescript/features/
            // utils.ts:102-109`. Wrapping emit-synthesised scaffolding
            // in these markers at emit time lets this filter drop
            // false-positive diagnostics that would otherwise surface
            // on overlay bytes the user never wrote.
            if let Some(offset) = position::overlay_byte_offset(data, raw.line, raw.column) {
                let end = position::overlay_byte_offset(
                    data,
                    raw.line,
                    raw.column.saturating_add(raw.span_length.unwrap_or(0)),
                )
                .unwrap_or(offset);
                if filters::is_in_generated_code(
                    data.overlay_text.get(),
                    offset as usize,
                    end as usize,
                ) {
                    return None;
                }
            }
            // SVELTE-4-COMPAT: drop TS7028 ("Unused label") on the `$`
            // label of a reactive statement — reported under
            // `allowUnusedLabels: false`, but the label is how Svelte 4
            // marks the statement, not one the user jumps to. Mirrors
            // svelte-check's `isUnusedReactiveStatementLabel`, which
            // decides on the overlay's syntax tree; see
            // `filters::is_reactive_statement_label`.
            if raw.code == 7028
                && let Some(offset) = position::overlay_byte_offset(data, raw.line, raw.column)
                && filters::is_reactive_statement_label(
                    data.overlay_text.get(),
                    data.svelte_script_is_ts || data.identity_map,
                    offset,
                )
            {
                return None;
            }
            // Drop TS2554 ("Expected N arguments") when the diagnostic
            // originates inside `__svn_ensure_transition(...)` AND its
            // message describes the 3-argument transition contract. The
            // wrapper synthesises a 2-arg call to the user's transition
            // function; if the user declared the optional 3rd
            // `_context` parameter as required, tsgo fires "Expected 3
            // arguments, but got 2" even though Svelte's runtime
            // supplies the 3rd arg. A transition function with MORE
            // required params ("Expected 4 arguments, …") is a genuine
            // user error and surfaces. Mirrors upstream svelte-check's
            // `expectedTransitionThirdArgument` filter
            // (`language-server/src/plugins/typescript/features/
            // DiagnosticsProvider.ts:663-705`; the typescript-go
            // variant requires a resolved signature with exactly 3
            // non-optional params) — we mirror its
            // no-language-service message-text fallback.
            if raw.code == 2554
                && filters::is_expected_three_arguments_message(&raw.message)
                && let Some(offset) = position::overlay_byte_offset(data, raw.line, raw.column)
                && filters::is_overlay_in_ensure_transition_call(data.overlay_text.get(), offset)
            {
                return None;
            }
            // Message-shape parity with upstream's `mapAndFilterDiagnostics`
            // (Svelte documents only — kit identity-map overlays route
            // through upstream's plain `JSOrTSDocumentSnapshot` conversion,
            // which applies neither adjustment):
            //
            // - `moveBindingErrorMessage`: a TS2322 on our emitted
            //   `inst.$$bindings = 'NAME'` non-bindable-prop check is
            //   rewritten into the user-facing "Cannot use 'bind:' with
            //   this property" hint. The range needs no remap — emit
            //   anchors the assignment to the `bind:NAME` source span.
            // - `adjustIfNecessary`: clarity trailers on TS2345
            //   (ConstructorOfATypedSvelteComponent) and TS1184.
            if !data.identity_map {
                if raw.code == 2322
                    && let Some(offset) = position::overlay_byte_offset(data, raw.line, raw.column)
                    && let Some(rewritten) = filters::move_binding_error_message(
                        data.overlay_text.get(),
                        offset,
                        raw.span_length.unwrap_or(0),
                        &raw.message,
                    )
                {
                    raw.message = rewritten;
                }
                filters::adjust_message_if_necessary(raw.code, &mut raw.message, svelte5_plus);
            }
            // A pug template makes unused-name diagnostics unreliable for
            // the WHOLE file. Our overlay does not consume the pug body, so
            // an import referenced only from pug — `A` in
            // `A(a='{a.toFixed(2)}')` — reads as unused and draws TS6133 or
            // TS6192 on the import line rather than inside the template. The
            // positional pug filter below therefore never sees them.
            //
            // Upstream drops exactly these two for a pug file, in
            // `isNoPugFalsePositive` (`language-server/src/plugins/typescript/
            // features/DiagnosticsProvider.ts:394-401`), whose doc line reads
            // "All diagnostics inside the template tag AND the unused
            // import/variable diagnostics are marked as false positive".
            // Confirmed against `svelte-check` 4.4.6 on a `noUnusedLocals`
            // project: no unused diagnostics on the pug file, reported
            // normally for a non-pug component in the same run.
            //
            // The cost is a genuinely-unused import going unreported in a pug
            // file — the trade upstream already makes, and the one parity
            // requires. 6196 is deliberately absent: upstream lists only
            // NEVER_READ and ALL_IMPORTS_UNUSED.
            if data.pug_template.is_some() && matches!(raw.code, 6133 | 6192) {
                return None;
            }
            // Both ends of the range map through the overlay on their own,
            // as a source-map lookup maps them. An end with no source
            // counterpart leaves the range unresolvable, and upstream
            // drops such a diagnostic just like one whose start is
            // unmapped.
            let mapped = position::translate_position(data, raw.line, raw.column).zip(
                position::translate_position(data, raw.line, raw.column.saturating_add(span)),
            );
            match mapped {
                Some(((mapped_line, mapped_col), (mapped_end_line, mut mapped_end_col))) => {
                    // A range whose end lands on the last character it
                    // covers (the lookup resolves an end position to the
                    // character before it) comes out one short on a single
                    // line; upstream lengthens it back.
                    if mapped_end_line == mapped_line
                        && mapped_end_col >= mapped_col
                        && mapped_end_col - mapped_col + 1 == span
                    {
                        mapped_end_col += 1;
                    }
                    let to_byte = |line: u32, col: u32| {
                        position::position_to_byte(
                            &data.source_line_starts,
                            &data.source_text,
                            line,
                            col,
                        )
                    };
                    // Generated text can sit ahead of the source it stands
                    // for, so an end may resolve before its start. Upstream
                    // turns such a range around
                    // (`swapRangeStartEndIfNecessary`), and so do we when
                    // both ends resolve through copied source text, the
                    // way upstream's source map resolves them.
                    //
                    // Our overlay also anchors some generated text to the
                    // start of the element it belongs to, which upstream's
                    // does not. A range reversed by such an anchor keeps
                    // the compiler's length on the start's line instead.
                    let end_before_start =
                        (mapped_end_line, mapped_end_col) < (mapped_line, mapped_col);
                    let both_copied = end_before_start
                        && position::maps_through_copied_text(data, raw.line, raw.column)
                        && position::maps_through_copied_text(
                            data,
                            raw.line,
                            raw.column.saturating_add(span),
                        );
                    let ((mapped_line, mapped_col), (mapped_end_line, mapped_end_col)) =
                        if both_copied {
                            ((mapped_end_line, mapped_end_col), (mapped_line, mapped_col))
                        } else if end_before_start && data.identity_map {
                            // A Kit file's positions are moved back by the
                            // annotations spliced ahead of them, and upstream
                            // reports the two ends as they come out, also
                            // when the end lands before the start.
                            ((mapped_line, mapped_col), (mapped_end_line, mapped_end_col))
                        } else if end_before_start {
                            (
                                (mapped_line, mapped_col),
                                (mapped_line, mapped_col.saturating_add(span)),
                            )
                        } else {
                            ((mapped_line, mapped_col), (mapped_end_line, mapped_end_col))
                        };
                    // A missing-prop error arrives as an empty range inside a
                    // component's start tag (at the text following the
                    // component name); upstream moves it onto the tag name
                    // (`getNodeIfIsInStartTag`: start tag start + 1 through
                    // the name's end).
                    let ((mapped_line, mapped_col), (mapped_end_line, mapped_end_col)) = if !data
                        .identity_map
                        && (mapped_end_line, mapped_end_col) == (mapped_line, mapped_col)
                        && (matches!(raw.code, 2739 | 2741) || raw.message.contains("'Properties<"))
                        && let Some(byte) = to_byte(mapped_line, mapped_col)
                        && let Some((name_start, name_end)) =
                            filters::start_tag_name_around(&data.source_text, byte)
                    {
                        (
                            position::byte_to_position(
                                &data.source_line_starts,
                                &data.source_text,
                                name_start,
                            ),
                            position::byte_to_position(
                                &data.source_line_starts,
                                &data.source_text,
                                name_end,
                            ),
                        )
                    } else {
                        ((mapped_line, mapped_col), (mapped_end_line, mapped_end_col))
                    };
                    let mapped_byte = || to_byte(mapped_line, mapped_col);
                    let mapped_end_byte = || to_byte(mapped_end_line, mapped_end_col);
                    // Duplicate-key errors (TS1117 / TS2300) on an element's
                    // attribute name are dropped: `<el on:click={fn}
                    // on:click>` (handle and forward) and a spread next to a
                    // named attribute both write the same key twice into the
                    // element's attribute literal. svelte-check decides this
                    // on the Svelte AST at the mapped start, so a duplicate
                    // key inside a `{…}` expression — in markup or in an
                    // attribute value — and every component prop still
                    // surface.
                    if !data.identity_map
                        && (raw.code == 1117 || raw.code == 2300)
                        && let Some(byte) = mapped_byte()
                        && crate::template_nodes::is_element_attribute_name(&data.source_text, byte)
                    {
                        return None;
                    }
                    // "Used before being assigned" (TS2454) on a name the
                    // instance script exports is dropped: an `export let x`
                    // without an initialiser is a prop the parent supplies.
                    // svelte-check compares the source TEXT of the flagged
                    // range with the exported names, so a local variable
                    // that shadows a prop is dropped as well.
                    if !data.identity_map
                        && raw.code == 2454
                        && let Some(byte) = mapped_byte()
                        && let Some(end) = mapped_end_byte()
                        && let Some(text) = data.source_text.get(byte as usize..end as usize)
                        && crate::template_nodes::instance_script_exports(&data.source_text, text)
                    {
                        return None;
                    }
                    // In a pug file every diagnostic inside the template
                    // tag's content is noise: pug is indentation-based
                    // markup the overlay does not model. svelte-check drops
                    // a diagnostic whose start AND end both fall inside the
                    // content range (ends inclusive); the start tag itself
                    // is outside it, so its attributes still check.
                    //
                    // TS6133 / TS6192 are handled separately, above —
                    // those land on the SCRIPT, outside the template, so
                    // this positional check never sees them.
                    if let Some((content_start, content_end)) = data.pug_template
                        && let Some(byte) = mapped_byte()
                        && let Some(end) = mapped_end_byte()
                        && (content_start..=content_end).contains(&byte)
                        && (content_start..=content_end).contains(&end)
                    {
                        return None;
                    }
                    (
                        orig,
                        (mapped_line, mapped_col),
                        (mapped_end_line, mapped_end_col),
                        data.svelte_script_is_ts,
                    )
                }
                // Nothing we copied from the user precedes this position
                // on its overlay line, so it sits in code we generated
                // and has no source counterpart — drop it, as upstream
                // drops a position its source map cannot resolve.
                //
                // A position that follows user text on the same line is
                // not dropped: `translate_position` resolves it to that
                // text, the way a source-map lookup does. Generated code
                // whose diagnostics upstream suppresses must therefore
                // be marked with the ignore markers, as upstream marks
                // it, rather than rely on being unmapped.
                //
                // `SVN_PROBE_MAP_MISS=1` prints what was dropped, which
                // is the first thing to reach for when a diagnostic the
                // compiler produced never reaches the user.
                None => {
                    if std::env::var("SVN_PROBE_MAP_MISS").is_ok() {
                        eprintln!(
                            "[map-miss] code={} sev={:?} file={} line={} col={}",
                            raw.code,
                            raw.severity,
                            absolute_file.display(),
                            raw.line,
                            raw.column
                        );
                    }
                    return None;
                }
            }
        }
        // Not an overlay path. Diagnostics tsgo attributes to the
        // kit-types mirror copies (`<cache>/svelte-kit/types/**`,
        // possible under `skipLibCheck: false`) belong to the user's
        // real `.svelte-kit/types/...` tree — upstream svelte-check
        // reports them there because its program loads the user tree
        // directly. The mirror rewrite never adds or removes lines, so
        // positions pass through unchanged. Nothing here is a
        // `.svelte` file either, so the `ts`/`js` flag goes unread and
        // the extension decides on its own.
        //
        // Upstream reports the range on the start's line, `length`
        // characters on.
        None => {
            let start = (raw.line, raw.column);
            let end = (raw.line, raw.column.saturating_add(span));
            match layout.original_from_kit_types_mirror(&absolute_file) {
                Some(orig) => (orig, start, end, false),
                None => (absolute_file, start, end, false),
            }
        }
    };
    let source = diagnostic_source(&source_path, svelte_script_is_ts);
    Some(CheckDiagnostic {
        source_path,
        line,
        column,
        end_line,
        end_column,
        severity: raw.severity,
        code: DiagnosticCode::Numeric(raw.code),
        message: raw.message,
        source,
        // tsgo doesn't supply doc URLs in its compact output; we'd
        // need a static lookup table per error code to fill these in
        // (typescript.tv has them but mapping isn't 1-to-1). Leave
        // empty for now — IDEs that want links can derive them from
        // the numeric code.
        code_description_url: None,
        position_unknown: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kit_splices_merge_with_later_insertions() {
        // Line 1 already carries a 5-unit splice at column 30; a 3-unit
        // insertion at column 10 moves it to column 33. Line 2 is
        // untouched.
        let text = "0123456789abcdefghijklmnopqrstuvwxyz\nline two\n";
        let merged = add_kit_splices(text, &[(1, 30, 5), (2, 3, 4)], &[(9, "pre".to_string())]);
        assert_eq!(merged, vec![(1, 10, 3), (1, 33, 5), (2, 3, 4)]);
        assert_eq!(
            splice_all(text, &[(9, "pre".to_string())]),
            "012345678pre9abcdefghijklmnopqrstuvwxyz\nline two\n"
        );
    }

    /// tsgo prints a config error inherited through `extends` with no
    /// file or position. svelte-check --tsgo reports it on the project
    /// tsconfig at 1:1 with a one-character range, labelled `js`.
    #[test]
    fn bare_diagnostic_lands_on_the_user_tsconfig_at_one_one() {
        // tsgo 7.1-dev, `contentMappers` in the tsconfig our overlay extends.
        let stdout = "\x1b[91merror\x1b[0m\x1b[90m TS18068: \x1b[0mContent mappers require \
                      the '--runExternalCode' command line flag to be enabled.\n\n\
                      Found 1 error.\n";
        let raws = output::parse(stdout);
        assert_eq!(raws.len(), 1);
        assert!(raws[0].file.as_os_str().is_empty());
        let d = bare_diagnostic(raws[0].clone(), Path::new("/w/tsconfig.json"));
        assert_eq!(d.source_path, Path::new("/w/tsconfig.json"));
        assert_eq!((d.line, d.column, d.end_line, d.end_column), (1, 1, 1, 2));
        assert!(matches!(d.code, DiagnosticCode::Numeric(18068)));
        assert_eq!(
            d.message,
            "Content mappers require the '--runExternalCode' command line flag to be enabled."
        );
        assert_eq!(d.source, DiagnosticSource::Js);
        assert!(d.position_unknown);
    }

    /// svelte-check's overlay inherits a relative `types` entry as
    /// written, so its TS2688 quotes the user's spelling, not the
    /// absolute path our overlay carries.
    #[test]
    fn ts2688_quotes_the_types_entry_as_the_user_wrote_it() {
        let reanchored = vec![
            (
                "/w/.svelte-check/x.d.ts".to_string(),
                "./x.d.ts".to_string(),
            ),
            ("/w/shared/g".to_string(), "../shared/g".to_string()),
        ];
        let mut message = "Cannot find type definition file for '/w/shared/g'.".to_string();
        restore_types_entry_spelling(&mut message, &reanchored);
        assert_eq!(
            message,
            "Cannot find type definition file for '../shared/g'."
        );

        let mut untouched = "Cannot find type definition file for 'node'.".to_string();
        restore_types_entry_spelling(&mut untouched, &reanchored);
        assert_eq!(untouched, "Cannot find type definition file for 'node'.");
    }

    /// The `(ts)` / `(js)` label upstream puts on each diagnostic. A
    /// script file is decided by its extension; a component by its own
    /// `<script>` language, since every component shares one extension.
    #[test]
    fn diagnostic_source_follows_the_file_it_reports_against() {
        let ts = |p: &str, svelte_ts: bool| diagnostic_source(Path::new(p), svelte_ts);

        // Script files: extension decides, and the flag is irrelevant.
        for ext in ["ts", "tsx", "mts", "cts"] {
            assert_eq!(ts(&format!("/w/src/a.{ext}"), false), DiagnosticSource::Ts);
        }
        for ext in ["js", "mjs", "cjs"] {
            assert_eq!(ts(&format!("/w/src/a.{ext}"), true), DiagnosticSource::Js);
        }

        // Components: the script's language decides.
        assert_eq!(ts("/w/src/A.svelte", true), DiagnosticSource::Ts);
        assert_eq!(ts("/w/src/A.svelte", false), DiagnosticSource::Js);

        // Kit files land here by extension too — a `.js` hooks file is
        // `js` even though we always generate a TypeScript overlay for it.
        assert_eq!(ts("/w/src/hooks.server.ts", false), DiagnosticSource::Ts);
        assert_eq!(ts("/w/src/hooks.server.js", true), DiagnosticSource::Js);

        // Anything unrecognised falls back to `js`, as upstream's
        // regex-based check does.
        assert_eq!(ts("/w/src/a.json", false), DiagnosticSource::Js);
        assert_eq!(ts("/w/src/noext", false), DiagnosticSource::Js);
    }
    use std::collections::{HashMap, HashSet};
    // Tests of moved helpers reference them via their new module
    // paths. Pulled in here so the test bodies stay verbatim.
    use crate::filters::is_in_generated_code;
    use crate::path_utils::lexical_normalise;
    use crate::position::{
        byte_to_position, find_tightest_token, overlay_byte_offset, position_to_byte,
        translate_position,
    };

    #[test]
    fn lexical_normalise_resolves_dot_dot_segments() {
        // Common case: workspace.join(rel_with_dotdot) lands a path that
        // syntactically contains `..` and `.` segments — normalise pops
        // them off without touching the filesystem.
        assert_eq!(
            lexical_normalise(Path::new("/ws/foo/../bar/Baz.ts")),
            PathBuf::from("/ws/bar/Baz.ts")
        );
        assert_eq!(
            lexical_normalise(Path::new("/ws/./foo/Bar.ts")),
            PathBuf::from("/ws/foo/Bar.ts")
        );
        // Pop chain shouldn't go past the root.
        assert_eq!(
            lexical_normalise(Path::new("/foo/../../bar/Baz.ts")),
            PathBuf::from("/bar/Baz.ts")
        );
        // Leading `..` chain on a relative path is preserved (no
        // anchor to pop against).
        assert_eq!(
            lexical_normalise(Path::new("../../foo/Bar.ts")),
            PathBuf::from("../../foo/Bar.ts")
        );
        // No-op on already-clean paths.
        assert_eq!(
            lexical_normalise(Path::new("/ws/foo/Bar.ts")),
            PathBuf::from("/ws/foo/Bar.ts")
        );
    }

    #[test]
    fn shim_keeps_fallback_when_asked() {
        let full = resolve_shim_text(true, true);
        assert!(full.contains(FALLBACK_BEGIN));
        assert!(full.contains(FALLBACK_END));
        assert!(full.contains("declare module 'svelte'"));
        assert!(full.contains("declare module 'svelte/elements'"));
        // Core runes must remain.
        assert!(full.contains("$state"));
        assert!(full.contains("function raw<T>(initial: T): T;"));
        assert!(!full.contains("function raw<T>(initial: null): T;"));
        assert!(!full.contains("function raw<T>(initial: undefined): T;"));
    }

    #[test]
    fn shim_strips_fallback_when_real_svelte_present() {
        let stripped = resolve_shim_text(false, true);
        assert!(!stripped.contains("declare module 'svelte'"));
        assert!(!stripped.contains("declare module 'svelte/elements'"));
        // Svelte's installed declarations are authoritative for the
        // complete $state surface, including namespace members.
        assert!(!stripped.contains("declare function $state"));
        assert!(!stripped.contains("declare namespace $state"));
        assert!(!stripped.contains("function raw<T>"));
        // Line count preserved so diagnostic positions in the shim
        // stay stable across the two modes.
        let full_lines = resolve_shim_text(true, true).lines().count();
        let stripped_lines = stripped.lines().count();
        assert_eq!(full_lines, stripped_lines);
    }

    #[test]
    fn shim_strips_svelte_html_when_svelte_ships_its_own() {
        let kept = resolve_shim_text(false, true);
        assert!(kept.contains("declare namespace svelteHTML"));
        let stripped = resolve_shim_text(false, false);
        assert!(!stripped.contains("declare namespace svelteHTML"));
        assert!(!stripped.contains("__svn_SvelteHTMLElements"));
        assert_eq!(kept.lines().count(), stripped.lines().count());
    }

    #[test]
    fn generated_code_follows_upstreams_marker_rule() {
        let text = "a /*svn:ignore_start*/X/*svn:ignore_end*/ b";
        let start = text.find("/*svn:ignore_start").unwrap();
        let x = text.find('X').unwrap();
        let end_marker = text.find("/*svn:ignore_end").unwrap();
        assert!(!is_in_generated_code(text, 0, 1));
        assert!(is_in_generated_code(text, start, start));
        assert!(is_in_generated_code(text, x, x + 1));
        // Starting on the end marker counts only for an empty span.
        assert!(is_in_generated_code(text, end_marker, end_marker));
        assert!(!is_in_generated_code(text, end_marker, end_marker + 1));
        assert!(!is_in_generated_code(text, text.len() - 1, text.len()));
        // An unclosed start marker marks nothing.
        assert!(!is_in_generated_code("/*svn:ignore_start*/x", 20, 21));
    }

    #[test]
    fn overlay_byte_offset_one_based_lines_and_columns() {
        let data = MapData {
            // line 1 = "line1" (5 bytes + newline = 6), line 2 = "line2".
            overlay_line_starts: vec![0, 6, 11],
            overlay_text: "line1\nline2".into(),
            ..Default::default()
        };
        // (1, 1) == byte 0 (start of line 1).
        assert_eq!(overlay_byte_offset(&data, 1, 1), Some(0));
        // (1, 4) == byte 3.
        assert_eq!(overlay_byte_offset(&data, 1, 4), Some(3));
        // (2, 1) == byte 6.
        assert_eq!(overlay_byte_offset(&data, 2, 1), Some(6));
    }

    fn line_maps_for(path: &str, entries: Vec<LineMapEntry>) -> HashMap<PathBuf, MapData> {
        let mut m = HashMap::new();
        m.insert(
            PathBuf::from(path),
            MapData {
                line_map: entries,
                ..Default::default()
            },
        );
        m
    }

    /// Test helper: build a MapData HashMap with a token map and the
    /// overlay/source line-starts indices sized to cover the byte
    /// offsets referenced in the test.
    fn token_maps_for(
        path: &str,
        token_entries: Vec<TokenMapEntry>,
        overlay_line_starts: Vec<u32>,
        source_line_starts: Vec<u32>,
    ) -> HashMap<PathBuf, MapData> {
        let mut m = HashMap::new();
        m.insert(
            PathBuf::from(path),
            MapData {
                token_map: token_entries,
                overlay_line_starts,
                source_line_starts,
                ..Default::default()
            },
        );
        m
    }

    #[test]
    fn overlay_syntax_error_produces_loud_internal_diagnostic() {
        let layout = CacheLayout::for_workspace("/p");
        let gen_path = layout.generated_path(Path::new("/p/src/Foo.svelte"));
        let raw = vec![RawDiagnostic {
            file: gen_path,
            line: 4,
            column: 98,
            severity: Severity::Error,
            code: 1109, // "Expression expected."
            message: "Expression expected.".into(),
            span_length: None,
            chain: Vec::new(),
        }];
        let out = overlay_syntax_failures(&raw, &layout, &std::collections::HashMap::new());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].source_path, Path::new("/p/src/Foo.svelte"));
        assert!(matches!(out[0].severity, Severity::Error));
        assert!(matches!(&out[0].code, DiagnosticCode::Slug(s) if s == "overlay-syntax-error"));
        assert!(out[0].message.contains("TS1109 at overlay 4:98"));
        assert!(
            out[0]
                .message
                .contains("suppresses all semantic diagnostics")
        );
    }

    #[test]
    fn user_diagnostic_count_normalises_dotdot_cache_paths() {
        // tsgo can report a cache file through a `..`-laden relative
        // path; an unnormalised join would never prefix-match the cache
        // root and the diagnostic would wrongly count as the user's.
        let layout = CacheLayout::for_workspace("/p");
        let gen_path = layout.generated_path(Path::new("/p/src/Foo.svelte"));
        let root_rel = gen_path.strip_prefix("/p").unwrap();
        let dotdot_rel = Path::new("src/..").join(root_rel);
        let none = std::collections::HashSet::new();
        assert!(!counts_as_user_diagnostic(&dotdot_rel, &layout, &none));
        assert!(!counts_as_user_diagnostic(&gen_path, &layout, &none));
        assert!(counts_as_user_diagnostic(
            Path::new("src/App.svelte"),
            &layout,
            &none
        ));
    }

    #[test]
    fn user_diagnostic_count_skips_excluded_kit_originals() {
        // Excluded kit originals are dropped by design in mapping, so a
        // run whose only diagnostics sit on them must not trip the
        // all-diagnostics-filtered guard.
        let layout = CacheLayout::for_workspace("/p");
        let excluded: std::collections::HashSet<PathBuf> =
            [PathBuf::from("/p/src/routes/+page.ts")]
                .into_iter()
                .collect();
        assert!(!counts_as_user_diagnostic(
            Path::new("src/routes/../routes/+page.ts"),
            &layout,
            &excluded
        ));
        assert!(counts_as_user_diagnostic(
            Path::new("src/routes/+page.svelte"),
            &layout,
            &excluded
        ));
    }

    #[test]
    fn overlay_syntax_guard_dedupes_and_skips_user_files() {
        let layout = CacheLayout::for_workspace("/p");
        let gen_path = layout.generated_path(Path::new("/p/src/Foo.svelte"));
        let mk = |file: PathBuf, code: u32, severity: Severity| RawDiagnostic {
            file,
            line: 1,
            column: 1,
            severity,
            code,
            message: String::new(),
            span_length: None,
            chain: Vec::new(),
        };
        let raw = vec![
            // Two syntax errors in the same overlay — one guard entry.
            mk(gen_path.clone(), 1109, Severity::Error),
            mk(gen_path.clone(), 1128, Severity::Error),
            // Syntax error in a USER file — the user's own problem,
            // not an internal error.
            mk(PathBuf::from("/p/src/util.ts"), 1109, Severity::Error),
            // Semantic error in the overlay — not a syntax failure.
            mk(gen_path, 2322, Severity::Error),
        ];
        let out = overlay_syntax_failures(&raw, &layout, &std::collections::HashMap::new());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].source_path, Path::new("/p/src/Foo.svelte"));
    }

    #[test]
    fn maps_generated_file_back_to_source_via_line_map() {
        let layout = CacheLayout::for_workspace("/proj");
        let gen_path = "/proj/.svelte-check/svelte/src/Foo.svelte.svn.ts";
        // overlay lines 5..15 map to source lines 1..11.
        let map = line_maps_for(
            gen_path,
            vec![LineMapEntry {
                overlay_start_line: 5,
                overlay_end_line: 15,
                source_start_line: 1,
            }],
        );
        let raw = RawDiagnostic {
            file: PathBuf::from(gen_path),
            line: 10,
            column: 5,
            severity: Severity::Error,
            code: 2322,
            message: "x".to_string(),
            span_length: None,
            chain: Vec::new(),
        };
        let mapped = map_diagnostic(raw, &layout, &map, &HashSet::new(), true).expect("mapped");
        assert_eq!(mapped.source_path, PathBuf::from("/proj/src/Foo.svelte"));
        // overlay line 10 - overlay_start (5) = 5, + source_start (1) = 6.
        assert_eq!(mapped.line, 6);
    }

    #[test]
    fn passes_through_non_generated_files() {
        let layout = CacheLayout::for_workspace("/proj");
        let raw = RawDiagnostic {
            file: PathBuf::from("/proj/src/plain.ts"),
            line: 4,
            column: 1,
            severity: Severity::Error,
            code: 1000,
            message: "x".to_string(),
            span_length: None,
            chain: Vec::new(),
        };
        let mapped =
            map_diagnostic(raw, &layout, &HashMap::new(), &HashSet::new(), true).expect("mapped");
        assert_eq!(mapped.source_path, PathBuf::from("/proj/src/plain.ts"));
        assert_eq!(mapped.line, 4); // no offset applied to non-generated files
    }

    #[test]
    fn diagnostics_on_kit_original_sources_are_dropped() {
        // The overlay tsconfig's `exclude` does not stop
        // import-following: a user file importing the original
        // `+page.ts` directly pulls the untyped source into the
        // program, and tsgo reports diagnostics there (e.g. TS7031 on
        // a destructured `load` arg that only the injected `$types`
        // annotations in our mirror overlay would type). Upstream
        // drops every diagnostic attributed to an injected kit source
        // path (`excludedSourcePaths` in svelte-check's
        // incremental.ts); we must too. Real problems on those files
        // still surface — the typed mirror's diagnostics are
        // attributed to the mirror path and re-map to the original
        // through `original_from_generated`.
        let layout = CacheLayout::for_workspace("/proj");
        let excluded: std::collections::HashSet<PathBuf> =
            [PathBuf::from("/proj/src/routes/foo/+page.ts")].into();
        let raw = |file: &str| RawDiagnostic {
            file: PathBuf::from(file),
            line: 3,
            column: 28,
            severity: Severity::Error,
            code: 7031,
            message: "Binding element 'fetch' implicitly has an 'any' type.".to_string(),
            span_length: Some(5),
            chain: Vec::new(),
        };
        assert!(
            map_diagnostic(
                raw("/proj/src/routes/foo/+page.ts"),
                &layout,
                &HashMap::new(),
                &excluded,
                true
            )
            .is_none(),
            "diagnostics on an injected kit original must drop"
        );
        // tsgo usually reports paths relative to its cwd — the same
        // file must drop after absolutization.
        assert!(
            map_diagnostic(
                raw("src/routes/foo/+page.ts"),
                &layout,
                &HashMap::new(),
                &excluded,
                true
            )
            .is_none(),
            "relative attribution of the same kit original must drop too"
        );
        // A normal user .ts file passes through untouched even with a
        // non-empty excluded set.
        let kept = map_diagnostic(
            raw("/proj/src/lib/util.ts"),
            &layout,
            &HashMap::new(),
            &excluded,
            true,
        )
        .expect("mapped");
        assert_eq!(kept.source_path, PathBuf::from("/proj/src/lib/util.ts"));
        assert_eq!((kept.line, kept.column), (3, 28));
    }

    #[test]
    fn diagnostics_outside_any_mapped_range_are_dropped() {
        // Synthesized lines (header, function wrapper, void block,
        // component ctor scaffolding) have no user-source origin.
        // Dropping mirrors upstream svelte-check's source-map filter.
        let gen_path = "/proj/.svelte-check/svelte/++X.svelte.ts";
        let layout = CacheLayout::for_workspace("/proj");
        let map = line_maps_for(
            gen_path,
            vec![LineMapEntry {
                overlay_start_line: 10,
                overlay_end_line: 20,
                source_start_line: 5,
            }],
        );
        let raw_before = RawDiagnostic {
            file: PathBuf::from(gen_path),
            line: 1,
            column: 1,
            severity: Severity::Error,
            code: 1,
            message: "x".to_string(),
            span_length: None,
            chain: Vec::new(),
        };
        assert!(map_diagnostic(raw_before, &layout, &map, &HashSet::new(), true).is_none());
        let raw_after = RawDiagnostic {
            file: PathBuf::from(gen_path),
            line: 30,
            column: 1,
            severity: Severity::Error,
            code: 1,
            message: "x".to_string(),
            span_length: None,
            chain: Vec::new(),
        };
        assert!(map_diagnostic(raw_after, &layout, &map, &HashSet::new(), true).is_none());
    }

    #[test]
    fn maps_between_multiple_mapped_ranges_uses_matching_range() {
        // Three contiguous source regions map to three overlay regions.
        // A diagnostic inside the second overlay range maps through the
        // second range's source-start, not the first or third.
        let gen_path = "/proj/.svelte-check/svelte/++X.svelte.ts";
        let layout = CacheLayout::for_workspace("/proj");
        let map = line_maps_for(
            gen_path,
            vec![
                LineMapEntry {
                    overlay_start_line: 1,
                    overlay_end_line: 3,
                    source_start_line: 1,
                },
                LineMapEntry {
                    overlay_start_line: 10,
                    overlay_end_line: 20,
                    source_start_line: 50,
                },
                LineMapEntry {
                    overlay_start_line: 30,
                    overlay_end_line: 40,
                    source_start_line: 100,
                },
            ],
        );
        let raw = RawDiagnostic {
            file: PathBuf::from(gen_path),
            line: 15,
            column: 0,
            severity: Severity::Error,
            code: 1,
            message: "x".to_string(),
            span_length: None,
            chain: Vec::new(),
        };
        // 15 is in range [10, 20) — offset 5 from overlay_start (10),
        // applied to source_start (50) = source line 55.
        assert_eq!(
            map_diagnostic(raw, &layout, &map, &HashSet::new(), true)
                .expect("mapped")
                .line,
            55
        );
    }

    #[test]
    fn maps_between_gaps_drops_the_diagnostic() {
        // A diagnostic in the gap between mapped ranges has no
        // user-source origin — drop it (was previously clamped).
        let gen_path = "/proj/.svelte-check/svelte/++X.svelte.ts";
        let layout = CacheLayout::for_workspace("/proj");
        let map = line_maps_for(
            gen_path,
            vec![
                LineMapEntry {
                    overlay_start_line: 1,
                    overlay_end_line: 3,
                    source_start_line: 1,
                },
                LineMapEntry {
                    overlay_start_line: 10,
                    overlay_end_line: 20,
                    source_start_line: 50,
                },
            ],
        );
        let raw = RawDiagnostic {
            file: PathBuf::from(gen_path),
            line: 5, // in the gap between [1,3) and [10,20)
            column: 0,
            severity: Severity::Error,
            code: 1,
            message: "x".to_string(),
            span_length: None,
            chain: Vec::new(),
        };
        assert!(map_diagnostic(raw, &layout, &map, &HashSet::new(), true).is_none());
    }

    #[test]
    fn empty_line_map_passes_line_through() {
        // When a generated file has no line-map entries at all, the
        // mapper falls through to "line stays as tsgo reported it"
        // rather than erroring.
        let gen_path = "/proj/.svelte-check/svelte/src/X.svelte.ts";
        let layout = CacheLayout::for_workspace("/proj");
        let map = line_maps_for(gen_path, Vec::new());
        let raw = RawDiagnostic {
            file: PathBuf::from(gen_path),
            line: 42,
            column: 0,
            severity: Severity::Error,
            code: 1,
            message: "x".to_string(),
            span_length: None,
            chain: Vec::new(),
        };
        let mapped = map_diagnostic(raw, &layout, &map, &HashSet::new(), true);
        // Empty line map for an overlay file now drops the diagnostic
        // entirely (same principle as outside-any-range: no evidence
        // the tsgo diagnostic originated from user source).
        assert!(mapped.is_none());
    }

    #[test]
    fn generated_path_reverse_maps_to_source_even_without_line_map() {
        // The path-reverse mapping is independent of the line map —
        // a file we emitted lives at <cache>/svelte/<rel>/<name>.svelte.ts
        // and reverses to <workspace>/<rel>/<name>.svelte regardless of
        // whether tsgo's diagnostic has a corresponding line-map entry.
        let gen_path = "/proj/.svelte-check/svelte/lib/components/Foo.svelte.ts";
        let layout = CacheLayout::for_workspace("/proj");
        let raw = RawDiagnostic {
            file: PathBuf::from(gen_path),
            line: 1,
            column: 1,
            severity: Severity::Error,
            code: 1,
            message: "x".to_string(),
            span_length: None,
            chain: Vec::new(),
        };
        let mapped = map_diagnostic(raw, &layout, &HashMap::new(), &HashSet::new(), true);
        // Without any line-map entry, diagnostics against an overlay
        // file are dropped — the path-reverse logic itself still
        // works but there's no user-source line to attribute to.
        assert!(mapped.is_none());
    }

    #[test]
    fn column_and_severity_and_code_pass_through_unchanged() {
        // The mapper only rewrites path and line. Column, severity,
        // code, and message must pass through verbatim.
        let gen_path = "/proj/.svelte-check/svelte/src/X.svelte.ts";
        let layout = CacheLayout::for_workspace("/proj");
        let map = line_maps_for(
            gen_path,
            vec![LineMapEntry {
                overlay_start_line: 5,
                overlay_end_line: 15,
                source_start_line: 1,
            }],
        );
        let raw = RawDiagnostic {
            file: PathBuf::from(gen_path),
            line: 7,
            column: 42,
            severity: Severity::Warning,
            code: 2345,
            message: "original message".to_string(),
            span_length: None,
            chain: Vec::new(),
        };
        let mapped = map_diagnostic(raw, &layout, &map, &HashSet::new(), true).expect("mapped");
        assert_eq!(mapped.column, 42);
        assert_eq!(mapped.severity, Severity::Warning);
        assert!(
            matches!(mapped.code, DiagnosticCode::Numeric(2345)),
            "numeric code should survive the mapper unchanged; got {:?}",
            mapped.code
        );
        assert_eq!(mapped.message, "original message");
    }

    #[test]
    fn cache_layout_generated_path_round_trips_through_reverse() {
        // Round-trip: a .svelte path → generated_path → original_from_generated
        // must return the same .svelte path. This is the invariant the
        // diagnostic mapper depends on, exercised here independent of
        // map_diagnostic itself.
        let layout = CacheLayout::for_workspace("/proj");
        let svelte_path = PathBuf::from("/proj/src/lib/components/Button.svelte");
        let generated = layout.generated_path(&svelte_path);
        let back = layout
            .original_from_generated(&generated)
            .expect("reverse mapping must succeed for a path we generated");
        assert_eq!(back, svelte_path);
    }

    #[test]
    fn cache_layout_reverse_rejects_paths_outside_svelte_dir() {
        // Paths that don't live under <cache>/svelte/ aren't ours and
        // should reverse to None — the mapper then skips the rewrite
        // and passes the path through as-is.
        let layout = CacheLayout::for_workspace("/proj");
        assert!(
            layout
                .original_from_generated(Path::new("/proj/src/plain.ts"))
                .is_none()
        );
        assert!(
            layout
                .original_from_generated(Path::new("/elsewhere/X.ts"))
                .is_none()
        );
    }

    #[test]
    fn kit_types_mirror_diagnostics_reattribute_to_user_svelte_kit_path() {
        // With `skipLibCheck: false`, tsgo can report diagnostics
        // (e.g. TS2344 constraint violations) against the kit-types
        // MIRROR copies under `<cache>/svelte-kit/types/`. Upstream
        // svelte-check reports the same diagnostic at the user's
        // `.svelte-kit/types/...` path (it has no mirror), so ours must
        // reverse-map instead of leaking the raw cache path.
        let layout = CacheLayout::for_workspace("/proj");
        let mirror_file = layout
            .kit_types_mirror_dir()
            .join("src/routes/foo/$types.d.ts");
        let raw = RawDiagnostic {
            file: mirror_file,
            line: 12,
            column: 30,
            severity: Severity::Error,
            code: 2344,
            message: "Type 'X' does not satisfy the constraint".to_string(),
            span_length: Some(1),
            chain: Vec::new(),
        };
        let mapped =
            map_diagnostic(raw, &layout, &HashMap::new(), &HashSet::new(), true).expect("mapped");
        assert_eq!(
            mapped.source_path,
            PathBuf::from("/proj/.svelte-kit/types/src/routes/foo/$types.d.ts")
        );
        // The mirror rewrite never adds/removes lines, so positions
        // pass through unchanged.
        assert_eq!((mapped.line, mapped.column), (12, 30));
    }

    // --- TokenMapEntry / translate_position coverage ------------------
    //
    // Sanity-floor tests for the byte-span machinery.
    // Verbatim-block LineMapEntry behavior is tested above;
    // these exercise the token-map path, the fallback chain
    // (token miss → line-map → drop), the "tightest wins" rule, and
    // the helper conversion functions (position_to_byte /
    // byte_to_position) in isolation.

    #[test]
    fn position_to_byte_handles_line_and_column_correctly() {
        // Overlay buffer: "ab\ncd\nef" (lines 1-3). Line starts:
        //   line 1 @ 0, line 2 @ 3, line 3 @ 6, sentinel @ 8.
        let text = "ab\ncd\nef";
        let starts = svn_emit::compute_line_starts(text);
        assert_eq!(starts, vec![0, 3, 6, 8]);
        // (1,1) → byte 0 (line 1 col 1 = first char).
        assert_eq!(position_to_byte(&starts, text, 1, 1), Some(0));
        // (2,1) → byte 3 (first char of line 2).
        assert_eq!(position_to_byte(&starts, text, 2, 1), Some(3));
        // (2,2) → byte 4.
        assert_eq!(position_to_byte(&starts, text, 2, 2), Some(4));
        // Column past end of line clamps within the buffer.
        assert!(position_to_byte(&starts, text, 2, 99).unwrap() <= 8);
        // Line past EOF returns None.
        assert_eq!(position_to_byte(&starts, text, 99, 1), None);
        // Line 0 is invalid (we're 1-based).
        assert_eq!(position_to_byte(&starts, text, 0, 1), None);
    }

    #[test]
    fn position_to_byte_handles_utf16_columns() {
        // `é` is 2 UTF-8 bytes but 1 UTF-16 unit. The 1-based UTF-16
        // column N points at the N-th *char* in the line; conversion
        // returns its starting byte offset.
        // text bytes: c(1) a(1) f(1) é(2) ' '(1) x(1) x(1) = 7 bytes
        let text = "café xx";
        let starts = svn_emit::compute_line_starts(text);
        assert_eq!(position_to_byte(&starts, text, 1, 1), Some(0)); // 'c' — byte 0
        assert_eq!(position_to_byte(&starts, text, 1, 4), Some(3)); // 'é' — byte 3 (after caf)
        assert_eq!(position_to_byte(&starts, text, 1, 5), Some(5)); // ' ' — byte 5 (after é)
        assert_eq!(position_to_byte(&starts, text, 1, 6), Some(6)); // 'x'
        assert_eq!(position_to_byte(&starts, text, 1, 7), Some(7)); // last 'x'

        // Astral char (4-byte UTF-8, 2 UTF-16 units) — `🎉` U+1F389.
        // bytes: 🎉(4) e(1) n(1) d(1) = 7 bytes
        // UTF-16 cols: cols 1-2 cover 🎉, col 3 = 'e', etc.
        let astral = "🎉end";
        let starts = svn_emit::compute_line_starts(astral);
        assert_eq!(position_to_byte(&starts, astral, 1, 1), Some(0)); // 🎉 start
        assert_eq!(position_to_byte(&starts, astral, 1, 3), Some(4)); // 'e' — after 2 UTF-16 units = 4 bytes in
    }

    #[test]
    fn byte_to_position_is_inverse_of_position_to_byte_within_lines() {
        // Round-trip: (line, col) → byte → (line, col). Every position
        // inside a line must round-trip exactly. Tests the buffer
        // "abc\ndef\nghi" (3 lines of 3 chars each).
        let text = "abc\ndef\nghi";
        let starts = svn_emit::compute_line_starts(text);
        for line in 1..=3 {
            for col in 1..=3 {
                let byte = position_to_byte(&starts, text, line, col).unwrap();
                let (l, c) = byte_to_position(&starts, text, byte);
                assert_eq!(
                    (l, c),
                    (line, col),
                    "round-trip failed at line {} col {}: byte {} → ({}, {})",
                    line,
                    col,
                    byte,
                    l,
                    c
                );
            }
        }
    }

    #[test]
    fn byte_to_position_emits_utf16_columns() {
        // Inverse of the position_to_byte UTF-16 test: a byte offset
        // inside / after a multi-byte char must produce a UTF-16
        // column count, not a byte column.
        // text bytes: c(0) a(1) f(2) é=2 bytes (3,4) ' '(5) x(6) x(7)
        let text = "café xx";
        let starts = svn_emit::compute_line_starts(text);
        // Byte 0 = 'c' → col 1 (1-based).
        assert_eq!(byte_to_position(&starts, text, 0), (1, 1));
        // Byte 5 = ' ' → 4 chars consumed (c, a, f, é) → col 5.
        assert_eq!(byte_to_position(&starts, text, 5), (1, 5));
        // Byte 7 = second 'x' (last char start) → 6 chars consumed → col 7.
        assert_eq!(byte_to_position(&starts, text, 7), (1, 7));
    }

    #[test]
    fn find_tightest_token_prefers_smallest_span() {
        // Three nested spans at the same byte: outer [0, 100), middle
        // [10, 50), inner [20, 30). Byte 25 is inside all three.
        // tightest = [20, 30) (width 10).
        let map = vec![
            TokenMapEntry {
                overlay_byte_start: 0,
                overlay_byte_end: 100,
                source_byte_start: 0,
                source_byte_end: 100,
                sourcemap_only: false,
            },
            TokenMapEntry {
                overlay_byte_start: 10,
                overlay_byte_end: 50,
                source_byte_start: 200,
                source_byte_end: 240,
                sourcemap_only: false,
            },
            TokenMapEntry {
                overlay_byte_start: 20,
                overlay_byte_end: 30,
                source_byte_start: 500,
                source_byte_end: 510,
                sourcemap_only: false,
            },
        ];
        let hit = find_tightest_token(&map, 25).expect("hit");
        assert_eq!(hit.overlay_byte_start, 20);
        assert_eq!(hit.source_byte_start, 500);
    }

    #[test]
    fn find_tightest_token_returns_none_when_no_span_contains() {
        let map = vec![TokenMapEntry {
            overlay_byte_start: 10,
            overlay_byte_end: 20,
            source_byte_start: 100,
            source_byte_end: 110,
            sourcemap_only: false,
        }];
        assert!(find_tightest_token(&map, 5).is_none());
        assert!(find_tightest_token(&map, 20).is_none()); // end is exclusive
        assert!(find_tightest_token(&map, 100).is_none());
    }

    #[test]
    fn translate_position_maps_line_and_column_via_token_map() {
        // Overlay buffer "aa\nBBBBBB\ncc" — line 2 is synthesized
        // scaffolding splicing in source bytes [42, 48).
        // Overlay line 2 col 3 = byte 5. That's offset 2 inside the
        // token span [3, 9), so source byte = 42 + 2 = 44.
        // Source buffer "LINE1\nLINE2\nLINE3" — byte 44 would land
        // somewhere mid-line for a larger source; here we use
        // synthetic line-starts for clarity.
        let data = MapData {
            token_map: vec![TokenMapEntry {
                overlay_byte_start: 3,
                overlay_byte_end: 9,
                source_byte_start: 42,
                source_byte_end: 48,
                sourcemap_only: false,
            }],
            // Overlay: "aa\nBBBBBB\ncc" → starts [0, 3, 10, 12].
            overlay_line_starts: vec![0, 3, 10, 12],
            overlay_text: "aa\nBBBBBB\ncc".into(),
            // Source: line 5 starts at byte 40. Byte 44 is line 5 col
            // 5 (0-offset 4 from line start → 1-based col 5). Provide
            // a 60-byte filler text so byte_to_position can count
            // chars between line start and target byte.
            source_line_starts: vec![0, 10, 20, 30, 40, 50, 60],
            source_text: "0123456789".repeat(6).into(),
            ..Default::default()
        };
        // Overlay (line=2, col=3) corresponds to overlay byte 3+2=5.
        let (line, col) = translate_position(&data, 2, 3).expect("mapped");
        // Source byte 44 → line 5 (starts at 40), col 5.
        assert_eq!((line, col), (5, 5));
    }

    #[test]
    fn translate_position_falls_back_to_line_map_on_token_miss() {
        // Token map is empty but line map covers overlay lines 5..15
        // mapping to source lines 1..11. Column must pass through
        // unchanged — verbatim script content emits at the same
        // column in overlay and source.
        let data = MapData {
            line_map: vec![LineMapEntry {
                overlay_start_line: 5,
                overlay_end_line: 15,
                source_start_line: 1,
            }],
            ..Default::default()
        };
        let (line, col) = translate_position(&data, 10, 42).expect("mapped");
        assert_eq!(line, 6); // 10 - 5 + 1
        assert_eq!(col, 42); // unchanged
    }

    #[test]
    fn translate_position_drops_when_neither_map_covers() {
        // A diagnostic that doesn't match a token entry and doesn't
        // fall inside any LineMapEntry range is dropped — matches
        // upstream svelte-check's source-map-driven filter.
        let data = MapData {
            line_map: vec![LineMapEntry {
                overlay_start_line: 5,
                overlay_end_line: 15,
                source_start_line: 1,
            }],
            token_map: vec![TokenMapEntry {
                overlay_byte_start: 0,
                overlay_byte_end: 10,
                source_byte_start: 0,
                source_byte_end: 10,
                sourcemap_only: false,
            }],
            overlay_line_starts: vec![0, 20, 40, 60],
            source_line_starts: vec![0, 20, 40, 60],
            ..Default::default()
        };
        // Line 3 (overlay byte ~40) — outside the token span [0, 10)
        // AND outside the line-map range [5, 15).
        assert!(translate_position(&data, 3, 1).is_none());
    }

    #[test]
    fn map_diagnostic_rewrites_both_line_and_column_via_token_map() {
        // End-to-end through map_diagnostic: given a token hit, the
        // returned CheckDiagnostic must have the mapped line AND the
        // mapped column — not the original tsgo column. Regression
        // guard for the column rewrite introduced in this item.
        let gen_path = "/proj/.svelte-check/svelte/src/X.svelte.ts";
        let layout = CacheLayout::for_workspace("/proj");
        // Overlay line 2 col 3 = byte 5 (see test above). Token span
        // maps to source bytes [42, 48), inside source line 5.
        let mut m = HashMap::new();
        m.insert(
            PathBuf::from(gen_path),
            MapData {
                token_map: vec![TokenMapEntry {
                    overlay_byte_start: 3,
                    overlay_byte_end: 9,
                    source_byte_start: 42,
                    source_byte_end: 48,
                    sourcemap_only: false,
                }],
                overlay_line_starts: vec![0, 3, 10, 12],
                overlay_text: "aa\nBBBBBB\ncc".into(),
                source_line_starts: vec![0, 10, 20, 30, 40, 50, 60],
                source_text: "0123456789".repeat(6).into(),
                ..Default::default()
            },
        );
        let raw = RawDiagnostic {
            file: PathBuf::from(gen_path),
            line: 2,
            column: 3,
            severity: Severity::Error,
            code: 2345,
            message: "mismatch".to_string(),
            span_length: Some(4),
            chain: Vec::new(),
        };
        let mapped = map_diagnostic(raw, &layout, &m, &HashSet::new(), true).expect("mapped");
        assert_eq!(mapped.line, 5, "line must follow the token span");
        assert_eq!(mapped.column, 5, "column must follow the token span");
        assert_eq!(mapped.end_column, 9, "end column = column + span_length");
    }

    fn one_token_overlay(
        overlay_text: &str,
        source_text: &str,
        token: TokenMapEntry,
    ) -> HashMap<PathBuf, MapData> {
        let mut m = HashMap::new();
        m.insert(
            PathBuf::from("/proj/.svelte-check/svelte/src/E.svelte.ts"),
            MapData {
                token_map: vec![token],
                overlay_line_starts: svn_emit::compute_line_starts(overlay_text),
                overlay_text: overlay_text.to_string().into(),
                source_line_starts: svn_emit::compute_line_starts(source_text),
                source_text: source_text.into(),
                ..Default::default()
            },
        );
        m
    }

    fn raw_at(column: u32, code: u32, message: &str, span: u32) -> RawDiagnostic {
        RawDiagnostic {
            file: PathBuf::from("/proj/.svelte-check/svelte/src/E.svelte.ts"),
            line: 1,
            column,
            severity: Severity::Error,
            code,
            message: message.to_string(),
            span_length: Some(span),
            chain: Vec::new(),
        }
    }

    #[test]
    fn range_end_maps_through_the_overlay_on_its_own() {
        // A copied expression `foo.bar` whose diagnostic covers `bar`:
        // the end resolves to the character before it and is lengthened
        // back by one, landing right after `bar` in the source.
        let overlay = "x(foo.bar);";
        let source = "<p>{foo.bar}</p>";
        let m = one_token_overlay(
            overlay,
            source,
            TokenMapEntry {
                overlay_byte_start: 2,
                overlay_byte_end: 9,
                source_byte_start: 4,
                source_byte_end: 11,
                sourcemap_only: false,
            },
        );
        let layout = CacheLayout::for_workspace("/proj");
        let d = map_diagnostic(raw_at(7, 2339, "x", 3), &layout, &m, &HashSet::new(), true)
            .expect("mapped");
        assert_eq!((d.line, d.column, d.end_line, d.end_column), (1, 9, 1, 12));
    }

    #[test]
    fn position_after_text_mapped_inside_a_statement_resolves_to_that_text() {
        // A generated statement anchored to the element start holds a
        // key mapped to its attribute. The end of a diagnostic on the
        // key sits past the key but inside the statement; the closest
        // mapping before it is the key's, not the statement's.
        let overlay = "new C({ \"a\": (v) });";
        let source = "<C a={v} />";
        let mut m = one_token_overlay(
            overlay,
            source,
            TokenMapEntry {
                overlay_byte_start: 8,
                overlay_byte_end: 11,
                source_byte_start: 3,
                source_byte_end: 8,
                sourcemap_only: false,
            },
        );
        if let Some(data) = m.values_mut().next() {
            data.token_map.push(TokenMapEntry {
                overlay_byte_start: 0,
                overlay_byte_end: 20,
                source_byte_start: 0,
                source_byte_end: 1,
                sourcemap_only: false,
            });
        }
        let layout = CacheLayout::for_workspace("/proj");
        let d = map_diagnostic(raw_at(9, 2322, "x", 3), &layout, &m, &HashSet::new(), true)
            .expect("mapped");
        assert_eq!((d.line, d.column, d.end_line, d.end_column), (1, 4, 1, 4));
    }

    #[test]
    fn empty_missing_prop_range_widens_to_the_tag_name() {
        let overlay = "new Comp({ });";
        let source = "<Comp />";
        let m = one_token_overlay(
            overlay,
            source,
            TokenMapEntry {
                overlay_byte_start: 4,
                overlay_byte_end: 8,
                source_byte_start: 1,
                source_byte_end: 2,
                sourcemap_only: false,
            },
        );
        let layout = CacheLayout::for_workspace("/proj");
        let d = map_diagnostic(
            raw_at(5, 2741, "Property 'a' is missing", 4),
            &layout,
            &m,
            &HashSet::new(),
            true,
        )
        .expect("mapped");
        assert_eq!((d.line, d.column, d.end_line, d.end_column), (1, 2, 1, 6));
    }

    #[test]
    fn unused_name_diagnostics_are_dropped_in_a_pug_file() {
        // An import referenced only from a `<template lang="pug">` body
        // reads as unused in our overlay, because the overlay does not
        // consume pug. The resulting TS6133 / TS6192 land on the import
        // line — outside every pug range, so the positional pug filter
        // never sees them. Upstream reports no unused diagnostics at all
        // for a file with a pug template; this drops the family so we
        // match.
        let gen_path = "/proj/.svelte-check/svelte/src/P.svelte.ts";
        let layout = CacheLayout::for_workspace("/proj");
        let mut m = HashMap::new();
        m.insert(
            PathBuf::from(gen_path),
            MapData {
                line_map: vec![LineMapEntry {
                    overlay_start_line: 1,
                    overlay_end_line: 4,
                    source_start_line: 1,
                }],
                overlay_line_starts: vec![0, 10, 20, 30],
                source_line_starts: vec![0, 10, 20, 30],
                overlay_text: "0123456789".repeat(4).into(),
                source_text: "0123456789".repeat(4).into(),
                // A pug container further down the file — deliberately
                // nowhere near the import line the diagnostic sits on.
                pug_template: Some((30, 40)),
                ..Default::default()
            },
        );

        for code in [6133, 6192] {
            let raw = RawDiagnostic {
                file: PathBuf::from(gen_path),
                line: 2,
                column: 4,
                severity: Severity::Hint,
                code,
                message: "unused".to_string(),
                span_length: Some(3),
                chain: Vec::new(),
            };
            assert!(
                map_diagnostic(raw, &layout, &m, &HashSet::new(), true).is_none(),
                "TS{code} must not survive in a file with a pug template",
            );
        }

        // Everything else on the same line still comes through: the
        // suppression is scoped to the unused family, not to the file.
        let real = RawDiagnostic {
            file: PathBuf::from(gen_path),
            line: 2,
            column: 4,
            severity: Severity::Error,
            code: 2322,
            message: "not assignable".to_string(),
            span_length: Some(3),
            chain: Vec::new(),
        };
        assert!(
            map_diagnostic(real, &layout, &m, &HashSet::new(), true).is_some(),
            "a real error outside the pug body must still surface",
        );
    }

    /// Map fixture for the `__svn_ensure_transition` TS2554 filter
    /// tests: an overlay whose only content is the synthetic 2-arg
    /// wrapper call, with a token span on the inner callee so a
    /// non-filtered diagnostic translates to a source position.
    fn ensure_transition_map(gen_path: &str) -> HashMap<PathBuf, MapData> {
        let overlay_text = "__svn_ensure_transition(fly)(__svn_any(), __svn_any());".to_string();
        let source_text = "0123456789fly".to_string();
        let overlay_line_starts = svn_emit::compute_line_starts(&overlay_text);
        let source_line_starts = svn_emit::compute_line_starts(&source_text);
        let mut m = HashMap::new();
        m.insert(
            PathBuf::from(gen_path),
            MapData {
                token_map: vec![TokenMapEntry {
                    // `fly` in the overlay sits at bytes [24, 27).
                    overlay_byte_start: 24,
                    overlay_byte_end: 27,
                    // Maps back to `fly` at source bytes [10, 13).
                    source_byte_start: 10,
                    source_byte_end: 13,
                    sourcemap_only: false,
                }],
                overlay_line_starts,
                source_line_starts,
                overlay_text: overlay_text.into(),
                source_text: source_text.into(),
                ..Default::default()
            },
        );
        m
    }

    #[test]
    fn ts2554_in_ensure_transition_drops_only_the_three_argument_contract() {
        // Upstream's expectedTransitionThirdArgument (typescript-go
        // DiagnosticsProvider.ts:1199-1230) only filters TS2554 when
        // the transition function's signature has exactly 3
        // non-optional params — the `(node, params, options)` runtime
        // contract where Svelte supplies the 3rd arg. A transition
        // function with 4 required params fires a GENUINE arity error
        // that upstream surfaces.
        let gen_path = "/proj/.svelte-check/svelte/src/X.svelte.svn.ts";
        let layout = CacheLayout::for_workspace("/proj");
        let map = ensure_transition_map(gen_path);
        let diag = |message: &str| RawDiagnostic {
            file: PathBuf::from(gen_path),
            line: 1,
            column: 25, // 1-based col of `fly` (byte 24)
            severity: Severity::Error,
            code: 2554,
            message: message.to_string(),
            span_length: Some(3),
            chain: Vec::new(),
        };
        // 3-required-params contract: the synthetic 2-arg call site is
        // the artefact — drop.
        assert!(
            map_diagnostic(
                diag("Expected 3 arguments, but got 2."),
                &layout,
                &map,
                &HashSet::new(),
                true
            )
            .is_none(),
            "the (node, params, options) contract case must stay suppressed"
        );
        // 4-required-params: a real user error upstream reports — keep.
        let kept = map_diagnostic(
            diag("Expected 4 arguments, but got 2."),
            &layout,
            &map,
            &HashSet::new(),
            true,
        );
        assert!(
            kept.is_some(),
            "a transition fn with 4 required params fires a genuine TS2554"
        );
    }

    #[test]
    fn offset_filters_read_emit_space_after_external_import_rewrite() {
        // The external-import rewrite changes specifier byte lengths,
        // so it must never leak into the space the offset-based
        // filters probe. `overlay_disk_text` produces the rewritten
        // text for the cache write; MapData keeps the emit-space text
        // and offsets. tsgo's (line, column) against the disk text
        // resolves identically against the emit-space text because
        // the rewrite preserves line structure.
        let layout = CacheLayout::for_workspace("/ws");
        let emit_text =
            "import { util } from '../../ext/util';\nfunction $$render_0() { ;() => { $: util(); }; }\n"
                .to_string();
        let source_path = PathBuf::from("/ws/src/Foo.svelte");
        let gen_path = layout.generated_path_with_lang(&source_path, true);
        let input = CheckInput {
            source_path,
            source: "".into(),
            generated_ts: emit_text.clone(),
            kit_col_shifts: Vec::new(),
            line_map: Vec::new(),
            token_map: Vec::new(),
            overlay_line_starts: Vec::new(),
            source_line_starts: Vec::new(),
            kind: InputKind::Svelte,
            is_ts_overlay: true,
        };
        let disk = overlay_disk_text(&input, &gen_path, Path::new("/ws"), None)
            .expect("svelte overlays produce a disk text");
        // The specifier resolves outside the workspace, so the disk
        // copy rewrites it — with a different byte length.
        assert_ne!(disk, emit_text);
        assert_ne!(disk.len(), emit_text.len());
        // Invariant the position math relies on: the rewrite never
        // adds or removes lines.
        assert_eq!(disk.lines().count(), emit_text.lines().count());
        // The input's emit text is untouched — MapData is built from
        // it, so every offset consumer stays in emit space.
        assert_eq!(input.generated_ts, emit_text);

        // A TS7028 on the `$:` label AFTER the rewritten import, at
        // the position tsgo reports against the DISK text, must still
        // be recognized by the emit-space filter probe.
        let disk_line2 = disk.lines().nth(1).expect("two lines");
        let dollar_col = disk_line2.find("$:").expect("$: on line 2") as u32 + 1;
        let overlay_line_starts = svn_emit::compute_line_starts(&emit_text);
        let mut m = HashMap::new();
        m.insert(
            gen_path.clone(),
            MapData {
                // Line 2 is verbatim user code — without the filter
                // the diagnostic would map through and surface.
                line_map: vec![LineMapEntry {
                    overlay_start_line: 2,
                    overlay_end_line: 3,
                    source_start_line: 2,
                }],
                overlay_line_starts,
                overlay_text: emit_text.into(),
                ..Default::default()
            },
        );
        let diag = |code: u32| RawDiagnostic {
            file: gen_path.clone(),
            line: 2,
            column: dollar_col,
            severity: Severity::Error,
            code,
            message: "x".to_string(),
            span_length: Some(1),
            chain: Vec::new(),
        };
        assert!(
            map_diagnostic(diag(7028), &layout, &m, &HashSet::new(), true).is_none(),
            "the reactive-label filter must still fire after a length-changing rewrite"
        );
        // Control: a non-filtered code at the same position translates
        // normally, proving the drop above came from the filter.
        let kept = map_diagnostic(diag(2322), &layout, &m, &HashSet::new(), true).expect("mapped");
        assert_eq!((kept.line, kept.column), (2, dollar_col));
    }

    #[test]
    fn ts1117_in_verbatim_user_script_surfaces() {
        // A duplicate quoted object key the USER wrote in their
        // `<script>` block is a genuine error upstream reports —
        // upstream's isNoFalsePositive only filters positions whose
        // Svelte AST node is an Element attribute name, and a
        // script-block position never is. Verbatim script lines are
        // exactly the lines the emit line-map covers, so the filter
        // must not fire there.
        let gen_path = "/proj/.svelte-check/svelte/src/X.svelte.svn.ts";
        let layout = CacheLayout::for_workspace("/proj");
        let overlay_text = "// header\nconst opts = { \"mode\": 1, \"mode\": 2 };\n".to_string();
        let overlay_line_starts = svn_emit::compute_line_starts(&overlay_text);
        // 1-based column of the second `"mode"`'s opening quote.
        let line2 = overlay_text.lines().nth(1).unwrap();
        let column = line2.rfind("\"mode\"").unwrap() as u32 + 1;
        let mut m = HashMap::new();
        m.insert(
            PathBuf::from(gen_path),
            MapData {
                // Verbatim script body: overlay line 2 maps to source
                // line 2 (column passes through unchanged).
                line_map: vec![LineMapEntry {
                    overlay_start_line: 2,
                    overlay_end_line: 3,
                    source_start_line: 2,
                }],
                overlay_line_starts,
                overlay_text: overlay_text.into(),
                ..Default::default()
            },
        );
        let raw = RawDiagnostic {
            file: PathBuf::from(gen_path),
            line: 2,
            column,
            severity: Severity::Error,
            code: 1117,
            message: "An object literal cannot have multiple properties with the same name."
                .to_string(),
            span_length: Some(6),
            chain: Vec::new(),
        };
        let mapped = map_diagnostic(raw, &layout, &m, &HashSet::new(), true)
            .expect("user-code duplicate key must survive the attribute-key filter");
        assert_eq!(mapped.line, 2);
        assert_eq!(mapped.column, column);
    }

    #[test]
    fn ts1117_on_component_prop_key_surfaces() {
        // A component receiving `children` both as an attribute and as
        // implicit body content gets the key twice in its props literal;
        // upstream reports that duplicate (its filter covers element
        // attributes only).
        let gen_path = "/proj/.svelte-check/svelte/src/X.svelte.svn.ts";
        let layout = CacheLayout::for_workspace("/proj");
        let overlay_text = "function $$render() {\n\
             new __svn_C_0({ target: __svn_any(), props: {children: () => 1, \"children\": (c)} });\n}\n"
            .to_string();
        let source_text = "<Comp children={c}>text</Comp>\n".to_string();
        let overlay_line_starts = svn_emit::compute_line_starts(&overlay_text);
        let source_line_starts = svn_emit::compute_line_starts(&source_text);
        let key_start = overlay_text.rfind("\"children\"").unwrap() as u32;
        let src_name_start = source_text.find("children").unwrap() as u32;
        let mut m = HashMap::new();
        m.insert(
            PathBuf::from(gen_path),
            MapData {
                token_map: vec![TokenMapEntry {
                    overlay_byte_start: key_start,
                    overlay_byte_end: key_start + 10,
                    source_byte_start: src_name_start,
                    source_byte_end: src_name_start + 8,
                    sourcemap_only: false,
                }],
                overlay_line_starts,
                source_line_starts,
                overlay_text: overlay_text.clone().into(),
                source_text: source_text.into(),
                ..Default::default()
            },
        );
        let column = key_start - overlay_text.find("new").unwrap() as u32 + 1;
        let raw = RawDiagnostic {
            file: PathBuf::from(gen_path),
            line: 2,
            column,
            severity: Severity::Error,
            code: 1117,
            message: "An object literal cannot have multiple properties with the same name."
                .to_string(),
            span_length: Some(10),
            chain: Vec::new(),
        };
        let mapped = map_diagnostic(raw, &layout, &m, &HashSet::new(), true)
            .expect("duplicate component prop keys are reported");
        assert_eq!(mapped.line, 1);
        assert_eq!(mapped.column, src_name_start + 1);
    }

    #[test]
    fn ts1117_on_synthesized_element_attribute_key_stays_suppressed() {
        // The motivating case for the attribute-key filter: the
        // `<el on:click={fn} on:click>` handle-plus-forward idiom
        // emits duplicate `"on:click"` keys in the synthesized
        // createElement attribute literal. Upstream drops the TS1117
        // because the position's Svelte AST node is an Element
        // attribute name. Our synthesized template lines carry no
        // line-map entry (only token-map spans for spliced names), so
        // the filter applies there.
        let gen_path = "/proj/.svelte-check/svelte/src/X.svelte.svn.ts";
        let layout = CacheLayout::for_workspace("/proj");
        let overlay_text = "function $$render() {\n\
             __svn_createElement(\"button\", {\n\
             \"on:click\": (fn),\n\
             \"on:click\": undefined,\n\
             });\n}\n"
            .to_string();
        let source_text = "<button on:click={fn} on:click>hi</button>\n".to_string();
        let overlay_line_starts = svn_emit::compute_line_starts(&overlay_text);
        let source_line_starts = svn_emit::compute_line_starts(&source_text);
        // The second `"on:click"` key is token-mapped to the second
        // `on:click` attribute name in source (emit's
        // append_with_source on the quoted key) — so WITHOUT the
        // filter the diagnostic would translate and surface.
        let key_start = overlay_text.rfind("\"on:click\"").unwrap() as u32;
        let src_name_start = source_text.rfind("on:click").unwrap() as u32;
        let mut m = HashMap::new();
        m.insert(
            PathBuf::from(gen_path),
            MapData {
                token_map: vec![TokenMapEntry {
                    overlay_byte_start: key_start,
                    overlay_byte_end: key_start + 10,
                    source_byte_start: src_name_start,
                    source_byte_end: src_name_start + 8,
                    sourcemap_only: false,
                }],
                overlay_line_starts,
                source_line_starts,
                overlay_text: overlay_text.into(),
                source_text: source_text.into(),
                ..Default::default()
            },
        );
        let raw = RawDiagnostic {
            file: PathBuf::from(gen_path),
            line: 4,
            column: 1, // opening quote of the duplicate key
            severity: Severity::Error,
            code: 1117,
            message: "An object literal cannot have multiple properties with the same name."
                .to_string(),
            span_length: Some(10),
            chain: Vec::new(),
        };
        assert!(
            map_diagnostic(raw, &layout, &m, &HashSet::new(), true).is_none(),
            "duplicate element-attribute keys are emit artefacts and must stay suppressed"
        );
    }

    #[test]
    fn lazy_text_reads_from_disk_on_first_access_then_caches() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("overlay.svn.ts");
        std::fs::write(&path, "const x: number = 1;\n").unwrap();
        let lazy = LazyText::on_disk(path.clone());
        assert_eq!(lazy.get(), "const x: number = 1;\n");
        // First access latches the text — a later delete can't lose it.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(lazy.get(), "const x: number = 1;\n");
    }

    #[test]
    fn lazy_text_missing_file_yields_empty() {
        let lazy = LazyText::on_disk(PathBuf::from("/nonexistent/overlay.svn.ts"));
        assert_eq!(lazy.get(), "");
    }

    #[test]
    fn emit_space_overlay_text_retains_only_when_rewrite_changed_bytes() {
        // Deliberately nonexistent path: a lazy handle resolves to ""
        // here, a retained emit text resolves to itself — which makes
        // the retention decision observable.
        let gen_path = Path::new("/nonexistent/Foo.svelte.svn.ts");
        // No rewrite ran (the kit kind): disk copy IS the emit
        // text, so lazy reload is emit-space-correct.
        let (t, on_disk) = emit_space_overlay_text("emit".to_string(), None, gen_path);
        assert_eq!((t.get(), on_disk.as_str()), ("", "emit"));
        // No-op rewrite: identical bytes, lazy reload still correct.
        let (t, on_disk) =
            emit_space_overlay_text("emit".to_string(), Some("emit".to_string()), gen_path);
        assert_eq!((t.get(), on_disk.as_str()), ("", "emit"));
        // Rewrite changed bytes: the disk copy is rewrite-space, so
        // the emit text must be retained in memory.
        let (t, on_disk) =
            emit_space_overlay_text("emit".to_string(), Some("rewritten".to_string()), gen_path);
        assert_eq!((t.get(), on_disk.as_str()), ("emit", "rewritten"));
    }

    #[test]
    fn token_maps_for_helper_is_consumed() {
        // Smoke test for the token_maps_for builder the other token
        // tests above rely on indirectly; keeps the helper honest.
        let map = token_maps_for(
            "/proj/.svelte-check/svelte/src/Y.svelte.ts",
            vec![TokenMapEntry {
                overlay_byte_start: 0,
                overlay_byte_end: 1,
                source_byte_start: 0,
                source_byte_end: 1,
                sourcemap_only: false,
            }],
            vec![0, 1],
            vec![0, 1],
        );
        assert_eq!(map.len(), 1);
        let data = map.values().next().unwrap();
        assert_eq!(data.token_map.len(), 1);
        assert_eq!(data.overlay_line_starts.len(), 2);
    }
}
