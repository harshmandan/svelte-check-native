//! The places a program's imports are looked for, so that a replayed
//! run notices a module that has since been created there.
//!
//! The compiler lists the files it loaded, not the paths it tried and
//! found nothing at. A file created at one of those changes the result
//! with none of the loaded files changing: a missing module now exists,
//! or `foo.ts` is taken before the `foo/index.ts` used until then. The
//! include walk sees only what is created inside the project's own
//! globs, and an import can lead anywhere.
//!
//! This does not resolve anything. For each import it names the *base*
//! paths the module could be at — `../ext/foo` from a file is one, each
//! target of a matching `paths` entry another — and records what is at
//! a base: the entries beside it that share its name (`foo.ts`,
//! `foo.d.ts`, `foo/`), and inside a directory of that name its index
//! files and `package.json`. Whatever extensions and order the compiler
//! tries, a file that changes its answer changes that list. Recording
//! too much only runs the compiler again. A base in a directory that
//! doesn't exist is recorded as the first directory missing on the way
//! to it: nothing can be created below before that is.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use rayon::prelude::*;
use serde_json::Value;

use crate::path_utils::{lexical_normalise, module_specifiers};

/// What was at each base path, by base.
pub(crate) type Candidates = BTreeMap<PathBuf, Vec<String>>;

/// The overlay tsconfig's settings that send an import elsewhere.
struct Mappings<'a> {
    paths: Vec<(&'a str, Vec<&'a str>)>,
    root_dirs: Vec<PathBuf>,
}

impl<'a> Mappings<'a> {
    /// `config_dir` is what the overlay's relative targets start from.
    fn of(overlay: &'a Value, config_dir: &Path) -> Self {
        let options = overlay.get("compilerOptions");
        let strings = |value: &'a Value| -> Vec<&'a str> {
            value
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect()
        };
        Mappings {
            paths: options
                .and_then(|o| o.get("paths")?.as_object())
                .into_iter()
                .flatten()
                .map(|(pattern, targets)| (pattern.as_str(), strings(targets)))
                .collect(),
            root_dirs: options
                .and_then(|o| o.get("rootDirs"))
                .map(strings)
                .unwrap_or_default()
                .into_iter()
                .map(|dir| lexical_normalise(&config_dir.join(dir)))
                .collect(),
        }
    }
}

/// Every base path the imports of `program_files` could resolve to that
/// `covered` doesn't already watch.
pub(crate) fn bases(
    program_files: &[PathBuf],
    overlay: &Value,
    config_dir: &Path,
    generated: &Path,
    covered: impl Fn(&Path) -> bool + Sync,
) -> BTreeSet<PathBuf> {
    let mappings = Mappings::of(overlay, config_dir);
    let packages = Packages::default();
    // The specifiers of each directory's files: what an import leads to
    // depends on nothing else, and a project repeats most of them.
    let by_directory: HashMap<PathBuf, BTreeSet<String>> = program_files
        .par_iter()
        .filter(|file| file.starts_with(generated) || !in_node_modules(file))
        .filter(|file| file.extension().is_none_or(|ext| ext != "json"))
        .filter_map(|file| {
            let text = std::fs::read_to_string(file).ok()?;
            Some((file.parent()?.to_path_buf(), module_specifiers(file, &text)))
        })
        .fold(
            HashMap::new,
            |mut all: HashMap<_, BTreeSet<_>>, (dir, found)| {
                all.entry(dir).or_default().extend(found);
                all
            },
        )
        .reduce(HashMap::new, |mut all, part| {
            for (dir, found) in part {
                all.entry(dir).or_default().extend(found);
            }
            all
        });
    let found: BTreeSet<PathBuf> = by_directory
        .par_iter()
        .flat_map_iter(|(dir, specifiers)| {
            let mut found = BTreeSet::new();
            for specifier in specifiers {
                add_bases(specifier, dir, &mappings, &packages, &mut found);
            }
            found.retain(|base| !covered(base));
            found
        })
        .collect();
    let mut exists = HashMap::new();
    found
        .iter()
        .map(|base| first_missing(base, &mut exists).to_path_buf())
        .collect()
}

/// `base`, or the first directory that doesn't exist on the way to it.
fn first_missing<'b>(base: &'b Path, exists: &mut HashMap<&'b Path, bool>) -> &'b Path {
    let mut first = base;
    while let Some(dir) = first.parent() {
        if *exists.entry(dir).or_insert_with(|| dir.is_dir()) {
            break;
        }
        first = dir;
    }
    first
}

/// A package's directory and its package.json.
type Package = Option<std::sync::Arc<(PathBuf, Value)>>;

/// The packages looked up so far: most directories share theirs.
#[derive(Default)]
struct Packages {
    /// The package owning a directory.
    own: Mutex<HashMap<PathBuf, Package>>,
    /// Whether a directory exists.
    node_modules: Mutex<HashMap<PathBuf, bool>>,
    /// What is installed at `node_modules/<name>`: `None` when nothing
    /// is, `Some(None)` for a package from outside the repository.
    installed: Mutex<HashMap<PathBuf, Option<Package>>>,
}

/// The entry for `key`, made with `make` when there is none yet. A
/// panic elsewhere leaves the map whole, so a poisoned lock is usable.
fn cached<V: Clone>(
    map: &Mutex<HashMap<PathBuf, V>>,
    key: PathBuf,
    make: impl FnOnce(&Path) -> V,
) -> V {
    let lock = || {
        map.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    if let Some(known) = lock().get(&key) {
        return known.clone();
    }
    let made = make(&key);
    lock().insert(key, made.clone());
    made
}

impl Packages {
    /// The package a file in `dir` belongs to.
    fn own(&self, dir: &Path) -> Package {
        cached(&self.own, dir.to_path_buf(), |dir| {
            dir.ancestors()
                .find(|root| root.join("package.json").is_file())
                .and_then(|root| Some((root.to_path_buf(), read_manifest(root)?).into()))
        })
    }

    /// Package `name` as a file in `dir` finds it, when it is one of the
    /// repository's own: the importing package itself, or a link to
    /// another.
    fn linked(&self, dir: &Path, name: &str) -> Package {
        if let Some(own) = self.own(dir)
            && own.1.get("name").and_then(Value::as_str) == Some(name)
        {
            return Some(own);
        }
        dir.ancestors()
            .map(|dir| dir.join("node_modules"))
            .filter(|dir| cached(&self.node_modules, dir.clone(), Path::is_dir))
            .find_map(|dir| {
                cached(&self.installed, dir.join(name), |package| {
                    if !package.is_dir() {
                        return None;
                    }
                    let root = dunce::canonicalize(package).ok()?;
                    Some((!in_node_modules(&root)).then(|| {
                        let manifest = read_manifest(&root).unwrap_or(Value::Null);
                        (root, manifest).into()
                    }))
                })
            })
            .flatten()
    }
}

fn add_bases(
    specifier: &str,
    dir: &Path,
    mappings: &Mappings<'_>,
    packages: &Packages,
    found: &mut BTreeSet<PathBuf>,
) {
    let relative = matches!(specifier, "." | "..")
        || specifier.starts_with("./")
        || specifier.starts_with("../");
    if relative || Path::new(specifier).is_absolute() {
        let base = lexical_normalise(&dir.join(specifier));
        for root in &mappings.root_dirs {
            if let Ok(below) = base.strip_prefix(root) {
                found.extend(mappings.root_dirs.iter().map(|other| other.join(below)));
            }
        }
        found.insert(base);
        return;
    }
    for (pattern, targets) in &mappings.paths {
        if let Some(star) = match_pattern(pattern, specifier) {
            for target in targets {
                found.insert(lexical_normalise(Path::new(&target.replacen('*', star, 1))));
            }
        }
    }
    if specifier.starts_with('#') {
        if let Some(own) = packages.own(dir) {
            let (root, manifest) = &*own;
            add_targets(root, manifest.get("imports"), specifier, found);
        }
        return;
    }
    // A package: only one linked from elsewhere in the repository. What
    // is installed changes with the manifests and lockfiles.
    let split = specifier
        .match_indices('/')
        .nth(usize::from(specifier.starts_with('@')))
        .map_or(specifier.len(), |(at, _)| at);
    let (name, below) = specifier.split_at(split);
    if let Some(package) = packages.linked(dir, name) {
        let (root, manifest) = &*package;
        found.insert(root.clone());
        found.insert(lexical_normalise(&root.join(below.trim_start_matches('/'))));
        match manifest.get("exports") {
            Some(exports) => {
                add_targets(root, Some(exports), &format!(".{below}"), found);
            }
            None if below.is_empty() => {
                for field in ["types", "typings", "main"] {
                    if let Some(entry) = manifest.get(field).and_then(Value::as_str) {
                        found.insert(lexical_normalise(&root.join(entry)));
                    }
                }
            }
            None => {}
        }
    }
}

/// What `*` stands for when `specifier` matches `pattern`: the empty
/// string for a pattern without one.
fn match_pattern<'s>(pattern: &str, specifier: &'s str) -> Option<&'s str> {
    match pattern.split_once('*') {
        None => (pattern == specifier).then_some(""),
        Some((before, after)) => specifier.strip_prefix(before)?.strip_suffix(after),
    }
}

/// The files a package.json `exports` / `imports` map sends `request`
/// to, under every condition.
fn add_targets(root: &Path, map: Option<&Value>, request: &str, found: &mut BTreeSet<PathBuf>) {
    fn targets(value: &Value, root: &Path, star: &str, found: &mut BTreeSet<PathBuf>) {
        match value {
            Value::String(target) if target.starts_with("./") => {
                found.insert(lexical_normalise(&root.join(target.replace('*', star))));
            }
            Value::Array(all) => all.iter().for_each(|v| targets(v, root, star, found)),
            Value::Object(all) => all.values().for_each(|v| targets(v, root, star, found)),
            _ => {}
        }
    }
    match map {
        Some(Value::Object(entries)) if entries.keys().any(|k| k.starts_with(['.', '#'])) => {
            for (pattern, value) in entries {
                if let Some(star) = match_pattern(pattern, request) {
                    targets(value, root, star, found);
                }
            }
        }
        // The package's one entry, without a `"."` key.
        Some(entry) if request == "." => targets(entry, root, "", found),
        _ => {}
    }
}

fn read_manifest(root: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(root.join("package.json")).ok()?).ok()
}

pub(crate) fn in_node_modules(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str() == "node_modules")
}

/// What is at each of `bases` now.
pub(crate) fn look<'a>(bases: impl Iterator<Item = &'a PathBuf>) -> Candidates {
    let mut by_directory: BTreeMap<&Path, Vec<(&PathBuf, &str)>> = BTreeMap::new();
    for base in bases {
        if let (Some(dir), Some(name)) = (base.parent(), base.file_name().and_then(|n| n.to_str()))
        {
            by_directory.entry(dir).or_default().push((base, name));
        }
    }
    by_directory
        .par_iter()
        .flat_map_iter(|(dir, bases)| {
            let names = names_in(dir);
            bases
                .iter()
                .map(|(base, name)| ((*base).clone(), at_base(base, name, &names)))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn names_in(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect()
}

fn at_base(base: &Path, name: &str, beside: &[String]) -> Vec<String> {
    // `foo.js` is also `foo.ts`, and `foo.css` is `foo.d.css.ts`, so the
    // name counts up to its first dot (after one it starts with).
    let hidden = name.len() - name.trim_start_matches('.').len();
    let stem = name[hidden..]
        .find('.')
        .map_or(name, |dot| &name[..hidden + dot]);
    let mut found: Vec<String> = beside
        .iter()
        .filter(|entry| {
            entry
                .strip_prefix(stem)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        })
        .cloned()
        .collect();
    if beside.iter().any(|entry| entry == name) {
        for entry in names_in(base) {
            if entry.starts_with("index.") {
                found.push(format!("{name}/{entry}"));
            } else if entry == "package.json" {
                // Its contents name the module, so an edit counts too.
                let stat = std::fs::metadata(base.join(&entry))
                    .ok()
                    .map(|m| (m.len(), m.modified().ok().and_then(since_epoch)));
                found.push(format!("{name}/{entry} {stat:?}"));
            }
        }
    }
    found.sort_unstable();
    found
}

fn since_epoch(time: SystemTime) -> Option<u128> {
    Some(time.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_nanos())
}

/// Whether anything at a base was created after `started`: the compiler
/// may have looked before it was there.
pub(crate) fn any_created_since(candidates: &Candidates, started: SystemTime) -> bool {
    candidates.par_iter().any(|(base, entries)| {
        let Some(dir) = base.parent() else {
            return false;
        };
        entries.iter().any(|entry| {
            let path = entry.split_once("package.json ").map_or_else(
                || dir.join(entry),
                |(at, _)| dir.join(at).join("package.json"),
            );
            std::fs::metadata(path)
                .and_then(|m| m.created())
                .is_ok_and(|created| created >= started)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bases_of(specifier: &str, dir: &Path, overlay: &Value) -> Vec<String> {
        let mut found = BTreeSet::new();
        add_bases(
            specifier,
            dir,
            &Mappings::of(overlay, Path::new("/ws")),
            &Packages::default(),
            &mut found,
        );
        found
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    }

    #[cfg(unix)]
    #[test]
    fn an_import_can_lead_to_every_mapped_place() {
        let overlay = serde_json::json!({ "compilerOptions": {
            "paths": { "@x/*": ["/a/*", "/b/*.gen"], "one": ["/c/one.ts"] },
            "rootDirs": ["/ws", "/ws/gen"],
        } });
        let dir = Path::new("/ws/src");
        assert_eq!(
            bases_of("../ext/foo", dir, &overlay),
            ["/ws/ext/foo", "/ws/gen/ext/foo"]
        );
        assert_eq!(bases_of("../../other/x", dir, &overlay), ["/other/x"]);
        assert_eq!(bases_of("@x/y/z", dir, &overlay), ["/a/y/z", "/b/y/z.gen"]);
        assert_eq!(bases_of("one", dir, &overlay), ["/c/one.ts"]);
        assert!(bases_of("two", dir, &overlay).is_empty());
    }

    #[test]
    fn export_targets_are_taken_under_every_condition() {
        let root = Path::new("/pkg");
        let exports = serde_json::json!({
            ".": "./index.js",
            "./*": { "types": "./src/*.ts", "default": ["./dist/*.js"] },
        });
        let targets = |map: &Value, request: &str| {
            let mut found = BTreeSet::new();
            add_targets(root, Some(map), request, &mut found);
            found
        };
        assert_eq!(
            targets(&exports, "./a/b"),
            BTreeSet::from([root.join("src/a/b.ts"), root.join("dist/a/b.js")])
        );
        assert_eq!(
            targets(&serde_json::json!({ "types": "./t.d.ts" }), "."),
            BTreeSet::from([root.join("t.d.ts")])
        );
    }

    #[test]
    fn only_names_an_import_could_mean_are_recorded() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for file in ["foo.ts", "foo.d.ts", "foobar.ts", "other.ts"] {
            std::fs::write(dir.join(file), "").unwrap();
        }
        std::fs::create_dir(dir.join("foo")).unwrap();
        for file in ["index.ts", "deep.ts"] {
            std::fs::write(dir.join("foo").join(file), "").unwrap();
        }
        let base = dir.join("foo");
        assert_eq!(
            look([&base].into_iter())[&base],
            ["foo", "foo.d.ts", "foo.ts", "foo/index.ts"]
        );
        let compiled = dir.join("foo.js");
        assert_eq!(
            look([&compiled].into_iter())[&compiled],
            ["foo", "foo.d.ts", "foo.ts"]
        );
        assert!(!any_created_since(
            &look([&base].into_iter()),
            SystemTime::now() + std::time::Duration::from_secs(5)
        ));
        assert!(any_created_since(
            &look([&base].into_iter()),
            SystemTime::UNIX_EPOCH
        ));
    }
}
