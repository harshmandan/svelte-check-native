//! No-change short-circuit for the tsgo subprocess.
//!
//! On a fully-warm run, tsgo's own incremental machinery still pays
//! its full config + parse cost before concluding from the buildinfo
//! that nothing needs re-checking — the buildinfo stores file hashes
//! and diagnostics, never ASTs, so a one-shot CLI invocation must
//! rebuild the whole program to validate it (identical behavior in
//! the JS compiler). That floor is ~0.5s on a 1350-component
//! workspace. The only way below it is to not spawn the compiler at
//! all: after a successful run we persist a fingerprint of every
//! input tsgo reads plus the raw diagnostics it printed; the next
//! run recomputes the fingerprint (parallel `stat`, no file reads)
//! and, on an exact match, replays the stored diagnostics into the
//! normal mapping pipeline. Everything downstream of the subprocess
//! (position mapping, filters, output formatting) still runs live.
//!
//! ## What the fingerprint covers, and why each part is load-bearing
//!
//! The invariant: if the fingerprint is unchanged, a real tsgo run
//! would print byte-identical diagnostics. Any input that could
//! change tsgo's output must therefore be visible here. A miss in
//! the CHANGED direction is safe (spurious subprocess run); a miss
//! in the UNCHANGED direction is a wrong result — when in doubt,
//! include more.
//!
//! - **Program files** — every file the last run's tsgo listed
//!   (`--listFiles`: the closure it actually loaded, including
//!   node_modules `.d.ts`), stat-compared by `(mtime, size)`. Catches
//!   edits to any file already in the program.
//! - **Content hashes behind the stats** — a file whose mtime moved
//!   but whose bytes did not still matches: `svelte-kit sync`
//!   rewrites every generated `.svelte-kit/` file on each run with
//!   identical content, and a `sync && check` script would otherwise
//!   never replay. The hash is recorded only when the file still has
//!   the stat it was fingerprinted with, so it always describes the
//!   content tsgo saw. A file rewritten WHILE the compiler runs (a
//!   side process loading the project's Vite config makes SvelteKit
//!   write `.svelte-kit/` again) keeps its place too when its bytes
//!   are the ones hashed before the compiler started: the stored stat
//!   then moves to the new one. Files under `node_modules` get no
//!   hash: nothing rewrites them but an install, which the manifests
//!   below already catch, and they are most of the bytes in a program.
//! - **Include-root directory walks** — the buildinfo only lists
//!   files that EXISTED last run. A newly created file matched by an
//!   include glob joins the program without any listed file
//!   changing, so we walk the non-glob prefix of every `include`
//!   pattern — and the whole of a bare directory entry such as
//!   SvelteKit 3's `"src"`, which TypeScript reads as `src/**/*` —
//!   and stat the remaining non-glob entries directly as files,
//!   collecting `(path, mtime, size)` for every program-candidate
//!   extension. Deletions surface the same way (the walk list
//!   shrinks). Roots whose path contains `node_modules` are walked
//!   fully (that's our own cache tree, re-included explicitly);
//!   elsewhere `node_modules` subdirs are skipped, mirroring
//!   TypeScript's always-on implicit exclusion.
//! - **`files` entries** — statted directly (shim, kit overlays,
//!   generated `.svn.ts` files that emit listed explicitly).
//! - **The overlay tsconfig text** — regenerated every run from the
//!   user's config + discovery output; hashing the exact text
//!   captures include/exclude/paths/rootDirs/files changes,
//!   including additions and removals of `.svelte` sources (they
//!   change the `files` array).
//! - **The user tsconfig `extends` chain** — tsgo re-reads these
//!   files itself at config time; a compiler-option edit changes
//!   diagnostics without touching any program file.
//! - **Ancestor `package.json` / lockfiles** — module RESOLUTION can
//!   change without any previously-loaded file changing (an install
//!   makes a previously-failing import resolve, adding new files to
//!   the program). Every install rewrites the manifest/lockfile, so
//!   their stats are the conservative proxy.
//! - **The compiler binary + flags** — engine path `(mtime, size)`,
//!   the flag-affecting inputs (`include_suggestions`, the
//!   `SVN_TSGO_*` env knobs), and our own crate version (a release
//!   may change what we ask of tsgo).
//!
//! `SVN_DISABLE_REPLAY` (any non-empty value) turns the whole layer
//! off — the safety valve if a fingerprint gap is ever suspected;
//! `--extendedDiagnostics` requests also bypass it (the stored run
//! has no timing block to replay).

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::cache::CacheLayout;
use crate::discovery::TsgoBinary;
use crate::output::RawDiagnostic;

/// Bump when the fingerprint structure or semantics change — a
/// mismatched schema is treated as no cache.
const SCHEMA: u32 = 3;

/// File extensions that can enter a TypeScript program through an
/// include-glob walk. Broader than strictly necessary — extra
/// entries only cause spurious re-runs, never wrong replays.
const PROGRAM_EXTENSIONS: &[&str] = &[
    "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "json", "svelte",
];

#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct FileStat {
    path: String,
    /// Milliseconds since epoch; 0 when the platform gives no mtime.
    mtime_ms: u128,
    size: u64,
    /// Hash of the bytes, filled in when the cache is saved. `None`
    /// while computing a fresh fingerprint, or when the file changed
    /// between being statted and being hashed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content_hash: Option<u64>,
}

impl FileStat {
    /// Does this stored stat describe the file `current` statted now?
    /// Same path and size, and either the same mtime or — when only
    /// the mtime moved — the same bytes.
    fn matches(&self, current: &FileStat) -> bool {
        self.path == current.path
            && self.size == current.size
            && (self.mtime_ms == current.mtime_ms
                || self
                    .content_hash
                    .is_some_and(|h| content_hash(Path::new(&current.path)) == Some(h)))
    }
}

fn stats_match(stored: &[FileStat], current: &[FileStat]) -> bool {
    stored.len() == current.len()
        && stored
            .par_iter()
            .zip(current.par_iter())
            .all(|(s, c)| s.matches(c))
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Fingerprint {
    schema: u32,
    cli_version: String,
    tsgo: FileStat,
    include_suggestions: bool,
    /// Values of the `SVN_TSGO_*` runner knobs — they alter the
    /// spawned command line.
    tsgo_env: Vec<(String, String)>,
    overlay_tsconfig_hash: u64,
    chain: Vec<FileStat>,
    manifests: Vec<FileStat>,
    program: Vec<FileStat>,
    walked: Vec<FileStat>,
}

impl Fingerprint {
    fn matches(&self, current: &Fingerprint) -> bool {
        self.schema == current.schema
            && self.cli_version == current.cli_version
            && self.tsgo.matches(&current.tsgo)
            && self.include_suggestions == current.include_suggestions
            && self.tsgo_env == current.tsgo_env
            && self.overlay_tsconfig_hash == current.overlay_tsconfig_hash
            && stats_match(&self.chain, &current.chain)
            && stats_match(&self.manifests, &current.manifests)
            && stats_match(&self.program, &current.program)
            && stats_match(&self.walked, &current.walked)
    }

    /// Fill in the content hashes before the fingerprint is stored.
    ///
    /// `before` holds the hashes taken before the compiler started, by
    /// path, of the files statted then (everything but `program`). One
    /// of those whose stat moved during the run is stored under its new
    /// stat when its bytes are still the ones hashed before, and with
    /// no hash otherwise, so the next run checks again.
    fn record_content_hashes(&mut self, before: &std::collections::HashMap<String, u64>) {
        for stats in [&mut self.chain, &mut self.manifests, &mut self.walked] {
            stats.par_iter_mut().for_each(|s| {
                if !is_hashed(Path::new(&s.path)) {
                    return;
                }
                let Some(&hash) = before.get(&s.path) else {
                    s.content_hash = hash_if_unchanged(s);
                    return;
                };
                let path = Path::new(&s.path);
                let Some(now) = stat_file(path) else { return };
                if now.mtime_ms == s.mtime_ms && now.size == s.size {
                    s.content_hash = Some(hash);
                } else if content_hash(path) == Some(hash) && stat_file(path).as_ref() == Some(&now)
                {
                    *s = FileStat {
                        content_hash: Some(hash),
                        ..now
                    };
                }
            });
        }
        self.program
            .par_iter_mut()
            .filter(|s| is_hashed(Path::new(&s.path)))
            .for_each(|s| s.content_hash = hash_if_unchanged(s));
    }
}

/// Whether a file's bytes are hashed: not under `node_modules` (see the
/// module docs).
fn is_hashed(path: &Path) -> bool {
    !path.components().any(|c| c.as_os_str() == "node_modules")
}

/// The hash of the file's bytes, when it still has the stat `s` records
/// once they are read: hash first, stat second, so the bytes hashed are
/// the bytes the stat describes.
fn hash_if_unchanged(s: &FileStat) -> Option<u64> {
    let path = Path::new(&s.path);
    let hash = content_hash(path)?;
    stat_file(path)
        .is_some_and(|now| now.mtime_ms == s.mtime_ms && now.size == s.size)
        .then_some(hash)
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ReplayCache {
    fingerprint: Fingerprint,
    diagnostics: Vec<RawDiagnostic>,
}

/// The computed current-state fingerprint plus the cache location.
/// Built once per check run, used for both the load and save side.
pub(crate) struct ReplayContext {
    cache_path: PathBuf,
    fingerprint: Fingerprint,
    /// The previous run's cache, read once.
    previous: Option<ReplayCache>,
    /// Hashes of the fingerprinted files, being taken while the
    /// compiler runs (see [`Self::hash_before_run`]).
    before: Option<std::thread::JoinHandle<std::collections::HashMap<String, u64>>>,
    /// The compiler's build info, which it rewrites as it finishes.
    tsbuildinfo: PathBuf,
}

impl ReplayContext {
    /// Compute the current fingerprint. Returns `None` when replay is
    /// disabled (`SVN_DISABLE_REPLAY`) or extended diagnostics were
    /// requested. Without a previous run the program list is empty, so
    /// the fingerprint cannot match and tsgo runs.
    pub(crate) fn compute(
        layout: &CacheLayout,
        overlay_text: &str,
        user_tsconfig: &Path,
        tsgo: &TsgoBinary,
        include_suggestions: bool,
        extended_diagnostics: bool,
    ) -> Option<Self> {
        if extended_diagnostics {
            return None;
        }
        if std::env::var("SVN_DISABLE_REPLAY").is_ok_and(|v| !v.is_empty()) {
            return None;
        }
        let cache_path = layout.root.join("replay.json");
        let previous = std::fs::read_to_string(&cache_path)
            .ok()
            .and_then(|text| serde_json::from_str::<ReplayCache>(&text).ok());
        let program = previous_program(previous.as_ref());
        let overlay: serde_json::Value = serde_json::from_str(overlay_text).ok()?;
        let walked = walk_include_roots(&overlay, layout);
        let mut hasher = std::hash::DefaultHasher::new();
        overlay_text.hash(&mut hasher);
        let fingerprint = Fingerprint {
            schema: SCHEMA,
            cli_version: env!("CARGO_PKG_VERSION").to_string(),
            tsgo: stat_file(&tsgo.path)?,
            include_suggestions,
            tsgo_env: ["SVN_TSGO_CHECKERS", "SVN_TSGO_SINGLE_THREADED"]
                .iter()
                .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
                .collect(),
            overlay_tsconfig_hash: hasher.finish(),
            chain: chain_stats(user_tsconfig),
            manifests: manifest_stats(&layout.workspace),
            program,
            walked,
        };
        Some(ReplayContext {
            cache_path,
            fingerprint,
            previous,
            before: None,
            tsbuildinfo: layout.tsbuildinfo.clone(),
        })
    }

    /// Start hashing the files statted for the fingerprint. Call when
    /// the compiler is about to run: a hash kept only while the file
    /// still has that stat describes the bytes the compiler is given,
    /// whenever the reading happens.
    pub(crate) fn hash_before_run(&mut self) {
        let stats: Vec<FileStat> = [
            &self.fingerprint.chain,
            &self.fingerprint.manifests,
            &self.fingerprint.walked,
        ]
        .into_iter()
        .flatten()
        .filter(|s| is_hashed(Path::new(&s.path)))
        .map(|s| FileStat {
            path: s.path.clone(),
            mtime_ms: s.mtime_ms,
            size: s.size,
            content_hash: None,
        })
        .collect();
        self.before = std::thread::Builder::new()
            .name("svn-replay-hash".into())
            .spawn(move || {
                stats
                    .par_iter()
                    .filter_map(|s| Some((s.path.clone(), hash_if_unchanged(s)?)))
                    .collect()
            })
            .ok();
    }

    /// Load the persisted cache and return its diagnostics iff the
    /// stored fingerprint matches the freshly computed one.
    /// The saved run's diagnostics and program files, when nothing it
    /// read has changed since.
    pub(crate) fn try_load(&mut self) -> Option<(Vec<RawDiagnostic>, Vec<PathBuf>)> {
        if !self
            .previous
            .as_ref()?
            .fingerprint
            .matches(&self.fingerprint)
        {
            return None;
        }
        let cache = self.previous.take()?;
        let program = cache
            .fingerprint
            .program
            .iter()
            .map(|stat| PathBuf::from(&stat.path))
            .collect();
        Some((cache.diagnostics, program))
    }

    /// Persist this run's diagnostics under the computed fingerprint,
    /// with the program list tsgo just reported. Best-effort: a failed
    /// write only costs the next run its short-circuit.
    pub(crate) fn save(mut self, diagnostics: &[RawDiagnostic], program_files: &[PathBuf]) {
        if program_files.is_empty() {
            return;
        }
        self.fingerprint.program = stat_all(program_files.iter().map(PathBuf::as_path));
        let before = self
            .before
            .take()
            .and_then(|hashing| hashing.join().ok())
            .unwrap_or_default();
        self.fingerprint.record_content_hashes(&before);
        refresh_stat(&mut self.fingerprint.walked, &self.tsbuildinfo);
        let cache = ReplayCache {
            fingerprint: self.fingerprint,
            diagnostics: diagnostics.to_vec(),
        };
        if let Ok(text) = serde_json::to_string(&cache) {
            let _ = crate::cache::write_if_changed(&self.cache_path, &text);
        }
    }
}

/// Replace `path`'s entry in the sorted `stats` with its stat now, with
/// the hash of its bytes when they are hashed. An incremental compiler
/// rewrites its build info as it finishes, after the fingerprint was
/// taken; stored with the stat from before, the next run would find it
/// changed and run the compiler again with nothing changed.
fn refresh_stat(stats: &mut Vec<FileStat>, path: &Path) {
    let key = path.to_string_lossy();
    stats.retain(|s| s.path != key);
    let Some(mut now) = stat_file(path) else {
        return;
    };
    if is_hashed(path) {
        now.content_hash = hash_if_unchanged(&now);
    }
    let at = stats.partition_point(|s| s.path < now.path);
    stats.insert(at, now);
}

fn stat_file(path: &Path) -> Option<FileStat> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);
    Some(FileStat {
        path: path.to_string_lossy().into_owned(),
        mtime_ms,
        size: meta.len(),
        content_hash: None,
    })
}

fn content_hash(path: &Path) -> Option<u64> {
    let bytes = std::fs::read(path).ok()?;
    let mut hasher = std::hash::DefaultHasher::new();
    bytes.hash(&mut hasher);
    Some(hasher.finish())
}

/// Re-stat the program files recorded by the previous run. A listed
/// file that no longer exists drops out of the list, which changes the
/// fingerprint (deletion detected).
fn previous_program(previous: Option<&ReplayCache>) -> Vec<FileStat> {
    let Some(previous) = previous else {
        return Vec::new();
    };
    stat_all(
        previous
            .fingerprint
            .program
            .iter()
            .map(|f| Path::new(&f.path)),
    )
}

fn stat_all<'a>(paths: impl Iterator<Item = &'a Path>) -> Vec<FileStat> {
    let paths: Vec<&Path> = paths.collect();
    let mut stats: Vec<FileStat> = paths.par_iter().filter_map(|p| stat_file(p)).collect();
    stats.sort_by(|a, b| a.path.cmp(&b.path));
    stats
}

fn chain_stats(user_tsconfig: &Path) -> Vec<FileStat> {
    let mut stats: Vec<FileStat> = svn_core::tsconfig::load_chain(user_tsconfig)
        .unwrap_or_default()
        .iter()
        .filter_map(|f| stat_file(&f.path))
        .collect();
    stats.sort_by(|a, b| a.path.cmp(&b.path));
    stats
}

/// `package.json` + lockfiles at the workspace and every ancestor —
/// the conservative signal that module resolution may have changed.
fn manifest_stats(workspace: &Path) -> Vec<FileStat> {
    const NAMES: &[&str] = &[
        "package.json",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "yarn.lock",
        "pnpm-lock.yaml",
        "bun.lock",
        "bun.lockb",
        "deno.lock",
    ];
    let mut stats = Vec::new();
    let mut dir = Some(workspace);
    while let Some(d) = dir {
        for name in NAMES {
            if let Some(s) = stat_file(&d.join(name)) {
                stats.push(s);
            }
        }
        dir = d.parent();
    }
    stats.sort_by(|a, b| a.path.cmp(&b.path));
    stats
}

/// Walk the non-glob prefix of every overlay `include` pattern and
/// stat every program-candidate file underneath, so files CREATED
/// since the last run are detected. Non-glob include entries are
/// statted as files. Roots contained in an already-walked root are
/// skipped.
fn walk_include_roots(overlay: &serde_json::Value, layout: &CacheLayout) -> Vec<FileStat> {
    let Some(includes) = overlay.get("include").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut single_files: Vec<PathBuf> = Vec::new();
    for pat in includes.iter().filter_map(|v| v.as_str()) {
        match glob_prefix(pat) {
            GlobPrefix::Dir(root) => {
                if !roots.iter().any(|r| root.starts_with(r)) {
                    roots.retain(|r| !r.starts_with(&root));
                    roots.push(root);
                }
            }
            GlobPrefix::File(f) => single_files.push(f),
        }
    }
    let mut stats: Vec<FileStat> = roots
        .par_iter()
        .flat_map_iter(|root| {
            // Our cache tree lives under `node_modules/.cache/` and is
            // re-included explicitly, so it walks fully; everywhere
            // else `node_modules` is implicitly excluded by
            // TypeScript regardless of the exclude list. `.git` never
            // contributes program files.
            let walk_node_modules = root.components().any(|c| c.as_os_str() == "node_modules");
            walk_stats(root, walk_node_modules)
        })
        .collect();
    stats.extend(single_files.iter().filter_map(|f| stat_file(f)));
    // The buildinfo itself changes only when the program did, and
    // keying on it covers anything the walk heuristics might miss about
    // tsgo's own view of the program. A run stores it as tsgo left it
    // (see `refresh_stat`).
    stats.extend(stat_file(&layout.tsbuildinfo));
    stats.sort_by(|a, b| a.path.cmp(&b.path));
    stats.dedup();
    stats
}

/// The stat of every program-candidate file under `dir`. Directories
/// are read in parallel: the walk covers the project's sources and our
/// own cache, thousands of files, on every run. Symlinks are neither
/// followed nor listed.
fn walk_stats(dir: &Path, walk_node_modules: bool) -> Vec<FileStat> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut stats = Vec::new();
    let mut subdirs = Vec::new();
    for entry in read.filter_map(Result::ok) {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let name = entry.file_name();
        if file_type.is_dir() {
            if name != ".git" && (walk_node_modules || name != "node_modules") {
                subdirs.push(entry.path());
            }
        } else if file_type.is_file() {
            let path = entry.path();
            if path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| PROGRAM_EXTENSIONS.contains(&ext))
            {
                stats.extend(stat_file(&path));
            }
        }
    }
    let below: Vec<Vec<FileStat>> = subdirs
        .par_iter()
        .map(|dir| walk_stats(dir, walk_node_modules))
        .collect();
    stats.extend(below.into_iter().flatten());
    stats
}

/// Whether the previous run's compiler output still stands: nothing the
/// compiler reads has changed since, judged against the overlay tsconfig
/// that run left in the cache. For a caller that has established its
/// own inputs are unchanged, so that a fresh overlay would be that one.
pub(crate) fn is_current(
    layout: &CacheLayout,
    user_tsconfig: &Path,
    include_suggestions: bool,
) -> bool {
    let Ok(overlay_text) = std::fs::read_to_string(&layout.overlay_tsconfig) else {
        return false;
    };
    let Ok(tsgo) = crate::discover(&layout.workspace) else {
        return false;
    };
    ReplayContext::compute(
        layout,
        &overlay_text,
        user_tsconfig,
        &tsgo,
        include_suggestions,
        false,
    )
    .is_some_and(|ctx| {
        ctx.previous
            .as_ref()
            .is_some_and(|previous| previous.fingerprint.matches(&ctx.fingerprint))
    })
}

enum GlobPrefix {
    Dir(PathBuf),
    File(PathBuf),
}

/// Longest directory prefix of an include pattern before the first
/// glob metacharacter. A pattern without metacharacters is a directory
/// when its last segment has no `.`, `*` or `?` — TypeScript's
/// `isImplicitGlob`, which reads `"src"` as `"src/**/*"` — and a single
/// file otherwise.
fn glob_prefix(pattern: &str) -> GlobPrefix {
    match pattern.find(['*', '?', '{', '[']) {
        None => {
            let last = pattern
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("");
            if last.contains('.') {
                GlobPrefix::File(PathBuf::from(pattern))
            } else {
                GlobPrefix::Dir(PathBuf::from(pattern.trim_end_matches('/')))
            }
        }
        Some(idx) => {
            let prefix = &pattern[..idx];
            let dir = match prefix.rfind('/') {
                Some(slash) => &prefix[..slash],
                None => prefix,
            };
            GlobPrefix::Dir(PathBuf::from(dir))
        }
    }
}

/// A TypeScript 7.1 mode run answered from the previous one.
///
/// The compiler checks the project's own tsconfigs there, so nothing is
/// generated to fingerprint: what the run read is the programs' files
/// (as the compiler listed them), each project's tsconfig chain, the
/// folders its `include` patterns reach (a created or deleted file
/// shows there), the manifests and lockfiles above the workspace, the
/// compiler binary, and whatever else the caller consulted (the files
/// Node loaded for the Svelte config, each place a config was looked
/// for). When all of it is as the stored run left it, that run's
/// results are this run's.
pub mod ts7 {
    use super::*;

    /// Bumped when what is stored changes shape or meaning.
    const SCHEMA: u32 = 1;

    #[derive(serde::Serialize, serde::Deserialize)]
    struct Stored {
        schema: u32,
        /// The invocation: flags, binary, environment.
        key: String,
        tsconfigs: Vec<PathBuf>,
        roots: Roots,
        program: Vec<FileStat>,
        /// A consulted path and its stat, `None` for one that was not
        /// a file: creating it changes the answer.
        consulted: Vec<(PathBuf, Option<FileStat>)>,
        results: serde_json::Value,
    }

    /// What is statted without knowing the programs.
    #[derive(PartialEq, serde::Serialize, serde::Deserialize)]
    struct Roots {
        compiler: Option<FileStat>,
        chains: Vec<FileStat>,
        manifests: Vec<FileStat>,
        walked: Vec<FileStat>,
    }

    /// The run a result is stored for or asked about.
    pub struct Run<'a> {
        /// Where the stored run is kept.
        pub cache_file: &'a Path,
        /// The invocation: flags, binary, environment.
        pub key: &'a str,
        pub workspace: &'a Path,
        pub compiler: &'a TsgoBinary,
    }

    /// The programs' files as they were when the compiler finished,
    /// each with a hash of its bytes unless it is under `node_modules`.
    pub struct Snapshot(Vec<FileStat>);

    /// Stat and hash the programs' files. Call right after the compiler
    /// run, before anything else the run starts can rewrite them
    /// (loading the project's Vite config makes SvelteKit write its
    /// generated types again).
    pub fn snapshot(program_files: &[PathBuf]) -> Snapshot {
        let mut stats: Vec<FileStat> = program_files
            .par_iter()
            .filter_map(|path| {
                let mut stat = stat_file(path)?;
                if is_hashed(path) {
                    stat.content_hash = hash_if_unchanged(&stat);
                }
                Some(stat)
            })
            .collect();
        stats.sort_by(|a, b| a.path.cmp(&b.path));
        stats.dedup_by(|a, b| a.path == b.path);
        Snapshot(stats)
    }

    fn roots(workspace: &Path, tsconfigs: &[PathBuf], compiler: &TsgoBinary) -> Roots {
        let mut chains: Vec<FileStat> = tsconfigs
            .iter()
            .flat_map(|config| chain_stats(config))
            .collect();
        chains.sort_by(|a, b| a.path.cmp(&b.path));
        chains.dedup();
        let mut include_roots: Vec<PathBuf> = Vec::new();
        let mut files: Vec<PathBuf> = Vec::new();
        for config in tsconfigs {
            let chain = svn_core::tsconfig::load_chain(config).unwrap_or_default();
            let config_dir = config.parent().unwrap_or(Path::new(""));
            let include = svn_core::tsconfig::winning_field(&chain, |f| f.include.as_ref());
            // Without `include`, a project is everything below its
            // tsconfig, unless it lists its `files`.
            let has_files =
                svn_core::tsconfig::winning_field(&chain, |f| f.files.as_ref()).is_some();
            let patterns: Vec<PathBuf> = match include {
                Some((file, patterns)) => {
                    let base = file.path.parent().unwrap_or(config_dir);
                    patterns
                        .iter()
                        .map(|pattern| match pattern.strip_prefix("${configDir}") {
                            Some(rest) => config_dir.join(rest.trim_start_matches('/')),
                            None => base.join(pattern.trim_start_matches("./")),
                        })
                        .collect()
                }
                None if has_files => Vec::new(),
                None => vec![config_dir.to_path_buf()],
            };
            for pattern in patterns {
                match glob_prefix(&pattern.to_string_lossy()) {
                    GlobPrefix::Dir(root) => {
                        if !include_roots.iter().any(|r| root.starts_with(r)) {
                            include_roots.retain(|r| !r.starts_with(&root));
                            include_roots.push(root);
                        }
                    }
                    GlobPrefix::File(file) => files.push(file),
                }
            }
        }
        let mut walked: Vec<FileStat> = include_roots
            .par_iter()
            .flat_map_iter(|root| walk_stats(root, false))
            .collect();
        walked.extend(files.iter().filter_map(|f| stat_file(f)));
        // Our own cache sits inside the workspace when there is no
        // `node_modules`; what a run writes there is no input of the
        // next one (the files of it the compiler reads are among the
        // programs' files).
        let own = CacheLayout::for_workspace(workspace).root;
        walked.retain(|stat| !Path::new(&stat.path).starts_with(&own));
        walked.sort_by(|a, b| a.path.cmp(&b.path));
        walked.dedup();
        Roots {
            compiler: stat_file(&compiler.path),
            chains,
            manifests: manifest_stats(workspace),
            walked,
        }
    }

    fn roots_match(stored: &Roots, current: &Roots) -> bool {
        stored.compiler == current.compiler
            && stored.chains == current.chains
            && stored.manifests == current.manifests
            && stats_match(&stored.walked, &current.walked)
    }

    /// The stored run's results, when this run would produce the same.
    pub fn load(run: &Run<'_>) -> Option<serde_json::Value> {
        let stored: Stored = serde_json::from_slice(&std::fs::read(run.cache_file).ok()?).ok()?;
        if stored.schema != SCHEMA || stored.key != run.key {
            return None;
        }
        if !roots_match(
            &stored.roots,
            &roots(run.workspace, &stored.tsconfigs, run.compiler),
        ) {
            return None;
        }
        let program_current = stored
            .program
            .par_iter()
            .all(|then| stat_file(Path::new(&then.path)).is_some_and(|now| then.matches(&now)));
        let consulted_current = stored.consulted.iter().all(|(path, then)| {
            let now = stat_file(path);
            match (then, &now) {
                (None, None) => true,
                (Some(then), Some(now)) => then.mtime_ms == now.mtime_ms && then.size == now.size,
                _ => false,
            }
        });
        (program_current && consulted_current).then_some(stored.results)
    }

    /// Store a finished run. Nothing is stored when a file of the
    /// programs no longer has the bytes the compiler read: its results
    /// would be filed under a state it never checked.
    pub fn save(
        run: &Run<'_>,
        tsconfigs: &[PathBuf],
        snapshot: Snapshot,
        consulted: &[PathBuf],
        results: serde_json::Value,
    ) {
        let mut program = snapshot.0;
        for then in &mut program {
            let path = Path::new(&then.path);
            let Some(mut now) = stat_file(path) else {
                return;
            };
            if now.mtime_ms == then.mtime_ms && now.size == then.size {
                continue;
            }
            // Rewritten since: the same bytes keep it, under its new stat.
            match (then.content_hash, hash_if_unchanged(&now)) {
                (Some(before), Some(after)) if before == after => {
                    now.content_hash = Some(after);
                    *then = now;
                }
                _ => return,
            }
        }
        let mut roots = roots(run.workspace, tsconfigs, run.compiler);
        // A walked file of the programs matches by its bytes too, so a
        // rewrite with the same content (`svelte-kit sync`) is no change.
        for stat in &mut roots.walked {
            if let Ok(at) = program.binary_search_by(|p| p.path.as_str().cmp(stat.path.as_str()))
                && program[at].mtime_ms == stat.mtime_ms
                && program[at].size == stat.size
            {
                stat.content_hash = program[at].content_hash;
            }
        }
        let stored = Stored {
            schema: SCHEMA,
            key: run.key.to_string(),
            tsconfigs: tsconfigs.to_vec(),
            roots,
            program,
            consulted: consulted
                .iter()
                .map(|path| (path.clone(), stat_file(path)))
                .collect(),
            results,
        };
        if let (Some(dir), Ok(json)) = (run.cache_file.parent(), serde_json::to_vec(&stored)) {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(run.cache_file, json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_prefix_splits_at_first_metachar() {
        let GlobPrefix::Dir(d) = glob_prefix("/ws/src/**/*.ts") else {
            panic!("expected dir");
        };
        assert_eq!(d, Path::new("/ws/src"));
        let GlobPrefix::Dir(d) = glob_prefix("/ws/src/routes/[slug]/x.ts") else {
            panic!("expected dir");
        };
        assert_eq!(d, Path::new("/ws/src/routes"));
        let GlobPrefix::File(f) = glob_prefix("/ws/.svelte-kit/ambient.d.ts") else {
            panic!("expected file");
        };
        assert_eq!(f, Path::new("/ws/.svelte-kit/ambient.d.ts"));
        // A bare directory entry (SvelteKit 3's `"include": ["src"]`) is
        // everything under it, so a file created there must be seen.
        let GlobPrefix::Dir(d) = glob_prefix("/ws/src") else {
            panic!("expected dir");
        };
        assert_eq!(d, Path::new("/ws/src"));
        let GlobPrefix::Dir(d) = glob_prefix("/ws/src/") else {
            panic!("expected dir");
        };
        assert_eq!(d, Path::new("/ws/src"));
        let GlobPrefix::File(f) = glob_prefix("/ws/vite.config.ts") else {
            panic!("expected file");
        };
        assert_eq!(f, Path::new("/ws/vite.config.ts"));
    }

    #[test]
    fn file_created_under_a_bare_include_directory_changes_the_walk() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("a.ts"), "export const a = 1;").unwrap();
        let layout = CacheLayout::for_workspace(tmp.path());
        let overlay = serde_json::json!({ "include": [src.to_string_lossy()] });
        let before = walk_include_roots(&overlay, &layout);
        std::fs::write(src.join("b.test.ts"), "export const b: number = '';").unwrap();
        let after = walk_include_roots(&overlay, &layout);
        assert!(!stats_match(&before, &after));
    }

    #[test]
    fn fingerprint_roundtrips_and_detects_change() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("a.ts");
        std::fs::write(&f, "export const a = 1;").unwrap();
        let s1 = stat_file(&f).unwrap();
        let s2 = stat_file(&f).unwrap();
        assert_eq!(s1, s2);
        // A size change is always visible even when mtime granularity
        // hides a same-instant rewrite.
        std::fs::write(&f, "export const a = 12;").unwrap();
        let s3 = stat_file(&f).unwrap();
        assert_ne!(s1, s3);
    }

    /// Sets a file's mtime to `ms` past the epoch, so tests don't
    /// depend on the filesystem's timestamp granularity.
    fn set_mtime(path: &Path, ms: u64) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms))
            .unwrap();
    }

    fn fingerprint_of(path: &Path) -> Fingerprint {
        Fingerprint {
            schema: SCHEMA,
            cli_version: String::new(),
            tsgo: stat_file(path).unwrap(),
            include_suggestions: false,
            tsgo_env: Vec::new(),
            overlay_tsconfig_hash: 0,
            chain: Vec::new(),
            manifests: Vec::new(),
            program: vec![stat_file(path).unwrap()],
            walked: Vec::new(),
        }
    }

    fn recorded(path: &Path) -> FileStat {
        let mut fp = fingerprint_of(path);
        fp.record_content_hashes(&Default::default());
        fp.program.remove(0)
    }

    #[test]
    fn identical_rewrite_still_matches() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("ambient.d.ts");
        std::fs::write(&f, "declare const a: 1;").unwrap();
        set_mtime(&f, 1_000);
        let stored = recorded(&f);
        assert!(stored.content_hash.is_some());

        std::fs::write(&f, "declare const a: 1;").unwrap();
        set_mtime(&f, 2_000);
        assert!(stored.matches(&stat_file(&f).unwrap()));
    }

    #[test]
    fn same_size_different_bytes_does_not_match() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("a.ts");
        std::fs::write(&f, "export const a = 1;").unwrap();
        set_mtime(&f, 1_000);
        let stored = recorded(&f);

        std::fs::write(&f, "export const a = 2;").unwrap();
        set_mtime(&f, 2_000);
        assert!(!stored.matches(&stat_file(&f).unwrap()));
    }

    #[test]
    fn hash_dropped_when_file_changed_after_stat() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("a.ts");
        std::fs::write(&f, "export const a = 1;").unwrap();
        set_mtime(&f, 1_000);
        let mut fp = fingerprint_of(&f);
        // Edited between the stat and the save: the hash would describe
        // bytes the stored mtime never saw.
        std::fs::write(&f, "export const a = 2;").unwrap();
        set_mtime(&f, 2_000);
        fp.record_content_hashes(&Default::default());
        assert_eq!(fp.program[0].content_hash, None);
    }

    #[test]
    fn build_info_is_stored_as_the_compiler_left_it() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("a.ts");
        std::fs::write(&src, "export const a = 1;").unwrap();
        let info = tmp.path().join("tsbuildinfo.json");
        std::fs::write(&info, "{}").unwrap();
        set_mtime(&info, 1_000);
        let mut walked = vec![stat_file(&src).unwrap(), stat_file(&info).unwrap()];
        walked.sort_by(|a, b| a.path.cmp(&b.path));
        // The compiler rewrites it as it finishes.
        std::fs::write(&info, "{\"version\":1}").unwrap();
        set_mtime(&info, 2_000);
        refresh_stat(&mut walked, &info);
        let mut now = vec![stat_file(&src).unwrap(), stat_file(&info).unwrap()];
        now.sort_by(|a, b| a.path.cmp(&b.path));
        assert!(stats_match(&walked, &now));

        // Written for the first time by this run.
        let mut walked = vec![stat_file(&src).unwrap()];
        refresh_stat(&mut walked, &info);
        assert!(stats_match(&walked, &now));
    }

    /// A fingerprint whose only file is one statted before the run.
    fn walked_fingerprint(path: &Path) -> Fingerprint {
        let mut fp = fingerprint_of(path);
        fp.walked = std::mem::take(&mut fp.program);
        fp
    }

    fn hashes_before(fp: &Fingerprint) -> std::collections::HashMap<String, u64> {
        fp.walked
            .iter()
            .filter_map(|s| Some((s.path.clone(), hash_if_unchanged(s)?)))
            .collect()
    }

    #[test]
    fn file_rewritten_with_the_same_bytes_during_the_run_still_matches() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("ambient.d.ts");
        std::fs::write(&f, "declare const a: 1;").unwrap();
        set_mtime(&f, 1_000);
        let mut fp = walked_fingerprint(&f);
        let before = hashes_before(&fp);
        std::fs::write(&f, "declare const a: 1;").unwrap();
        set_mtime(&f, 2_000);
        fp.record_content_hashes(&before);
        assert_eq!(fp.walked[0].mtime_ms, 2_000);
        assert!(fp.walked[0].matches(&stat_file(&f).unwrap()));
    }

    #[test]
    fn file_changed_during_the_run_does_not_match() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("ambient.d.ts");
        std::fs::write(&f, "declare const a: 1;").unwrap();
        set_mtime(&f, 1_000);
        let mut fp = walked_fingerprint(&f);
        let before = hashes_before(&fp);
        std::fs::write(&f, "declare const a: 2;").unwrap();
        set_mtime(&f, 2_000);
        fp.record_content_hashes(&before);
        assert!(!fp.walked[0].matches(&stat_file(&f).unwrap()));
    }

    #[test]
    fn files_under_node_modules_get_no_hash() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("node_modules/pkg");
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("index.d.ts");
        std::fs::write(&f, "export {};").unwrap();
        assert_eq!(recorded(&f).content_hash, None);
    }

    #[test]
    fn missing_file_stats_as_none() {
        assert!(stat_file(Path::new("/nonexistent/replay/probe.ts")).is_none());
    }
}
