//! Components the program reaches outside the checked workspace.
//!
//! In a monorepo an app imports components from its sibling packages:
//! through a package's `exports` (`@repo/ui/link-list` →
//! `./src/LinkList.svelte`), by a relative path out of the app, or
//! through a `.ts` barrel (`export { default as LinkList } from
//! './LinkList.svelte'`). The default `svelte-check` engine types all of
//! them: its module host answers for a `X.d.svelte.ts` beside every
//! `X.svelte` the compiler looks at, unless a `X.svelte.d.ts` or a real
//! `X.d.svelte.ts` is there (language-server `svelte-sys.ts`), and serves
//! the component's svelte2tsx output for it. The compiler resolves with
//! the project's own options, so its own export conditions decide.
//!
//! `--tsgo` only generates types for the workspace's own components, so
//! the `exports` import is TS2307 (the specifier doesn't end in
//! `.svelte`, so svelte's `*.svelte` wildcard can't take it) and the
//! other two are typed `any` by the wildcard.
//!
//! This walks the program's imports from the workspace's files, the way
//! the compiler follows them, and returns the components it reaches that
//! have no overlay yet: outside the workspace, or in `node_modules`.
//! The caller prepares them like the workspace's components that are out
//! of the tsconfig's scope — overlay written, nothing reported, nothing
//! counted — and reaches them the way `design/external_components/`
//! locks: the directories outside the workspace are reached through one
//! `rootDirs` pair above them (`design/external_same_path/`), and each
//! package specifier gets an exact `paths` entry.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_resolver::{
    ResolveOptions, Resolver, TsconfigDiscovery, TsconfigOptions, TsconfigReferences,
};
use oxc_span::SourceType;
use rayon::prelude::*;
use svn_core::tsconfig::ModuleResolution;

use crate::missing_svelte_imports::normalise;
use crate::svelte_refs::{self, Specifiers};

/// What [`external_components`] found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ExternalComponents {
    /// The components, in a stable order.
    pub components: Vec<PathBuf>,
    /// Directories outside the workspace that hold them, none inside
    /// another: each one's package directory, or its own directory when
    /// that package directory contains the workspace.
    pub roots: Vec<PathBuf>,
    /// Package specifiers that resolve to one of them, with the file:
    /// the `paths` entries that reach it. A specifier that resolves to
    /// different files from different importers is left out.
    pub aliases: Vec<(String, PathBuf)>,
    /// For components outside the workspace (and outside
    /// `node_modules`), the package specifiers they import that resolve
    /// into their own package, each with the relative path it resolves
    /// to from the component's directory. The overlay sits in the
    /// cache, where a package's `imports` map and references to itself
    /// would be looked up in the wrong `package.json`; a relative path
    /// reaches the same file through the root's `rootDirs` pair.
    pub import_rewrites: Vec<(PathBuf, Vec<(String, String)>)>,
    /// Every file the walk read or probed beyond the entries it was
    /// given, outside `node_modules`: what the result depends on besides
    /// those entries and the installed packages.
    pub read: Vec<PathBuf>,
}

/// Follow the imports of `entries` — the workspace's components and
/// TS/JS modules in the program, each with the specifiers it imports
/// ([`component_specifiers`], [`module_specifiers`]) — through every
/// module they reach, and return the components that are not in `known`
/// (the components that already have overlays). `workspace` must be
/// canonical, as the run's is. `allow_js` is the program's `allowJs`:
/// without it the compiler leaves JavaScript modules out, and their
/// imports with them.
///
/// `listed` are components outside the workspace that the tsconfig's
/// `files` names. The default engine checks them like any file of the
/// project; `--tsgo` points the entry at a generated file it never
/// writes and fails. They are taken whether or not anything imports
/// them, and walked like the rest. The caller lists their declarations
/// in the overlay's `files`, so they are checked and reported.
pub fn external_components(
    workspace: &Path,
    tsconfig: &Path,
    entries: Vec<(PathBuf, Vec<String>)>,
    known: &[PathBuf],
    listed: &[PathBuf],
    allow_js: bool,
) -> ExternalComponents {
    external_components_sharing(workspace, tsconfig, entries, known, listed, allow_js, None)
}

/// [`external_components`], reading the disk through the cache
/// `sharing` has already filled: the two resolve differently but look
/// at the same directories and `package.json` files.
pub fn external_components_sharing(
    workspace: &Path,
    tsconfig: &Path,
    entries: Vec<(PathBuf, Vec<String>)>,
    known: &[PathBuf],
    listed: &[PathBuf],
    allow_js: bool,
    sharing: Option<&crate::SvelteImportResolver>,
) -> ExternalComponents {
    let options = compiler_resolve_options(tsconfig);
    let resolver = match sharing.and_then(crate::SvelteImportResolver::resolver) {
        Some(shared) => shared.clone_with_options(options),
        None => Resolver::new(options),
    };
    let known: HashSet<&Path> = known.iter().map(PathBuf::as_path).collect();
    let mut visited: HashSet<PathBuf> = entries.iter().map(|(f, _)| f.clone()).collect();
    let given = visited.clone();
    let paths_patterns = paths_patterns(tsconfig);
    let mut components: HashSet<PathBuf> = HashSet::new();
    let mut aliases: HashMap<String, Option<PathBuf>> = HashMap::new();
    // Whether a reached component is taken: decided once per file.
    let mut takes: HashMap<PathBuf, Take> = HashMap::new();
    // Files reached by the walk, read here; the entries came read.
    let mut frontier: Vec<PathBuf> = Vec::new();
    let mut ready: Vec<(PathBuf, Vec<String>)> = entries;
    // Resolutions already made, by what decides them (see `ResolveKey`).
    let mut resolved: HashMap<ResolveKey, Option<PathBuf>> = HashMap::new();
    let mut scopes = Scopes::default();
    for component in listed {
        // A JavaScript component's overlay is JavaScript, which the
        // program admits only under `allowJs`.
        let taken =
            !has_own_declaration(component) && (allow_js || is_typescript_component(component));
        takes.insert(
            component.clone(),
            if taken { Take::Always } else { Take::Never },
        );
        if taken && components.insert(component.clone()) && visited.insert(component.clone()) {
            frontier.push(component.clone());
        }
    }
    while !frontier.is_empty() || !ready.is_empty() {
        let mut specifiers: Vec<(PathBuf, Vec<String>)> = std::mem::take(&mut ready);
        specifiers.par_extend(
            frontier
                .par_iter()
                .map(|file| (file.clone(), specifiers_of(file))),
        );
        let specifiers: Vec<(PathBuf, Vec<String>)> = specifiers
            .into_iter()
            .map(|(file, specs)| {
                let dir = file
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf();
                (dir, specs)
            })
            .collect();
        for (dir, specs) in &specifiers {
            if specs.iter().any(|s| !names_path(s)) {
                scopes.look_up(dir);
            }
        }
        // Each import, keyed; then each distinct key resolved once.
        let keyed: Vec<(&PathBuf, &String, ResolveKey)> = specifiers
            .par_iter()
            .flat_map_iter(|(dir, specs)| {
                let (scopes, visited) = (&scopes, &visited);
                specs
                    .iter()
                    .filter(move |spec| !walked_already(workspace, dir, spec, visited))
                    .map(move |spec| (dir, spec, resolve_key(dir, spec, scopes)))
            })
            .collect();
        let mut imports: Vec<(String, ResolveKey)> = Vec::with_capacity(keyed.len());
        let mut pending: HashMap<ResolveKey, (PathBuf, String)> = HashMap::new();
        for (dir, spec, key) in keyed {
            if !resolved.contains_key(&key) && !pending.contains_key(&key) {
                pending.insert(key.clone(), (dir.clone(), spec.clone()));
            }
            imports.push((spec.clone(), key));
        }
        // The resolver follows symbolic links (`symlinks`, on by
        // default), so what it returns is already the canonical path.
        let results: Vec<(ResolveKey, Option<PathBuf>)> = pending
            .into_par_iter()
            .map(|(key, (dir, spec))| {
                let path = resolver
                    .resolve(&dir, &spec)
                    .ok()
                    .map(|r| r.path().to_path_buf());
                (key, path)
            })
            .collect();
        resolved.extend(results);
        let found: Vec<(Reached, bool)> = imports
            .into_iter()
            .filter_map(|(spec, key)| {
                let path = resolved.get(&key)?.clone()?;
                let loads_js = loads_as_javascript(&spec, &path, &paths_patterns);
                Some((reached(spec, path, allow_js)?, loads_js))
            })
            .collect();
        // Whether each component reached for the first time is taken,
        // decided side by side: it is a stat or two, and a read for one
        // outside the known set.
        let mut first_reached: Vec<&PathBuf> = found
            .iter()
            .filter_map(|(reached, _)| match reached {
                Reached::Component { path, .. } if !takes.contains_key(path) => Some(path),
                _ => None,
            })
            .collect();
        first_reached.sort();
        first_reached.dedup();
        let decided: Vec<(PathBuf, Take)> = first_reached
            .into_par_iter()
            .map(|path| {
                let take = if has_own_declaration(path) {
                    Take::Never
                } else if known.contains(path.as_path()) || is_typescript_component(path) {
                    Take::Always
                } else if allow_js {
                    Take::WhenLoadedAsJs
                } else {
                    Take::Never
                };
                (path.clone(), take)
            })
            .collect();
        takes.extend(decided);
        frontier = Vec::new();
        for (reached, loads_js) in found {
            match reached {
                Reached::Component { specifier, path } => {
                    let is_known = known.contains(path.as_path());
                    let taken = match takes.get(&path) {
                        Some(Take::Always) => true,
                        Some(Take::WhenLoadedAsJs) => loads_js,
                        Some(Take::Never) | None => false,
                    };
                    if !taken {
                        continue;
                    }
                    // Has an overlay already, but its imports still count.
                    if is_known {
                        if visited.insert(path.clone()) {
                            frontier.push(path);
                        }
                        continue;
                    }
                    if let Some(specifier) = specifier {
                        aliases
                            .entry(specifier)
                            .and_modify(|seen| {
                                if seen.as_ref() != Some(&path) {
                                    *seen = None;
                                }
                            })
                            .or_insert_with(|| Some(path.clone()));
                    }
                    if components.insert(path.clone()) && visited.insert(path.clone()) {
                        frontier.push(path);
                    }
                }
                Reached::Module(path) => {
                    if visited.insert(path.clone()) {
                        frontier.push(path);
                    }
                }
            }
        }
    }
    let mut components: Vec<PathBuf> = components.into_iter().collect();
    components.sort();
    let mut aliases: Vec<(String, PathBuf)> = aliases
        .into_iter()
        .filter_map(|(specifier, path)| Some((specifier, path?)))
        .filter(|(_, path)| components.binary_search(path).is_ok())
        .collect();
    aliases.sort();
    let roots = roots_of(workspace, &components);
    let import_rewrites = components
        .iter()
        .filter(|c| !c.starts_with(workspace))
        .filter_map(|component| {
            let root = roots.iter().find(|r| component.starts_with(r));
            let dir = component.parent()?;
            let rewrites: Vec<(String, String)> = specifiers_of(component)
                .into_iter()
                .filter_map(|spec| {
                    let key = resolve_key(dir, &spec, &scopes);
                    let target = resolved.get(&key)?.as_ref()?;
                    if spec.starts_with('.') {
                        // A relative import of a module is found from
                        // the overlay through `rootDirs`, which joins
                        // every root into one tree: the same path below
                        // another root (the app's own
                        // `src/lib/types.d.ts`, say) could win. The
                        // file's full path names it alone.
                        // Anything else (a component, an asset matched
                        // by an ambient `*.css` or `*?raw` module) stays
                        // as written.
                        let is_script = matches!(
                            target.extension().and_then(|e| e.to_str()),
                            Some("ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs")
                        ) && !spec.contains(['?', '#']);
                        return is_script
                            .then(|| absolute_import(target))
                            .flatten()
                            .map(|path| (spec, path));
                    }
                    if names_path(&spec) || in_node_modules(component) {
                        return None;
                    }
                    let root = root?;
                    (target.starts_with(root) && !in_node_modules(target))
                        .then(|| relative_import(dir, target))
                        .flatten()
                        .map(|path| (spec, path))
                })
                .collect();
            (!rewrites.is_empty()).then(|| (component.clone(), rewrites))
        })
        .collect();
    let mut read: Vec<PathBuf> = visited
        .into_iter()
        .chain(takes.into_keys())
        .filter(|path| !given.contains(path) && !in_node_modules(path))
        .collect();
    read.sort();
    read.dedup();
    ExternalComponents {
        components,
        roots,
        aliases,
        import_rewrites,
        read,
    }
}

/// `target`'s full path as a specifier, under the name the compiler
/// maps back to it (see [`js_name`]).
fn absolute_import(target: &Path) -> Option<String> {
    let dir = target.parent()?.to_str()?.replace('\\', "/");
    Some(format!("{dir}/{}", js_name(target)?))
}

/// The file name an import names `target` by: a TypeScript source by
/// the JavaScript file it compiles to, anything else by its own name.
fn js_name(target: &Path) -> Option<String> {
    let name = target.file_name()?.to_str()?;
    Some(
        [
            (".d.ts", ".js"),
            (".d.mts", ".mjs"),
            (".d.cts", ".cjs"),
            (".ts", ".js"),
            (".tsx", ".jsx"),
            (".mts", ".mjs"),
            (".cts", ".cjs"),
        ]
        .iter()
        .find_map(|(from, to)| name.strip_suffix(from).map(|stem| format!("{stem}{to}")))
        .unwrap_or_else(|| name.to_string()),
    )
}

/// The relative specifier from `dir` that names `target` the way the
/// compiler maps it back: a TypeScript source by the JavaScript file it
/// compiles to, anything else by its own name.
fn relative_import(dir: &Path, target: &Path) -> Option<String> {
    let js_name = js_name(target)?;
    let target_dir = target.parent()?;
    let common = dir.ancestors().find(|a| target_dir.starts_with(a))?;
    let ups = dir.strip_prefix(common).ok()?.components().count();
    let down = target_dir.strip_prefix(common).ok()?;
    let mut parts: Vec<String> = if ups == 0 {
        vec![".".to_string()]
    } else {
        vec!["..".to_string(); ups]
    };
    parts.extend(
        down.components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    parts.push(js_name);
    Some(parts.join("/"))
}

/// A module an import reaches.
enum Reached {
    /// A `.svelte` file, with the specifier when it names a package (or
    /// a `paths` alias) rather than a path.
    Component {
        specifier: Option<String>,
        path: PathBuf,
    },
    /// A TS/JS source the compiler loads, whose own imports count too.
    Module(PathBuf),
}

/// What decides where a specifier resolves, so each is resolved once.
/// A path specifier resolves from its joined path alone. A package or
/// alias specifier resolves the same from every directory that shares
/// its nearest `node_modules`-holding ancestor (where the compiler's
/// package lookup starts) and its nearest `package.json` (which decides
/// a package's references to itself); `paths` do not depend on the
/// directory at all.
#[derive(Clone, PartialEq, Eq, Hash)]
enum ResolveKey {
    Path(PathBuf),
    Package {
        node_modules_at: PathBuf,
        package_at: PathBuf,
        specifier: String,
    },
}

fn resolve_key(dir: &Path, spec: &str, scopes: &Scopes) -> ResolveKey {
    if names_path(spec) {
        return ResolveKey::Path(normalise(&dir.join(spec)));
    }
    let at = |name| {
        scopes
            .nearest
            .get(&(dir.to_path_buf(), name))
            .cloned()
            .unwrap_or_else(|| dir.to_path_buf())
    };
    ResolveKey::Package {
        node_modules_at: at(svn_core::NODE_MODULES_DIR),
        package_at: at("package.json"),
        specifier: spec.to_string(),
    }
}

/// The nearest ancestor of a directory holding a given entry, each
/// directory looked at once.
#[derive(Default)]
struct Scopes {
    nearest: HashMap<(PathBuf, &'static str), PathBuf>,
}

impl Scopes {
    /// Find both scopes of `dir`, for [`resolve_key`] to read.
    fn look_up(&mut self, dir: &Path) {
        self.nearest(dir, svn_core::NODE_MODULES_DIR);
        self.nearest(dir, "package.json");
    }

    fn nearest(&mut self, dir: &Path, name: &'static str) -> PathBuf {
        if let Some(found) = self.nearest.get(&(dir.to_path_buf(), name)) {
            return found.clone();
        }
        let found = if dir.join(name).exists() {
            dir.to_path_buf()
        } else {
            match dir.parent() {
                Some(parent) => self.nearest(parent, name),
                None => dir.to_path_buf(),
            }
        };
        self.nearest
            .insert((dir.to_path_buf(), name), found.clone());
        found
    }
}

/// Whether a relative import inside the workspace lands on a file the
/// walk already has, so it can reach nothing new: the first of the
/// files the compiler tries, in its order, that exists is one of
/// `visited`. Anything else goes to the resolver.
fn walked_already(workspace: &Path, dir: &Path, spec: &str, visited: &HashSet<PathBuf>) -> bool {
    if !spec.starts_with('.') {
        return false;
    }
    let target = normalise(&dir.join(spec));
    if !target.starts_with(workspace) || in_node_modules(&target) {
        return false;
    }
    let name = target.to_string_lossy();
    let with = |suffix: &str| PathBuf::from(format!("{name}{suffix}"));
    let swap = |from: &str, to: &str| {
        name.strip_suffix(from)
            .map(|stem| PathBuf::from(format!("{stem}{to}")))
    };
    let candidates: Vec<PathBuf> = if let Some(ts) = swap(".js", ".ts") {
        // `./x.js` names the `x.ts` it is compiled from.
        let tsx = swap(".js", ".tsx").unwrap_or_default();
        let dts = swap(".js", ".d.ts").unwrap_or_default();
        vec![ts, tsx, dts, target.clone()]
    } else if [".ts", ".tsx", ".mts", ".cts"]
        .iter()
        .any(|e| name.ends_with(e))
    {
        vec![target.clone()]
    } else if name.ends_with(".svelte") {
        // The compiler appends before it reaches the component itself.
        vec![with(".ts"), with(".tsx"), with(".d.ts"), target.clone()]
    } else if target.extension().is_none() {
        let mut c: Vec<PathBuf> = [".ts", ".tsx", ".d.ts", ".js", ".jsx"]
            .iter()
            .map(|e| with(e))
            .collect();
        c.extend(
            [
                "index.ts",
                "index.tsx",
                "index.d.ts",
                "index.js",
                "index.jsx",
            ]
            .iter()
            .map(|i| target.join(i)),
        );
        c
    } else {
        return false;
    };
    for candidate in candidates {
        if visited.contains(&candidate) {
            return true;
        }
        if candidate.is_file() {
            return false;
        }
    }
    false
}

/// A specifier that names a path rather than a package or an alias.
fn names_path(spec: &str) -> bool {
    spec.starts_with('.') || Path::new(spec).is_absolute()
}

/// What an import of `spec` that resolved to `path` reaches.
fn reached(spec: String, path: PathBuf, allow_js: bool) -> Option<Reached> {
    if path.extension().is_some_and(|e| e == "svelte") {
        let specifier = (!names_path(&spec)).then_some(spec);
        Some(Reached::Component { specifier, path })
    } else {
        is_loaded_source(&path, allow_js).then_some(Reached::Module(path))
    }
}

/// Every module specifier a component imports, from a parse the caller
/// already made: its scripts', and its template's `import(…)` types.
pub fn component_specifiers(
    doc: &svn_parser::Document<'_>,
    fragment: &svn_parser::Fragment,
    source: &str,
    is_ts: bool,
    scripts: &svn_parser::ScriptParses<'_>,
) -> Vec<String> {
    sorted(svelte_refs::collect_component_specifiers(
        doc,
        fragment,
        source,
        is_ts,
        scripts,
        Specifiers::All,
    ))
}

/// Every module specifier a TS/JS module at `file` imports.
pub fn module_specifiers(file: &Path, source: &str) -> Vec<String> {
    let Ok(source_type) = SourceType::from_path(file) else {
        return Vec::new();
    };
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, source, source_type).parse();
    sorted(svelte_refs::collect_module_specifiers(
        &parsed.program,
        source_type.is_javascript(),
        Specifiers::All,
    ))
}

fn sorted(refs: Vec<svelte_refs::SvelteImportRef>) -> Vec<String> {
    let mut specs: Vec<String> = refs.into_iter().map(|r| r.specifier).collect();
    specs.sort();
    specs.dedup();
    specs
}

/// Every module specifier in a file the walk reached.
fn specifiers_of(file: &Path) -> Vec<String> {
    let Ok(source) = std::fs::read_to_string(file) else {
        return Vec::new();
    };
    if file.extension().is_none_or(|e| e != "svelte") {
        return module_specifiers(file, &source);
    }
    let allocator = Allocator::default();
    let (doc, _) = svn_parser::parse_sections(&source);
    let scripts = svn_parser::ScriptParses::new(&allocator, &doc);
    let (fragment, _) = svn_parser::parse_all_template_runs(&source, &doc.template.text_runs);
    component_specifiers(
        &doc,
        &fragment,
        &source,
        svn_parser::is_ts_svelte(&source),
        &scripts,
    )
}

/// A TS/JS source the compiler adds to the program when an import
/// resolves to it: not a declaration file, JavaScript only under
/// `allowJs` and never from `node_modules` (`maxNodeModuleJsDepth` is 0).
fn is_loaded_source(path: &Path, allow_js: bool) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    // `x.d.ts` and its kin, and `x.d.<ext>.ts` under `allowArbitraryExtensions`.
    let declaration = [".ts", ".mts", ".cts"].iter().any(|ext| {
        name.strip_suffix(ext)
            .is_some_and(|stem| stem.ends_with(".d") || stem.contains(".d."))
    });
    if declaration {
        return false;
    }
    match path.extension().and_then(|e| e.to_str()) {
        Some("ts" | "tsx" | "mts" | "cts") => true,
        Some("js" | "jsx" | "mjs" | "cjs") => allow_js && !in_node_modules(path),
        _ => false,
    }
}

fn in_node_modules(path: &Path) -> bool {
    path.components()
        .any(|c| c.as_os_str() == svn_core::NODE_MODULES_DIR)
}

/// Whether a reached component is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Take {
    /// A TypeScript component, or one with an overlay already.
    Always,
    /// A JavaScript component under `allowJs`. The default engine types
    /// it when some import loads it as JavaScript
    /// ([`loads_as_javascript`]); through any other it reports TS7016.
    /// Its overlay's declaration pulls the JavaScript overlay in by a
    /// `/// <reference path>`, which the cache's own place in
    /// `node_modules` does not stop. Left out, it gets what `--tsgo`
    /// gives it.
    WhenLoadedAsJs,
    /// A component with a declaration of its own, or a JavaScript one
    /// without `allowJs`.
    Never,
}

/// Whether the compiler loads a JavaScript file that an import of `spec`
/// resolved to (`path`, symbolic links followed): not when the import is
/// an external library import. A package specifier found by the
/// `node_modules` lookup always is, even through a link to a workspace
/// package; one a `paths` pattern maps, or a relative path, is when the
/// file's real path is inside `node_modules`.
fn loads_as_javascript(spec: &str, path: &Path, paths: &[String]) -> bool {
    if in_node_modules(path) {
        return false;
    }
    names_path(spec)
        || paths.iter().any(|pattern| match pattern.split_once('*') {
            Some((prefix, suffix)) => {
                spec.len() >= prefix.len() + suffix.len()
                    && spec.starts_with(prefix)
                    && spec.ends_with(suffix)
            }
            None => pattern == spec,
        })
}

/// The tsconfig's `paths` patterns.
fn paths_patterns(tsconfig: &Path) -> Vec<String> {
    let chain = svn_core::tsconfig::load_chain(tsconfig).unwrap_or_default();
    svn_core::tsconfig::winning_field(&chain, |f| f.compiler_options.paths.as_ref())
        .map(|(_, paths)| paths.keys().cloned().collect())
        .unwrap_or_default()
}

/// Whether a component is TypeScript (`lang="ts"`).
fn is_typescript_component(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|source| svn_parser::is_ts_svelte(&source))
}

/// The default engine's module host steps aside for a component with a
/// declaration of its own beside it (`svelte-sys.ts` `svelteFileExists`):
/// the compiler then finds that declaration, or nothing.
fn has_own_declaration(component: &Path) -> bool {
    let Some(stem) = component
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_suffix(".svelte"))
    else {
        return false;
    };
    component
        .with_file_name(format!("{stem}.svelte.d.ts"))
        .is_file()
        || component
            .with_file_name(format!("{stem}.d.svelte.ts"))
            .is_file()
}

/// The directories outside `workspace` that hold `components`, none
/// inside another. A component in the workspace (in its `node_modules`)
/// needs none: the workspace already joins `rootDirs` with its mirror.
fn roots_of(workspace: &Path, components: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = components
        .iter()
        .filter(|c| !c.starts_with(workspace))
        .filter_map(|c| {
            let dir = c.parent()?;
            let package = dir
                .ancestors()
                .find(|a| a.join("package.json").is_file())
                .filter(|p| !workspace.starts_with(p));
            Some(package.unwrap_or(dir).to_path_buf())
        })
        .collect();
    roots.sort();
    roots.dedup();
    // Sorted, a directory comes right before everything inside it.
    let mut out: Vec<PathBuf> = Vec::with_capacity(roots.len());
    for root in roots {
        if !out.last().is_some_and(|outer| root.starts_with(outer)) {
            out.push(root);
        }
    }
    out
}

/// How the compiler resolves the program's imports: the tsconfig's
/// `paths`, `node_modules`, and `exports` under the compiler's own
/// conditions — `types`, `import`, `node` under node16/nodenext, and
/// `customConditions`. Not `svelte`: the default engine doesn't add it.
fn compiler_resolve_options(tsconfig: &Path) -> ResolveOptions {
    let chain = svn_core::tsconfig::load_chain(tsconfig).unwrap_or_default();
    let module_resolution =
        svn_core::tsconfig::winning_field(&chain, |f| f.compiler_options.module_resolution)
            .map(|(_, m)| m);
    let custom_conditions: Vec<String> = svn_core::tsconfig::winning_field(&chain, |f| {
        f.compiler_options.raw.get("customConditions")
    })
    .and_then(|(_, v)| v.as_array())
    .map(|values| {
        values
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect()
    })
    .unwrap_or_default();
    let mut conditions: Vec<String> = vec!["types".into()];
    if matches!(
        module_resolution,
        Some(ModuleResolution::Node16 | ModuleResolution::NodeNext)
    ) {
        conditions.push("node".into());
    }
    conditions.push("import".into());
    conditions.extend(custom_conditions);
    conditions.push("default".into());
    let strings =
        |items: &[&str]| -> Vec<String> { items.iter().map(|s| (*s).to_string()).collect() };
    ResolveOptions {
        tsconfig: Some(TsconfigDiscovery::Manual(TsconfigOptions {
            config_file: tsconfig.to_path_buf(),
            references: TsconfigReferences::Disabled,
        })),
        extensions: strings(&[".ts", ".tsx", ".d.ts", ".js", ".jsx", ".mts", ".cts"]),
        // `./x.js` names the `x.ts` it is compiled from.
        extension_alias: vec![
            (".js".into(), strings(&[".ts", ".tsx", ".d.ts", ".js"])),
            (".jsx".into(), strings(&[".tsx", ".d.ts", ".jsx"])),
            (".mjs".into(), strings(&[".mts", ".d.mts", ".mjs"])),
            (".cjs".into(), strings(&[".cts", ".d.cts", ".cjs"])),
        ],
        condition_names: conditions,
        main_fields: strings(&["types", "typings", "main"]),
        ..ResolveOptions::default()
    }
}

#[cfg(test)]
mod tests {
    use super::relative_import;
    use std::path::Path;

    #[test]
    fn a_relative_import_names_typescript_by_its_javascript() {
        let dir = Path::new("/repo/packages/ui/src");
        assert_eq!(
            relative_import(dir, Path::new("/repo/packages/ui/src/lib/shout.ts")).as_deref(),
            Some("./lib/shout.js")
        );
        assert_eq!(
            relative_import(dir, Path::new("/repo/packages/ui/types/index.d.mts")).as_deref(),
            Some("../types/index.mjs")
        );
        assert_eq!(
            relative_import(dir, Path::new("/repo/packages/ui/src/Item.svelte")).as_deref(),
            Some("./Item.svelte")
        );
    }
}
