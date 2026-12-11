//! A whole run answered from the previous one.
//!
//! When nothing a run reads has changed since the last run, its result
//! is the last run's result, and none of the work between discovery and
//! output needs doing: no component is read, parsed, linted or emitted,
//! and no cache entry is compared. A run stores its diagnostics with
//! the stat of every file it worked from; the next one walks the
//! workspace as usual, stats those files, and prints the stored
//! diagnostics when all of it is as it was.
//!
//! ## What "everything a run reads" is
//!
//! - **The invocation**: this binary (its version and its own stat),
//!   the workspace, the tsconfig, every flag and environment variable
//!   that changes what is checked. One string, the key.
//! - **The discovered files**: every `.svelte`, TS and JS file under
//!   the workspace, as the discovery walk lists them. The lists are
//!   compared whole, so a created, deleted or renamed file is seen, and
//!   each file is statted. A Svelte or Vite config inside the workspace
//!   is one of these files.
//! - **What the compiler reads**: asked of the type check's own replay
//!   fingerprint ([`svn_typecheck::type_check_is_current`]), which
//!   covers the program's files (declaration files in `node_modules`
//!   included), the tsconfig chain, the include roots, the manifests and
//!   lockfiles, and the compiler binary. That fingerprint must be the
//!   one the stored run left: a run with other flags in between
//!   replaces it, and its own would vouch for files this run's results
//!   were never checked against.
//! - **SvelteKit's generated types**: `.svelte-kit/types` is listed and
//!   statted, because the copies of them the compiler reads are only
//!   refreshed by a full run. SvelteKit rewrites these files with the
//!   same bytes whenever it syncs (`svelte-kit sync`, or a run loading
//!   the project's Vite config), so each is stored with a hash of its
//!   bytes too, and a file whose timestamp moved still counts as
//!   unchanged when its bytes are the same.
//! - **Everything else a pass consulted**: the files Node loaded for the
//!   Svelte config and the style preprocessors, each place a config was
//!   looked for (found or not, so a new one is seen), and the files
//!   outside the workspace the import walk read.
//!
//! Installed packages are covered by the manifests and lockfiles, as
//! they are for the type check.
//!
//! ## What is not stored
//!
//! A run is stored only when it can be trusted as an answer to the next
//! one: not when a file changed while it ran (a stat taken afterwards
//! would describe bytes the run never read), except for a generated
//! type rewritten with the bytes it had before the run began, and not
//! when it printed a
//! note about something that may not hold next time (see
//! [`svn_core::notes`]). `SVN_DISABLE_REPLAY` turns this off together
//! with the type check's replay.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Bumped when what is stored changes shape or meaning.
const SCHEMA: u32 = 2;

/// A file's modification time (nanoseconds since the epoch) and size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Stat {
    mtime_ns: u128,
    size: u64,
}

/// The stat of a file; `None` for anything that is not one.
fn stat(path: &Path) -> Option<Stat> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some(Stat {
        mtime_ns,
        size: meta.len(),
    })
}

/// The files the discovery walk found, in its order.
#[derive(Clone, Copy)]
pub(crate) struct Discovered<'a> {
    pub svelte: &'a [PathBuf],
    pub kit: &'a [PathBuf],
    pub scripts: &'a [PathBuf],
}

impl Discovered<'_> {
    fn all(&self) -> impl ParallelIterator<Item = &PathBuf> {
        self.svelte
            .par_iter()
            .chain(self.kit.par_iter())
            .chain(self.scripts.par_iter())
    }
}

/// A finished run's results.
#[derive(Serialize, Deserialize)]
pub(crate) struct Results {
    pub diagnostics: Vec<svn_typecheck::CheckDiagnostic>,
    pub entries: Vec<PathBuf>,
    pub file_order: Vec<PathBuf>,
    /// What the run said on stderr beside them.
    pub notes: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    schema: u32,
    key: String,
    svelte: Vec<PathBuf>,
    kit: Vec<PathBuf>,
    scripts: Vec<PathBuf>,
    /// One per discovered file, in the lists' order.
    discovered_stats: Vec<Option<Stat>>,
    /// The other paths the run consulted, each with its stat then
    /// (`None`: no file there).
    others: Vec<(PathBuf, Option<Stat>)>,
    /// The declaration files under `.svelte-kit/types`, sorted.
    kit_types: Vec<KitType>,
    /// The type check this run's results came with (see
    /// [`type_check_state`]).
    type_check: [Option<Stat>; 2],
    results: Results,
}

/// A declaration file under `.svelte-kit/types`: its stat, and the hash
/// of the bytes that stat describes when they could be read without the
/// file changing meanwhile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct KitType {
    path: PathBuf,
    stat: Stat,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hash: Option<String>,
}

/// The hash of a file's bytes.
fn content_hash(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(blake3::hash(&bytes).to_hex().to_string())
}

/// The hash of the file's bytes when it still has `then` once they are
/// read: hash first, stat second, so the bytes hashed are the bytes the
/// stat describes.
fn hash_if_unchanged(path: &Path, then: Stat) -> Option<String> {
    let hash = content_hash(path)?;
    (stat(path) == Some(then)).then_some(hash)
}

/// The generated types as a run found them before it did anything that
/// can make SvelteKit write them again. Taken on its own thread; see
/// [`snapshot_kit_types`].
pub(crate) struct KitTypesSnapshot(Option<std::thread::JoinHandle<Vec<KitType>>>);

impl KitTypesSnapshot {
    fn join(self) -> Option<Vec<KitType>> {
        self.0?.join().ok()
    }
}

/// Start recording the generated types with their bytes' hashes, so a
/// file SvelteKit rewrites with the same bytes while the run goes on is
/// still one the stored results can vouch for (see [`save`]).
pub(crate) fn snapshot_kit_types(workspace: &Path) -> KitTypesSnapshot {
    let workspace = workspace.to_path_buf();
    KitTypesSnapshot(
        std::thread::Builder::new()
            .name("svn-kit-types-snapshot".into())
            .spawn(move || {
                kit_types(&workspace)
                    .into_par_iter()
                    .map(|(path, stat)| {
                        let hash = hash_if_unchanged(&path, stat);
                        KitType { path, stat, hash }
                    })
                    .collect()
            })
            .ok(),
    )
}

/// Whether the generated types are as they were stored: the same files,
/// each with the same stat, or with the same size and bytes when only
/// its timestamp moved.
fn kit_types_match(stored: &[KitType], current: &[(PathBuf, Stat)]) -> bool {
    stored.len() == current.len()
        && stored
            .par_iter()
            .zip(current.par_iter())
            .all(|(then, (path, now))| {
                then.path == *path
                    && (then.stat == *now
                        || (then.stat.size == now.size
                            && then
                                .hash
                                .as_deref()
                                .is_some_and(|h| content_hash(path).as_deref() == Some(h))))
            })
}

/// The generated types to store for a run that began at `started_ns`,
/// or `None` when one of them changed while it ran. With a snapshot, a
/// file whose timestamp moved is kept when the snapshot found it
/// untouched since before the run began and its bytes are still those;
/// a file that appeared or went away meanwhile is a change.
fn settled_kit_types(
    current: Vec<(PathBuf, Stat)>,
    snapshot: Option<&[KitType]>,
    started_ns: u128,
) -> Option<Vec<KitType>> {
    if let Some(snapshot) = snapshot
        && (snapshot.len() != current.len()
            || snapshot
                .iter()
                .zip(&current)
                .any(|(s, (p, _))| s.path != *p))
    {
        return None;
    }
    current
        .into_par_iter()
        .enumerate()
        .map(|(i, (path, stat))| {
            let before = snapshot.map(|s| &s[i]);
            let hash = if settled_before(stat.mtime_ns, started_ns) {
                before
                    .filter(|b| b.stat == stat)
                    .and_then(|b| b.hash.clone())
            } else {
                let before = before?;
                let hash = before.hash.clone()?;
                if !settled_before(before.stat.mtime_ns, started_ns)
                    || before.stat.size != stat.size
                    || hash_if_unchanged(&path, stat).as_deref() != Some(&hash)
                {
                    return None;
                }
                Some(hash)
            };
            Some(KitType { path, stat, hash })
        })
        .collect()
}

fn cache_file(workspace: &Path) -> PathBuf {
    svn_typecheck::cache::CacheLayout::for_workspace(workspace)
        .root
        .join("run.json")
}

/// The stats of the type check's stored fingerprint and of the overlay
/// tsconfig it was run with. Both are rewritten only when their content
/// changes, so equal stats mean the type check on disk is the one a
/// stored run's results came with, and not one a later run with other
/// flags left there.
fn type_check_state(workspace: &Path) -> [Option<Stat>; 2] {
    let layout = svn_typecheck::cache::CacheLayout::for_workspace(workspace);
    [
        stat(&layout.root.join("replay.json")),
        stat(&layout.overlay_tsconfig),
    ]
}

/// Whether the cache is switched off (`SVN_DISABLE_REPLAY`).
pub(crate) fn disabled() -> bool {
    std::env::var("SVN_DISABLE_REPLAY").is_ok_and(|v| !v.is_empty())
}

/// The key for an invocation: `parts` are the flags and settings that
/// change what a run checks; this binary and the environment variables
/// it and the compiler read are added here.
pub(crate) fn key(parts: &[&str]) -> String {
    let mut hasher = blake3::Hasher::new();
    let mut add = |part: &[u8]| {
        hasher.update(part);
        hasher.update(&[0]);
    };
    add(env!("CARGO_PKG_VERSION").as_bytes());
    // A rebuilt binary of the same version is a different checker.
    let own = std::env::current_exe().ok();
    let own_stat = own.as_deref().and_then(stat);
    add(format!("{own:?} {own_stat:?}").as_bytes());
    for part in parts {
        add(part.as_bytes());
    }
    let mut variables: Vec<(String, String)> = std::env::vars()
        .filter(|(name, _)| {
            name.starts_with("SVN_") || matches!(name.as_str(), "TSGO_BIN" | "GOGC" | "GOMEMLIMIT")
        })
        .collect();
    variables.sort();
    add(format!("{variables:?}").as_bytes());
    hasher.finalize().to_hex().to_string()
}

/// The previous run's results, when this run would produce the same:
/// same invocation, same discovered files, and nothing that run read
/// has changed.
pub(crate) fn load(
    workspace: &Path,
    tsconfig: &Path,
    key: &str,
    discovered: Discovered<'_>,
    include_suggestions: bool,
) -> Option<Results> {
    let bytes = std::fs::read(cache_file(workspace)).ok()?;
    let stored: Stored = serde_json::from_slice(&bytes).ok()?;
    if stored.schema != SCHEMA
        || stored.key != key
        || stored.svelte != discovered.svelte
        || stored.kit != discovered.kit
        || stored.scripts != discovered.scripts
        || stored.type_check != type_check_state(workspace)
        || stored.type_check.contains(&None)
    {
        return None;
    }
    // Our own files first: an edited source is the usual reason a run
    // is not answered from here, and finding it costs a few milliseconds
    // where the compiler's fingerprint costs several times that.
    let current: Vec<Option<Stat>> = discovered.all().map(|path| stat(path)).collect();
    let unchanged = current == stored.discovered_stats
        && stored
            .others
            .par_iter()
            .all(|(path, then)| stat(path) == *then)
        && kit_types_match(&stored.kit_types, &kit_types(workspace))
        && svn_typecheck::type_check_is_current(workspace, tsconfig, include_suggestions);
    unchanged.then_some(stored.results)
}

/// Store a finished run's results for [`load`]. `started` is when the
/// run began, `others` the paths it consulted besides the discovered
/// files and what the compiler reads, and `kit_snapshot` the generated
/// types as the run found them. Nothing is stored when a file changed
/// while the run was going; the caller leaves out a run that
/// printed a passing note (see the module docs). Best effort:
/// a failed write only costs the next run its shortcut.
pub(crate) fn save(
    workspace: &Path,
    key: &str,
    started: SystemTime,
    discovered: Discovered<'_>,
    mut others: Vec<PathBuf>,
    kit_snapshot: KitTypesSnapshot,
    results: Results,
) {
    let started_ns = started
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let settled = |s: &Option<Stat>| s.is_none_or(|s| settled_before(s.mtime_ns, started_ns));
    let discovered_stats: Vec<Option<Stat>> = discovered.all().map(|path| stat(path)).collect();
    others.sort();
    others.dedup();
    let others: Vec<(PathBuf, Option<Stat>)> = others
        .into_par_iter()
        .map(|path| {
            let stat = stat(&path);
            (path, stat)
        })
        .collect();
    if !discovered_stats.iter().all(settled) || !others.iter().all(|(_, s)| settled(s)) {
        return;
    }
    let snapshot = kit_snapshot.join();
    let Some(kit_types) = settled_kit_types(kit_types(workspace), snapshot.as_deref(), started_ns)
    else {
        return;
    };
    let stored = Stored {
        schema: SCHEMA,
        key: key.to_string(),
        svelte: discovered.svelte.to_vec(),
        kit: discovered.kit.to_vec(),
        scripts: discovered.scripts.to_vec(),
        discovered_stats,
        others,
        kit_types,
        type_check: type_check_state(workspace),
        results,
    };
    if let Ok(json) = serde_json::to_vec(&stored) {
        let file = cache_file(workspace);
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, json);
    }
}

/// Whether a file with this modification time was last written before
/// the run began, so that the run read the bytes its stat describes. A
/// whole-second timestamp may come from a filesystem that keeps no
/// finer ones, where a write later in the second the run began in looks
/// the same as one before it: such a file counts as settled only when
/// written in an earlier second.
fn settled_before(mtime_ns: u128, started_ns: u128) -> bool {
    const SECOND: u128 = 1_000_000_000;
    if mtime_ns.is_multiple_of(SECOND) {
        mtime_ns < started_ns - started_ns % SECOND
    } else {
        mtime_ns < started_ns
    }
}

/// Every declaration file under the workspace's `.svelte-kit/types`,
/// with its stat, sorted by path. Empty when there is none.
fn kit_types(workspace: &Path) -> Vec<(PathBuf, Stat)> {
    fn walk(dir: &Path) -> Vec<(PathBuf, Stat)> {
        let Ok(read) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        let mut subdirs = Vec::new();
        for entry in read.filter_map(Result::ok) {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                subdirs.push(entry.path());
            } else if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(".d.ts"))
            {
                let path = entry.path();
                if let Some(stat) = stat(&path) {
                    found.push((path, stat));
                }
            }
        }
        let below: Vec<Vec<(PathBuf, Stat)>> = subdirs.par_iter().map(|dir| walk(dir)).collect();
        found.extend(below.into_iter().flatten());
        found
    }
    let mut found = walk(&workspace.join(".svelte-kit").join("types"));
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]

    use super::*;

    fn set_mtime(path: &Path, secs: u64) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .unwrap();
    }

    fn results() -> Results {
        Results {
            diagnostics: Vec::new(),
            entries: Vec::new(),
            file_order: Vec::new(),
            notes: vec!["a note".to_string()],
        }
    }

    /// A workspace with one component, one config looked for and not
    /// found, and a stored run. The type check's own fingerprint is not
    /// under test here, so `stored_matches` checks our half alone.
    struct Fixture {
        _tmp: tempfile::TempDir,
        workspace: PathBuf,
        component: PathBuf,
        absent_config: PathBuf,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let workspace = dunce::canonicalize(tmp.path()).unwrap();
        let component = workspace.join("App.svelte");
        std::fs::write(&component, "<p>hi</p>").unwrap();
        set_mtime(&component, 1_000);
        let types = workspace.join(".svelte-kit/types/src/routes");
        std::fs::create_dir_all(&types).unwrap();
        std::fs::write(types.join("$types.d.ts"), "export {};").unwrap();
        set_mtime(&types.join("$types.d.ts"), 1_000);
        let absent_config = workspace.join("svelte.config.js");
        Fixture {
            _tmp: tmp,
            workspace,
            component,
            absent_config,
        }
    }

    fn store(fx: &Fixture, started_secs: u64) {
        store_with(fx, started_secs, snapshot_kit_types(&fx.workspace));
    }

    fn store_with(fx: &Fixture, started_secs: u64, kit_snapshot: KitTypesSnapshot) {
        let svelte = vec![fx.component.clone()];
        save(
            &fx.workspace,
            "key",
            SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(started_secs),
            Discovered {
                svelte: &svelte,
                kit: &[],
                scripts: &[],
            },
            vec![fx.absent_config.clone()],
            kit_snapshot,
            results(),
        );
    }

    fn kit_type(fx: &Fixture) -> PathBuf {
        fx.workspace
            .join(".svelte-kit/types/src/routes/$types.d.ts")
    }

    /// Rewrite a file with `bytes`, timestamped `secs`.
    fn rewrite(path: &Path, bytes: &str, secs: u64) {
        std::fs::write(path, bytes).unwrap();
        set_mtime(path, secs);
    }

    /// A snapshot taken now, joined, as a finished thread would hand it
    /// to `save`.
    fn snapshot_now(fx: &Fixture) -> KitTypesSnapshot {
        let taken = snapshot_kit_types(&fx.workspace).join();
        KitTypesSnapshot(Some(std::thread::spawn(move || taken.unwrap())))
    }

    /// Our half of [`load`]: everything but the compiler's fingerprint.
    fn stored_matches(fx: &Fixture, key: &str, svelte: &[PathBuf]) -> bool {
        let Ok(bytes) = std::fs::read(cache_file(&fx.workspace)) else {
            return false;
        };
        let stored: Stored = serde_json::from_slice(&bytes).unwrap();
        stored.key == key
            && stored.svelte == svelte
            && stored.discovered_stats == svelte.iter().map(|p| stat(p)).collect::<Vec<_>>()
            && stored.others.iter().all(|(path, then)| stat(path) == *then)
            && kit_types_match(&stored.kit_types, &kit_types(&fx.workspace))
    }

    #[test]
    fn an_unchanged_workspace_matches_its_stored_run() {
        let fx = fixture();
        store(&fx, 2_000);
        assert!(stored_matches(
            &fx,
            "key",
            std::slice::from_ref(&fx.component)
        ));
        assert!(!stored_matches(
            &fx,
            "other key",
            std::slice::from_ref(&fx.component)
        ));
    }

    #[test]
    fn an_edited_component_does_not_match() {
        let fx = fixture();
        store(&fx, 2_000);
        std::fs::write(&fx.component, "<p>ho</p>").unwrap();
        set_mtime(&fx.component, 3_000);
        assert!(!stored_matches(
            &fx,
            "key",
            std::slice::from_ref(&fx.component)
        ));
    }

    #[test]
    fn a_new_component_does_not_match() {
        let fx = fixture();
        store(&fx, 2_000);
        let other = fx.workspace.join("Other.svelte");
        assert!(!stored_matches(&fx, "key", &[fx.component.clone(), other]));
    }

    #[test]
    fn a_config_created_where_none_was_found_does_not_match() {
        let fx = fixture();
        store(&fx, 2_000);
        std::fs::write(&fx.absent_config, "export default {};").unwrap();
        assert!(!stored_matches(
            &fx,
            "key",
            std::slice::from_ref(&fx.component)
        ));
    }

    #[test]
    fn regenerated_kit_types_do_not_match() {
        let fx = fixture();
        store(&fx, 2_000);
        let types = fx
            .workspace
            .join(".svelte-kit/types/src/routes/$types.d.ts");
        std::fs::write(&types, "export type A = 1;").unwrap();
        assert!(!stored_matches(
            &fx,
            "key",
            std::slice::from_ref(&fx.component)
        ));
    }

    #[test]
    fn kit_types_rewritten_with_the_same_bytes_still_match() {
        let fx = fixture();
        store(&fx, 2_000);
        rewrite(&kit_type(&fx), "export {};", 3_000);
        assert!(stored_matches(
            &fx,
            "key",
            std::slice::from_ref(&fx.component)
        ));
    }

    #[test]
    fn a_run_is_stored_when_kit_types_were_rewritten_with_the_same_bytes_during_it() {
        let fx = fixture();
        let snapshot = snapshot_now(&fx);
        rewrite(&kit_type(&fx), "export {};", 2_500);
        store_with(&fx, 2_000, snapshot);
        assert!(stored_matches(
            &fx,
            "key",
            std::slice::from_ref(&fx.component)
        ));
    }

    #[test]
    fn a_run_is_not_stored_when_kit_types_changed_during_it() {
        let fx = fixture();
        let snapshot = snapshot_now(&fx);
        rewrite(&kit_type(&fx), "export {}; ", 2_500);
        store_with(&fx, 2_000, snapshot);
        assert!(!cache_file(&fx.workspace).exists());
    }

    #[test]
    fn a_run_is_not_stored_when_a_kit_type_appeared_during_it() {
        let fx = fixture();
        let snapshot = snapshot_now(&fx);
        let other = fx.workspace.join(".svelte-kit/types/src/$types.d.ts");
        rewrite(&other, "export {};", 1_000);
        store_with(&fx, 2_000, snapshot);
        assert!(!cache_file(&fx.workspace).exists());
    }

    #[test]
    fn a_kit_type_already_rewritten_when_the_snapshot_was_taken_is_a_change() {
        let fx = fixture();
        // Rewritten after the run began, before the snapshot: the bytes
        // the snapshot hashed may not be the ones the run read.
        rewrite(&kit_type(&fx), "export {};", 2_500);
        let snapshot = snapshot_now(&fx);
        store_with(&fx, 2_000, snapshot);
        assert!(!cache_file(&fx.workspace).exists());
    }

    #[test]
    fn whole_second_timestamps_need_an_earlier_second() {
        const S: u128 = 1_000_000_000;
        assert!(settled_before(5 * S + 1, 5 * S + 2));
        assert!(!settled_before(5 * S + 2, 5 * S + 2));
        assert!(settled_before(4 * S, 5 * S + 2));
        assert!(!settled_before(5 * S, 5 * S + 2));
    }

    #[test]
    fn a_run_is_not_stored_when_a_file_changed_after_it_began() {
        let fx = fixture();
        // The component's timestamp is the second the run began in.
        store(&fx, 1_000);
        assert!(!cache_file(&fx.workspace).exists());
    }
}
