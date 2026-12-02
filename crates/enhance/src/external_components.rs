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
//! locks: each directory outside the workspace joins `rootDirs` with its
//! mirror, and each package specifier gets an exact `paths` entry.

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

use crate::missing_svelte_imports::canonical;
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
}

/// Follow the imports of `entries` — the workspace's components and
/// TS/JS modules in the program — through every module they reach, and
/// return the components that are not in `known` (the components that
/// already have overlays). `workspace` must be canonical, as the run's
/// is. `allow_js` is the program's `allowJs`: without it the compiler
/// leaves JavaScript modules out, and their imports with them.
pub fn external_components(
    workspace: &Path,
    tsconfig: &Path,
    entries: &[PathBuf],
    known: &[PathBuf],
    allow_js: bool,
) -> ExternalComponents {
    let resolver = Resolver::new(compiler_resolve_options(tsconfig));
    let known: HashSet<&Path> = known.iter().map(PathBuf::as_path).collect();
    let mut visited: HashSet<PathBuf> = entries.iter().cloned().collect();
    let mut components: HashSet<PathBuf> = HashSet::new();
    let mut aliases: HashMap<String, Option<PathBuf>> = HashMap::new();
    let mut is_ts: HashMap<PathBuf, bool> = HashMap::new();
    let mut frontier: Vec<PathBuf> = entries.to_vec();
    while !frontier.is_empty() {
        let found: Vec<Vec<Reached>> = frontier
            .par_iter()
            .map(|file| imports_of(&resolver, file, allow_js))
            .collect();
        frontier = Vec::new();
        for reached in found.into_iter().flatten() {
            match reached {
                Reached::Component { specifier, path } => {
                    if has_own_declaration(&path) {
                        continue;
                    }
                    // Has an overlay already, but its imports still count.
                    if known.contains(path.as_path()) {
                        if visited.insert(path.clone()) {
                            frontier.push(path);
                        }
                        continue;
                    }
                    let typescript = *is_ts
                        .entry(path.clone())
                        .or_insert_with(|| is_typescript_component(&path));
                    if !typescript {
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
    ExternalComponents {
        components,
        roots,
        aliases,
    }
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

/// What `file`'s imports reach.
fn imports_of(resolver: &Resolver, file: &Path, allow_js: bool) -> Vec<Reached> {
    let Ok(source) = std::fs::read_to_string(file) else {
        return Vec::new();
    };
    let allocator = Allocator::default();
    let refs = if file.extension().is_some_and(|e| e == "svelte") {
        let (doc, _) = svn_parser::parse_sections(&source);
        let (fragment, _) = svn_parser::parse_all_template_runs(&source, &doc.template.text_runs);
        let is_ts = svn_parser::is_ts_svelte(&source);
        let scripts = svn_parser::ScriptParses::new(&allocator, &doc);
        svelte_refs::collect_component_specifiers(
            &doc,
            &fragment,
            &source,
            is_ts,
            &scripts,
            Specifiers::All,
        )
    } else {
        let Ok(source_type) = SourceType::from_path(file) else {
            return Vec::new();
        };
        let parsed = Parser::new(&allocator, &source, source_type).parse();
        svelte_refs::collect_module_specifiers(
            &parsed.program,
            source_type.is_javascript(),
            Specifiers::All,
        )
    };
    let dir = file.parent().unwrap_or_else(|| Path::new("."));
    let mut out = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for r in &refs {
        if !seen.insert(r.specifier.as_str()) {
            continue;
        }
        let Ok(resolution) = resolver.resolve(dir, &r.specifier) else {
            continue;
        };
        let path = canonical(resolution.path());
        if path.extension().is_some_and(|e| e == "svelte") {
            let names_path = r.specifier.starts_with('.') || Path::new(&r.specifier).is_absolute();
            out.push(Reached::Component {
                specifier: (!names_path).then(|| r.specifier.clone()),
                path,
            });
        } else if is_loaded_source(&path, allow_js) {
            out.push(Reached::Module(path));
        }
    }
    out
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

/// Only TypeScript components are taken. The default engine types a
/// JavaScript one only when the compiler loads it as JavaScript: under
/// `allowJs`, and never through `node_modules` (where it reports TS7016
/// instead), and an overlay under the cache, itself in `node_modules`,
/// would never be loaded that way. Left out, a JavaScript component gets
/// what `--tsgo` gives it.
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
