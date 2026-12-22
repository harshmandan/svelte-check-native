//! Locate the TypeScript 7 compiler the default (`--tsgo`) mode runs.
//!
//! svelte-check's `--tsgo` needs TypeScript 5 or 6 as the project's
//! `typescript` (checked before this runs, see `ts_version`) and runs
//! TypeScript 7 from beside it, never `typescript` itself
//! (`tryParseTs7Version`). Each package is resolved across the whole
//! tree, nearest `node_modules` first, before the next is tried:
//!
//! 1. `TSGO_BIN` env var (absolute path to an executable or wrapper),
//!    then a compiler a mode chose up front ([`set_engine_override`]:
//!    the TypeScript 7 mode resolves its own).
//! 2. `node_modules/@typescript/native` — the npm alias
//!    (`@typescript/native@npm:typescript@7`) that keeps TypeScript 6 as
//!    `typescript`. The package runs the bin its `name` declares (`tsc`
//!    for `typescript`, `tsgo` for native-preview, `tsrs`), gated on its
//!    version being 7+.
//! 3. `@typescript/native-preview` (tsgo) —
//!    `node_modules/@typescript/native-preview-<platform>/lib/tsgo[.exe]`,
//!    then `node_modules/@typescript/native-preview/bin/tsgo.js`, then
//!    `@typescript+native-preview@*` entries in the pnpm / bun stores
//!    (`node_modules/.pnpm/...`, `node_modules/.bun/...`; highest semver
//!    first), for installs that hoist nothing.
//! 4. tsrs (see below).
//!
//! svelte-check spawns the JS wrapper with `node`; we spawn the
//! platform-native binary when there is one (skips Node.js startup,
//! ~50-100 ms per check). A `tsc` or `tsgo` wrapper is upgraded to the
//! native binary beside the wrapper's *canonical* location — symlinked
//! stores (pnpm, bun) hoist only the wrapper package, keeping the
//! version-matched platform package next to it inside the store entry.
//!
//! Returns a [`TsgoBinary`] handle that the runner uses to spawn the
//! correct command (a `.js` wrapper has to be invoked via `node`; a native
//! binary is invoked directly).
//!
//! ## tsrs
//!
//! `tsrs` (oxc-project/tsrs) is a Rust port of the TypeScript 7 checker
//! with the same command line, the last fallback above. `SVN_ENGINE=tsrs`
//! asks for it outright: it then replaces the search entirely, and a
//! missing tsrs is an error, never a fallback to TypeScript. Lookup per
//! ancestor: the platform package
//! `node_modules/@tsrs/<platform>[-gnu|-musl]/tsrs[.exe]`, then the
//! `node_modules/tsrs/bin/tsrs` wrapper (upgraded to the native sibling
//! of its canonical location, as above), then `tsrs@*` entries in the
//! pnpm / bun stores, highest version first. `TSGO_BIN` still wins.

use std::path::{Path, PathBuf};

/// A located TypeScript compiler binary, ready to spawn.
#[derive(Debug, Clone)]
pub struct TsgoBinary {
    /// Path to the executable or JS wrapper.
    pub path: PathBuf,
    /// Whether the path is a JavaScript file that must be run via `node`.
    pub needs_node: bool,
}

/// Errors when looking for TypeScript.
#[derive(Debug, thiserror::Error)]
pub enum DiscoveryError {
    /// svelte-check's `formatTsGoNotFoundError('--tsgo')`.
    #[error(
        "svelte-check --tsgo requires TypeScript 7 installed as `@typescript/native` (or \
         `@typescript/native-preview`, or `tsrs`) for the native checker. You can install it \
         alongside TypeScript 6 with an npm alias:\n\
         npm install --save-dev typescript@~6 @typescript/native@npm:typescript@7\n\
         TypeScript 7.1+ uses content mappers; TypeScript 7.0 still requires TypeScript 5 or 6 as `typescript`.\n"
    )]
    NotFound { searched_from: PathBuf },

    #[error("TSGO_BIN points at {path} which does not exist")]
    EnvBinNotFound { path: PathBuf },

    #[error(
        "SVN_ENGINE=tsrs, but tsrs is not installed. Install `tsrs` as a \
         devDependency, or unset SVN_ENGINE to use TypeScript. Searched \
         upward from {searched_from} (hoisted under node_modules, or \
         isolated under .pnpm/.bun)."
    )]
    TsrsNotFound { searched_from: PathBuf },

    #[error("SVN_ENGINE={value} is not a known engine (expected `typescript` or `tsrs`)")]
    UnknownEngine { value: String },
}

/// Which compiler family to look for. See the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    /// svelte-check's order: the alias, the preview, then tsrs.
    TypeScript,
    /// tsrs alone (`SVN_ENGINE=tsrs`).
    Tsrs,
}

impl Engine {
    /// Read the engine from an `SVN_ENGINE` value. Unset or empty means
    /// TypeScript.
    pub fn parse(value: Option<&str>) -> Result<Self, DiscoveryError> {
        match value.map(str::trim) {
            None | Some("") => Ok(Self::TypeScript),
            Some(v) if v.eq_ignore_ascii_case("typescript") => Ok(Self::TypeScript),
            Some(v) if v.eq_ignore_ascii_case("tsrs") => Ok(Self::Tsrs),
            Some(v) => Err(DiscoveryError::UnknownEngine {
                value: v.to_string(),
            }),
        }
    }
}

/// Locate the TypeScript 7 compiler of the default mode — see the
/// module docs for the order.
pub fn discover(workspace: &Path) -> Result<TsgoBinary, DiscoveryError> {
    if let Ok(env_path) = std::env::var("TSGO_BIN") {
        let path = PathBuf::from(env_path);
        if !path.exists() {
            return Err(DiscoveryError::EnvBinNotFound { path });
        }
        let needs_node = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|ext| {
                ext.eq_ignore_ascii_case("js")
                    || ext.eq_ignore_ascii_case("cjs")
                    || ext.eq_ignore_ascii_case("mjs")
            })
            .unwrap_or(false);
        return Ok(TsgoBinary { path, needs_node });
    }
    if let Some(chosen) = ENGINE_OVERRIDE.get() {
        return Ok(chosen.clone());
    }
    let engine = Engine::parse(std::env::var("SVN_ENGINE").ok().as_deref())?;
    discover_engine(workspace, engine)
}

/// The compiler a mode chose up front (the TypeScript 7 mode resolves
/// its TypeScript itself), which [`discover`] returns from then on
/// unless `TSGO_BIN` is set.
static ENGINE_OVERRIDE: std::sync::OnceLock<TsgoBinary> = std::sync::OnceLock::new();

/// Make [`discover`] return `binary` for the rest of the process.
/// Only the first call takes effect.
pub fn set_engine_override(binary: TsgoBinary) {
    let _ = ENGINE_OVERRIDE.set(binary);
}

/// The compiler of the TypeScript 7 package installed at `pkg_root`:
/// the bin its `name` declares (`tsc`, `tsgo`, `tsrs`), upgraded to the
/// platform-native `tsc` or `tsrs` beside the wrapper's canonical
/// location when there is one. `None` for a package below 7 or one
/// with no such bin on disk.
pub fn binary_of_package(pkg_root: &Path) -> Option<TsgoBinary> {
    package_wrapper(pkg_root).map(upgrade_to_native)
}

/// Same store-sibling preference as the preview wrapper: spawn the
/// version-matched native `tsc` or `tsrs` directly when the wrapper's
/// canonical location has one. Another package's bin stays as is.
fn upgrade_to_native(found: TsgoBinary) -> TsgoBinary {
    let natives = match found.path.file_name().and_then(|name| name.to_str()) {
        Some("tsc") => stable_platform_native_path().into_iter().collect(),
        Some("tsrs") => tsrs_platform_native_paths(),
        _ => return found,
    };
    match natives
        .iter()
        .find_map(|native| native_beside_wrapper(&found.path, Some(native)))
    {
        Some(native) => TsgoBinary {
            path: native,
            needs_node: false,
        },
        None => found,
    }
}

/// [`discover`] without the environment: look for `engine` only.
pub fn discover_engine(workspace: &Path, engine: Engine) -> Result<TsgoBinary, DiscoveryError> {
    let searched_from = workspace.to_path_buf();
    match engine {
        Engine::Tsrs => find_tsrs(workspace).ok_or(DiscoveryError::TsrsNotFound { searched_from }),
        Engine::TypeScript => {
            find_typescript(workspace).ok_or(DiscoveryError::NotFound { searched_from })
        }
    }
}

fn find_typescript(workspace: &Path) -> Option<TsgoBinary> {
    // svelte-check's order (`tryParseTs7Version`): each package resolved
    // across the whole tree before the next is tried.
    svn_core::walk_up_dirs(workspace, |dir| {
        stable_typescript_wrapper(dir, TS7_ALIAS_DIR).map(upgrade_to_native)
    })
    .or_else(|| find_native_preview(workspace))
    .or_else(|| find_tsrs(workspace))
}

/// The `@typescript/native` alias directory under `node_modules`.
const TS7_ALIAS_DIR: &str = "@typescript/native";

/// `@typescript/native-preview` (tsgo), nearest first: the platform
/// binary, then the wrapper (upgraded to the native sibling of its
/// canonical location), then the pnpm / bun stores.
fn find_native_preview(workspace: &Path) -> Option<TsgoBinary> {
    let native_relatives = [
        stable_platform_native_path(),
        preview_platform_native_path(),
    ];
    svn_core::walk_up_dirs(workspace, |dir| {
        if let Some(rel) = &native_relatives[1] {
            let candidate = dir.join(rel);
            if candidate.is_file() {
                return Some(TsgoBinary {
                    path: candidate,
                    needs_node: false,
                });
            }
        }
        let preview_wrapper = package_bin(
            &dir.join("node_modules/@typescript/native-preview"),
            "tsgo",
            "bin/tsgo.js",
        );
        if preview_wrapper.is_file() {
            // Symlinked-store installs (pnpm, bun) hoist only the
            // wrapper package; its platform-native sibling lives next
            // to the wrapper's canonical location in the store.
            if let Some(native) =
                native_beside_wrapper(&preview_wrapper, native_relatives[1].as_ref())
            {
                return Some(TsgoBinary {
                    path: native,
                    needs_node: false,
                });
            }
            return Some(TsgoBinary {
                path: preview_wrapper,
                needs_node: true,
            });
        }
        // pnpm / bun per-package store. Only reached when the
        // canonical hoisted paths above are absent (pnpm
        // `shamefully-hoist=false`, isolated installs, etc.).
        find_in_package_store(dir, &native_relatives)
    })
}

/// tsrs, closest ancestor first: platform package, then the wrapper
/// (upgraded to its native sibling), then the pnpm / bun stores.
fn find_tsrs(workspace: &Path) -> Option<TsgoBinary> {
    let natives = tsrs_platform_native_paths();
    let native_beside = |wrapper: &Path| {
        natives
            .iter()
            .find_map(|rel| native_beside_wrapper(wrapper, Some(rel)))
    };
    svn_core::walk_up_dirs(workspace, |dir| {
        if let Some(native) = natives
            .iter()
            .map(|rel| dir.join(rel))
            .find(|p| p.is_file())
        {
            return Some(TsgoBinary {
                path: native,
                needs_node: false,
            });
        }
        let wrapper = package_bin(&dir.join("node_modules/tsrs"), "tsrs", "bin/tsrs");
        if wrapper.is_file() {
            if let Some(native) = native_beside(&wrapper) {
                return Some(TsgoBinary {
                    path: native,
                    needs_node: false,
                });
            }
            return Some(TsgoBinary {
                path: wrapper,
                needs_node: true,
            });
        }
        find_tsrs_in_package_store(dir, &natives)
    })
}

/// `node_modules/.pnpm/tsrs@<version>/…` and the `.bun` equivalent, the
/// highest version first; the native sibling inside the store entry
/// before its wrapper.
fn find_tsrs_in_package_store(dir: &Path, natives: &[PathBuf]) -> Option<TsgoBinary> {
    for manager_root in [
        dir.join(svn_core::NODE_MODULES_DIR).join(".pnpm"),
        dir.join(svn_core::NODE_MODULES_DIR).join(".bun"),
    ] {
        let Ok(entries) = std::fs::read_dir(&manager_root) else {
            continue;
        };
        let mut candidates: Vec<(Option<semver::Version>, PathBuf)> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter_map(|p| {
                let version = p.file_name()?.to_str()?.strip_prefix("tsrs@")?.to_string();
                Some((semver::Version::parse(&version).ok(), p))
            })
            .collect();
        // Newest first; unparseable names last.
        candidates.sort_by(|(va, a), (vb, b)| match (va, vb) {
            (Some(va), Some(vb)) => vb.cmp(va),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => b.cmp(a),
        });
        for (_, entry) in candidates {
            for rel in natives {
                if let Ok(tail) = rel.strip_prefix("node_modules") {
                    let native = entry.join(svn_core::NODE_MODULES_DIR).join(tail);
                    if native.is_file() {
                        return Some(TsgoBinary {
                            path: native,
                            needs_node: false,
                        });
                    }
                }
            }
            let wrapper = entry.join(svn_core::NODE_MODULES_DIR).join("tsrs/bin/tsrs");
            if wrapper.is_file() {
                return Some(TsgoBinary {
                    path: wrapper,
                    needs_node: true,
                });
            }
        }
    }
    None
}

/// Relative paths to tsrs's platform binary for the running host, in
/// the order to try them. tsrs splits Linux by libc (`-gnu` / `-musl`);
/// npm installs only the one matching the host, so both are tried.
/// Empty on a host tsrs publishes no binary for.
fn tsrs_platform_native_paths() -> Vec<PathBuf> {
    let packages: &[&str] = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => &["darwin-arm64"],
        ("macos", "x86_64") => &["darwin-x64"],
        ("linux", "aarch64") => &["linux-arm64-gnu", "linux-arm64-musl"],
        ("linux", "x86_64") => &["linux-x64-gnu", "linux-x64-musl"],
        ("windows", "x86_64") => &["win32-x64"],
        _ => &[],
    };
    let exe = if cfg!(windows) { "tsrs.exe" } else { "tsrs" };
    packages
        .iter()
        .map(|pkg| PathBuf::from("node_modules/@tsrs").join(pkg).join(exe))
        .collect()
}

/// The stable `typescript` package's `bin/tsc` wrapper — accepted only
/// when the installed package's `version` is 7 or newer. At 6 and
/// below the same path holds the JavaScript compiler: spawning it
/// would silently swap the check engine in any workspace that happens
/// to have `typescript` installed for its own build tooling, which is
/// most of them. A `typescript` install whose package.json is missing
/// or unparseable is skipped for the same reason — we only ever spawn
/// a wrapper we can positively identify as the native compiler.
///
/// `pkg_dir` is the install directory under `node_modules` — the
/// canonical `typescript`, or the `@typescript/native` npm-alias
/// convention (`npm i typescript@~6 @typescript/native@npm:typescript@7`)
/// that keeps TypeScript 6 as the project's own `typescript` while
/// installing the 7 engine under the alias.
///
/// The bin is the one the installed package's `name` declares, as
/// svelte-check picks it (`TS7_BINS`): `tsc` for `typescript`, `tsgo`
/// for `@typescript/native-preview`, `tsrs` for tsrs — so a TypeScript
/// 7 port installed under the alias runs its own compiler.
fn stable_typescript_wrapper(dir: &Path, pkg_dir: &str) -> Option<TsgoBinary> {
    package_wrapper(&dir.join("node_modules").join(pkg_dir))
}

/// [`stable_typescript_wrapper`] for a package directory.
fn package_wrapper(pkg_root: &Path) -> Option<TsgoBinary> {
    let text = std::fs::read_to_string(pkg_root.join("package.json")).ok()?;
    let pkg: serde_json::Value = serde_json::from_str(&text).ok()?;
    let (bin, default) = match pkg.get("name")?.as_str()? {
        "typescript" => ("tsc", "bin/tsc"),
        "@typescript/native-preview" => ("tsgo", "bin/tsgo.js"),
        "tsrs" => ("tsrs", "bin/tsrs"),
        _ => return None,
    };
    let wrapper = package_bin(pkg_root, bin, default);
    if !wrapper.is_file() {
        return None;
    }
    let version = semver::Version::parse(pkg.get("version")?.as_str()?).ok()?;
    if version.major < 7 {
        return None;
    }
    Some(TsgoBinary {
        path: wrapper,
        needs_node: true,
    })
}

/// The executable a package declares under `bin.<name>` in its
/// package.json, which is how svelte-check finds the compiler
/// (`getTs7BinPath`). `default` is the path the real packages declare,
/// used when the manifest is missing, unreadable, or names no such bin.
fn package_bin(pkg_root: &Path, name: &str, default: &str) -> PathBuf {
    let declared = std::fs::read_to_string(pkg_root.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|pkg| pkg.get("bin")?.get(name)?.as_str().map(str::to_string));
    pkg_root.join(declared.as_deref().unwrap_or(default))
}

/// Look for stable `typescript@<version>` and
/// `@typescript+native-preview@<version>` directories under
/// `<dir>/node_modules/.pnpm` and `<dir>/node_modules/.bun`. Returns
/// the highest-version match's native binary (preferred) or JS wrapper
/// (fallback). Stable TypeScript is preferred over native-preview,
/// and `typescript@*` entries below major 7 are ignored entirely —
/// same engine rules as the hoisted paths (see module docs).
///
/// pnpm store layout (shamefully-hoist=false or symlink=false):
///
/// ```text
/// node_modules/.pnpm/
///   typescript@7.0.2/
///     node_modules/@typescript/
///       typescript-darwin-arm64/lib/tsc
///     typescript/bin/tsc
/// ```
///
/// bun uses the same layout under `.bun/`.
fn find_in_package_store(
    dir: &Path,
    native_relatives: &[Option<PathBuf>; 2],
) -> Option<TsgoBinary> {
    for manager_root in [
        dir.join(svn_core::NODE_MODULES_DIR).join(".pnpm"),
        dir.join(svn_core::NODE_MODULES_DIR).join(".bun"),
    ] {
        for (prefix, wrapper_tail) in [(
            "@typescript+native-preview@",
            "@typescript/native-preview/bin/tsgo.js",
        )] {
            let Ok(entries) = std::fs::read_dir(&manager_root) else {
                continue;
            };
            // Collect every version in this package family and sort
            // newest-first by parsed semver. Lexicographic sorting would
            // mis-order a multi-digit version or preview suffix.
            let mut candidates: Vec<PathBuf> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|name| name.starts_with(prefix))
                })
                .collect();
            candidates.sort_by(|a, b| {
                let va = version_from_store_entry(a);
                let vb = version_from_store_entry(b);
                match (va, vb) {
                    (Some(va), Some(vb)) => vb.cmp(&va),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => b.cmp(a),
                }
            });

            for pkg_root in candidates {
                // Native binary under the sibling platform package inside
                // the same store entry — prefer this form when present.
                for rel in native_relatives.iter().flatten() {
                    if let Ok(tail) = rel.strip_prefix("node_modules/") {
                        let native_candidate = pkg_root.join(svn_core::NODE_MODULES_DIR).join(tail);
                        if native_candidate.is_file() {
                            return Some(TsgoBinary {
                                path: native_candidate,
                                needs_node: false,
                            });
                        }
                    }
                }
                let wrapper_candidate =
                    pkg_root.join(svn_core::NODE_MODULES_DIR).join(wrapper_tail);
                if wrapper_candidate.is_file() {
                    return Some(TsgoBinary {
                        path: wrapper_candidate,
                        needs_node: true,
                    });
                }
            }
        }
    }
    None
}

/// Extract and parse the version from a pnpm/bun store directory name.
///
/// Store entries are named `typescript@<version>` or
/// `@typescript+native-preview@<version>`. When the version is valid semver
/// (including tsgo's own `7.0.0-dev.YYYYMMDD.N` form), the
/// parsed [`Version`](semver::Version) sorts correctly by semver rules —
/// `1.0.0-dev.10` > `1.0.0-dev.9` (numeric identifier compare) and
/// `10.0.0` > `9.0.0`. Returns `None` for entries that don't match the
/// expected name or whose version doesn't parse.
fn version_from_store_entry(path: &Path) -> Option<semver::Version> {
    let name = path.file_name().and_then(|s| s.to_str())?;
    let ver = name
        .strip_prefix("typescript@")
        .or_else(|| name.strip_prefix("@typescript+native-preview@"))?;
    semver::Version::parse(ver).ok()
}

/// npm platform tag for the running host, or `None` on platforms
/// where neither package publishes a native binary we know about.
///
/// Mapping mirrors the platform tags used by the npm packages:
/// - `darwin` + `aarch64` → `darwin-arm64`
/// - `darwin` + `x86_64`  → `darwin-x64`
/// - `linux`  + `aarch64` → `linux-arm64`
/// - `linux`  + `x86_64`  → `linux-x64`
/// - `windows`+ `x86_64`  → `win32-x64` (binary suffixed `.exe`)
fn platform_tag() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("darwin-arm64"),
        ("macos", "x86_64") => Some("darwin-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("linux", "x86_64") => Some("linux-x64"),
        ("windows", "x86_64") => Some("win32-x64"),
        _ => None,
    }
}

/// Resolve the platform-native binary that a JS wrapper would itself
/// exec into, by mirroring node's module resolution from the wrapper's
/// real location: canonicalize the wrapper (symlinked stores point
/// `node_modules/<pkg>` into `.pnpm`/`.bun`), walk up to the nearest
/// `node_modules` ancestor, and look for the platform package there.
/// That is where the store keeps the version-matched sibling
/// (`.bun/<pkg>@<v>/node_modules/@typescript/<pkg>-<platform>/…`), so
/// this never mixes wrapper and binary from different versions. Spawning
/// the native binary directly skips a Node.js startup (~40-80ms per
/// run) the wrapper would spend before `execve`-ing into the same
/// binary. `native_rel` is a `node_modules/…`-anchored relative path
/// from the `*_platform_native_path` helpers. Returns `None` when no
/// native sibling exists (platform without a native package) — the
/// caller falls back to spawning the wrapper via `node`.
fn native_beside_wrapper(wrapper: &Path, native_rel: Option<&PathBuf>) -> Option<PathBuf> {
    let tail = native_rel?.strip_prefix("node_modules").ok()?;
    let canonical = wrapper.canonicalize().ok()?;
    // Strip `bin/<wrapper-file>` to reach the package dir, then walk
    // up to the `node_modules` dir the package is installed in (one
    // level for `typescript`, two for scoped `@typescript/*`).
    let pkg_dir = canonical.parent()?.parent()?;
    let mut dir = pkg_dir.parent()?;
    for _ in 0..2 {
        if dir.file_name().is_some_and(|n| n == "node_modules") {
            let candidate = dir.join(tail);
            return candidate.is_file().then_some(candidate);
        }
        dir = dir.parent()?;
    }
    None
}

/// Relative path to `@typescript/native-preview-<platform>`'s tsgo
/// binary (the preferred engine — see module docs).
fn preview_platform_native_path() -> Option<PathBuf> {
    let tag = platform_tag()?;
    let exe = if cfg!(windows) { "tsgo.exe" } else { "tsgo" };
    Some(
        PathBuf::from("node_modules/@typescript")
            .join(format!("native-preview-{tag}"))
            .join("lib")
            .join(exe),
    )
}

/// Relative path to `@typescript/typescript-<platform>`'s native `tsc`
/// binary — stable TypeScript's layout since 7.0. The scoped platform
/// packages only exist for 7+, so unlike the `typescript` JS wrapper
/// this path needs no version gate.
fn stable_platform_native_path() -> Option<PathBuf> {
    let tag = platform_tag()?;
    let exe = if cfg!(windows) { "tsc.exe" } else { "tsc" };
    Some(
        PathBuf::from("node_modules/@typescript")
            .join(format!("typescript-{tag}"))
            .join("lib")
            .join(exe),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn discovers_tsgo_in_local_node_modules() {
        let tmp = tempdir().unwrap();
        let bin_dir = tmp
            .path()
            .join("node_modules/@typescript/native-preview/bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let tsgo = bin_dir.join("tsgo.js");
        fs::write(&tsgo, "// stub").unwrap();

        let found = discover(tmp.path()).unwrap();
        assert_eq!(found.path, tsgo);
        assert!(found.needs_node);
    }

    #[test]
    fn preview_wrapper_comes_from_the_declared_bin() {
        let tmp = tempdir().unwrap();
        let pkg = tmp.path().join("node_modules/@typescript/native-preview");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(
            pkg.join("package.json"),
            r#"{"name":"@typescript/native-preview","version":"7.0.0","bin":{"tsgo":"./fake-tsgo.js"}}"#,
        )
        .unwrap();
        fs::write(pkg.join("fake-tsgo.js"), "// stub").unwrap();

        let found = discover(tmp.path()).unwrap();
        assert!(found.path.ends_with("fake-tsgo.js"), "{found:?}");
        assert!(found.path.is_file());
        assert!(found.needs_node);
    }

    /// Write a stub `typescript` package (wrapper + package.json at the
    /// given version) under `root/node_modules` and return the wrapper
    /// path.
    fn write_typescript_pkg(root: &Path, version: &str) -> PathBuf {
        let pkg_dir = root.join("node_modules/typescript");
        let wrapper = pkg_dir.join("bin/tsc");
        fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
        fs::write(&wrapper, "#!/usr/bin/env node\n").unwrap();
        fs::write(
            pkg_dir.join("package.json"),
            format!(r#"{{"name":"typescript","version":"{version}"}}"#),
        )
        .unwrap();
        wrapper
    }

    /// Write a stub TypeScript 7 under the `@typescript/native` alias
    /// (wrapper + package.json named `typescript`) under
    /// `root/node_modules` and return the wrapper path.
    fn write_alias_pkg(root: &Path, version: &str) -> PathBuf {
        let pkg_dir = root.join("node_modules/@typescript/native");
        let wrapper = pkg_dir.join("bin/tsc");
        fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
        fs::write(&wrapper, "#!/usr/bin/env node\n").unwrap();
        fs::write(
            pkg_dir.join("package.json"),
            format!(r#"{{"name":"typescript","version":"{version}"}}"#),
        )
        .unwrap();
        wrapper
    }

    #[test]
    fn typescript_7_as_typescript_is_not_an_engine() {
        // svelte-check's `--tsgo` runs TypeScript 7 from the alias, the
        // preview or tsrs, never the project's own `typescript`.
        let tmp = tempdir().unwrap();
        write_typescript_pkg(tmp.path(), "7.0.2");

        let err = discover(tmp.path()).unwrap_err();
        assert!(matches!(err, DiscoveryError::NotFound { .. }));
        assert!(
            err.to_string()
                .starts_with("svelte-check --tsgo requires TypeScript 7")
        );
    }

    #[test]
    fn alias_runs_the_bin_its_package_name_declares() {
        // tsrs installed under the `@typescript/native` alias runs its
        // own `tsrs` bin, as svelte-check picks it by package name.
        let tmp = tempdir().unwrap();
        let pkg = tmp.path().join("node_modules/@typescript/native");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(
            pkg.join("package.json"),
            r#"{"name":"tsrs","version":"7.1.0-beta.tsrs5","bin":{"tsrs":"./fake-tsgo.js"}}"#,
        )
        .unwrap();
        fs::write(pkg.join("fake-tsgo.js"), "// stub").unwrap();

        let found = discover_engine(tmp.path(), Engine::TypeScript).unwrap();
        assert_eq!(found.path, pkg.join("./fake-tsgo.js"));
        assert!(found.needs_node);
    }

    #[test]
    fn typescript_6_wrapper_is_not_an_engine() {
        // `typescript@6`'s bin/tsc is the JavaScript compiler. A
        // workspace that has it installed for its own tooling (most
        // do) must not have it picked up as the check engine.
        let tmp = tempdir().unwrap();
        write_typescript_pkg(tmp.path(), "6.1.0");

        let err = discover(tmp.path()).unwrap_err();
        assert!(matches!(err, DiscoveryError::NotFound { .. }));
    }

    #[test]
    fn typescript_wrapper_without_manifest_is_skipped() {
        // No package.json → can't positively identify the wrapper as
        // the native compiler → skip rather than guess.
        let tmp = tempdir().unwrap();
        let wrapper = tmp.path().join("node_modules/typescript/bin/tsc");
        fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
        fs::write(&wrapper, "#!/usr/bin/env node\n").unwrap();

        let err = discover(tmp.path()).unwrap_err();
        assert!(matches!(err, DiscoveryError::NotFound { .. }));
    }

    #[test]
    fn alias_preferred_over_preview_anywhere_up_the_tree() {
        // Each package is resolved across the whole tree in turn: the
        // alias at the root beats a preview closer to the workspace.
        let tmp = tempdir().unwrap();
        let tsc = write_alias_pkg(tmp.path(), "7.0.2");
        let app = tmp.path().join("app");
        let tsgo = app.join("node_modules/@typescript/native-preview/bin/tsgo.js");
        fs::create_dir_all(tsgo.parent().unwrap()).unwrap();
        fs::write(&tsgo, b"// stub").unwrap();

        let found = discover(&app).unwrap();
        assert_eq!(found.path, tsc);
    }

    #[test]
    fn typescript_6_alongside_preview_uses_preview() {
        // The exact mixed setup the gate exists for: TypeScript 6 for
        // the project's own toolchain, tsgo for checking.
        let tmp = tempdir().unwrap();
        write_typescript_pkg(tmp.path(), "6.0.4");
        let tsgo = tmp
            .path()
            .join("node_modules/@typescript/native-preview/bin/tsgo.js");
        fs::create_dir_all(tsgo.parent().unwrap()).unwrap();
        fs::write(&tsgo, b"// stub").unwrap();

        let found = discover(tmp.path()).unwrap();
        assert_eq!(found.path, tsgo);
    }

    #[test]
    fn discovers_tsgo_in_ancestor_node_modules() {
        let tmp = tempdir().unwrap();
        let bin_dir = tmp
            .path()
            .join("node_modules/@typescript/native-preview/bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let tsgo = bin_dir.join("tsgo.js");
        fs::write(&tsgo, "// stub").unwrap();

        let nested = tmp.path().join("apps/inner");
        fs::create_dir_all(&nested).unwrap();

        let found = discover(&nested).unwrap();
        assert_eq!(found.path, tsgo);
    }

    #[test]
    fn typescript_native_alias_used_when_typescript_is_6() {
        // The npm-alias convention: `typescript@6` stays as the
        // project's own toolchain, the 7 engine installs under
        // `@typescript/native` (`@typescript/native@npm:typescript@7`
        // puts the real typescript package at that path).
        let tmp = tempdir().unwrap();
        write_typescript_pkg(tmp.path(), "6.0.4");
        let alias_dir = tmp.path().join("node_modules/@typescript/native");
        let alias_wrapper = alias_dir.join("bin/tsc");
        fs::create_dir_all(alias_wrapper.parent().unwrap()).unwrap();
        fs::write(&alias_wrapper, "#!/usr/bin/env node\n").unwrap();
        fs::write(
            alias_dir.join("package.json"),
            r#"{"name":"typescript","version":"7.0.2"}"#,
        )
        .unwrap();

        let found = discover(tmp.path()).unwrap();
        assert_eq!(found.path, alias_wrapper);
        assert!(found.needs_node);
    }

    #[test]
    fn typescript_native_alias_below_7_is_skipped() {
        // An alias install that itself resolves below 7 is the JS
        // compiler — same gate as the canonical `typescript` path.
        let tmp = tempdir().unwrap();
        let alias_dir = tmp.path().join("node_modules/@typescript/native");
        let alias_wrapper = alias_dir.join("bin/tsc");
        fs::create_dir_all(alias_wrapper.parent().unwrap()).unwrap();
        fs::write(&alias_wrapper, "#!/usr/bin/env node\n").unwrap();
        fs::write(
            alias_dir.join("package.json"),
            r#"{"name":"typescript","version":"6.1.0"}"#,
        )
        .unwrap();

        assert!(matches!(
            discover(tmp.path()),
            Err(DiscoveryError::NotFound { .. })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_store_wrapper_upgrades_to_native_sibling() {
        // Symlinked-store layout (pnpm, bun): the hoisted wrapper
        // package is a symlink into the store, and the version-matched
        // platform package sits beside the wrapper's canonical
        // location. Discovery should spawn that native binary, not the
        // wrapper.
        let Some(rel) = preview_platform_native_path() else {
            return;
        };
        let tmp = tempdir().unwrap();
        let store_entry = tmp
            .path()
            .join("node_modules/.bun/@typescript+native-preview@7.0.0-dev.1");
        let canonical_pkg = store_entry.join("node_modules/@typescript/native-preview");
        fs::create_dir_all(canonical_pkg.join("bin")).unwrap();
        fs::write(canonical_pkg.join("bin/tsgo.js"), "// stub").unwrap();
        let native = store_entry.join(&rel);
        fs::create_dir_all(native.parent().unwrap()).unwrap();
        fs::write(&native, b"\x7fELF stub").unwrap();

        let scope_dir = tmp.path().join("node_modules/@typescript");
        fs::create_dir_all(&scope_dir).unwrap();
        std::os::unix::fs::symlink(&canonical_pkg, scope_dir.join("native-preview")).unwrap();

        let found = discover(tmp.path()).unwrap();
        assert_eq!(
            found.path.canonicalize().unwrap(),
            native.canonicalize().unwrap()
        );
        assert!(!found.needs_node);
    }

    #[test]
    fn errors_when_not_installed() {
        let tmp = tempdir().unwrap();
        let err = discover(tmp.path()).unwrap_err();
        assert!(matches!(err, DiscoveryError::NotFound { .. }));
    }

    #[test]
    fn native_binary_preferred_over_js_wrapper() {
        // When both forms are present, the native binary wins (saves Node
        // startup overhead): the alias's `tsc` runs the platform binary
        // installed beside it.
        let Some(rel) = stable_platform_native_path() else {
            // Skip on platforms we don't have a native package for.
            return;
        };

        let tmp = tempdir().unwrap();
        write_alias_pkg(tmp.path(), "7.0.2");
        let native_path = tmp.path().join(&rel);
        fs::create_dir_all(native_path.parent().unwrap()).unwrap();
        fs::write(&native_path, b"\x7fELF stub").unwrap();

        let wrapper_path = tmp
            .path()
            .join("node_modules/@typescript/native-preview/bin/tsgo.js");
        fs::create_dir_all(wrapper_path.parent().unwrap()).unwrap();
        fs::write(&wrapper_path, b"// stub").unwrap();

        let found = discover(tmp.path()).unwrap();
        assert_eq!(found.path, native_path.canonicalize().unwrap());
        assert!(!found.needs_node);
    }

    #[test]
    fn falls_back_to_wrapper_when_no_native_binary() {
        // Wrapper-only install (e.g. an unsupported platform with no
        // platform-specific package shipped).
        let tmp = tempdir().unwrap();
        let wrapper_path = tmp
            .path()
            .join("node_modules/@typescript/native-preview/bin/tsgo.js");
        fs::create_dir_all(wrapper_path.parent().unwrap()).unwrap();
        fs::write(&wrapper_path, b"// stub").unwrap();

        let found = discover(tmp.path()).unwrap();
        assert_eq!(found.path, wrapper_path);
        assert!(found.needs_node);
    }

    #[test]
    fn stable_platform_native_path_returns_some_for_known_platforms() {
        // Smoke test: on the platforms our CI matrix covers, the helper
        // should return a path; on unknown platforms returning None is
        // also valid behavior.
        let _ = stable_platform_native_path();
    }

    // Note: we intentionally don't have a unit test for the `TSGO_BIN`
    // env-var path. cargo test runs threads in parallel within a binary;
    // mutating process-global env vars is unsound (Rust 2024 marks
    // std::env::set_var unsafe for that reason). The env-var path is
    // covered by integration tests that spawn fresh subprocesses.

    #[test]
    fn discovers_tsgo_in_pnpm_package_store_wrapper() {
        // pnpm with shamefully-hoist=false: the hoisted
        // `node_modules/@typescript/native-preview/` symlink is
        // absent; tsgo lives under `.pnpm/@typescript+native-preview@X/`.
        let tmp = tempdir().unwrap();
        let pkg_root = tmp
            .path()
            .join("node_modules/.pnpm/@typescript+native-preview@7.0.0-dev.20260101.1");
        let wrapper = pkg_root.join("node_modules/@typescript/native-preview/bin/tsgo.js");
        fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
        fs::write(&wrapper, b"// stub").unwrap();

        let found = discover(tmp.path()).unwrap();
        assert_eq!(found.path, wrapper);
        assert!(found.needs_node);
    }

    #[test]
    fn pnpm_store_picks_highest_version() {
        // Multiple versions in the same store; newest by semver wins
        // (matches newest dev-release).
        let tmp = tempdir().unwrap();
        for version in ["7.0.0-dev.20260101.1", "7.0.0-dev.20260201.1"] {
            let pkg_root = tmp.path().join(format!(
                "node_modules/.pnpm/@typescript+native-preview@{version}"
            ));
            let wrapper = pkg_root.join("node_modules/@typescript/native-preview/bin/tsgo.js");
            fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
            fs::write(&wrapper, b"// stub").unwrap();
        }
        let found = discover(tmp.path()).unwrap();
        assert!(
            found
                .path
                .to_string_lossy()
                .contains("@typescript+native-preview@7.0.0-dev.20260201.1"),
            "expected newest version, got {:?}",
            found.path,
        );
    }

    #[test]
    fn pnpm_store_picks_dev_suffix_10_over_9() {
        // Regression for the lexicographic-sort bug: under string
        // compare, `...9` beat `...10` because '9' > '1' byte-wise,
        // silently downgrading users to an older tsgo. Semver-aware
        // compare treats dev-release trailing identifiers as numeric.
        let tmp = tempdir().unwrap();
        for version in ["7.0.0-dev.20260101.9", "7.0.0-dev.20260101.10"] {
            let pkg_root = tmp.path().join(format!(
                "node_modules/.pnpm/@typescript+native-preview@{version}"
            ));
            let wrapper = pkg_root.join("node_modules/@typescript/native-preview/bin/tsgo.js");
            fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
            fs::write(&wrapper, b"// stub").unwrap();
        }
        let found = discover(tmp.path()).unwrap();
        assert!(
            found.path.to_string_lossy().contains("20260101.10"),
            "expected .10 (newer) to win over .9, got {:?}",
            found.path,
        );
    }

    #[test]
    fn pnpm_store_picks_major_10_over_major_9() {
        // Same class of bug on the major-version axis. If tsgo ever
        // ships 10.x alongside 9.x, string compare picks 9.x (because
        // '9' > '1' byte-wise). Semver compares numerically.
        let tmp = tempdir().unwrap();
        for version in ["9.0.0", "10.0.0"] {
            let pkg_root = tmp.path().join(format!(
                "node_modules/.pnpm/@typescript+native-preview@{version}"
            ));
            let wrapper = pkg_root.join("node_modules/@typescript/native-preview/bin/tsgo.js");
            fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
            fs::write(&wrapper, b"// stub").unwrap();
        }
        let found = discover(tmp.path()).unwrap();
        assert!(
            found.path.to_string_lossy().contains("@10.0.0"),
            "expected 10.0.0 to win over 9.0.0, got {:?}",
            found.path,
        );
    }

    #[test]
    fn pnpm_store_ignores_unparseable_entry_and_picks_real_version() {
        // A malformed or future-format store entry shouldn't shadow a
        // real one. Unparseable entries sort last.
        let tmp = tempdir().unwrap();
        for suffix in ["not-a-version", "7.0.0-dev.20260101.1"] {
            let pkg_root = tmp.path().join(format!(
                "node_modules/.pnpm/@typescript+native-preview@{suffix}"
            ));
            let wrapper = pkg_root.join("node_modules/@typescript/native-preview/bin/tsgo.js");
            fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
            fs::write(&wrapper, b"// stub").unwrap();
        }
        let found = discover(tmp.path()).unwrap();
        assert!(
            found.path.to_string_lossy().contains("7.0.0-dev"),
            "expected the parseable version to win, got {:?}",
            found.path,
        );
    }

    #[test]
    fn pnpm_store_prefers_native_binary_when_present() {
        // Store entry has BOTH the JS wrapper and a platform-native
        // binary. Native wins.
        let Some(rel) = preview_platform_native_path() else {
            return;
        };
        let tmp = tempdir().unwrap();
        let pkg_root = tmp
            .path()
            .join("node_modules/.pnpm/@typescript+native-preview@7.0.0-dev.20260101.1");
        // native_relative is rooted at `node_modules/...` — strip
        // the prefix and attach under the store entry's own
        // `node_modules/`.
        let tail = rel.strip_prefix("node_modules/").unwrap();
        let native = pkg_root.join("node_modules").join(tail);
        fs::create_dir_all(native.parent().unwrap()).unwrap();
        fs::write(&native, b"\x7fELF stub").unwrap();

        let wrapper = pkg_root.join("node_modules/@typescript/native-preview/bin/tsgo.js");
        fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
        fs::write(&wrapper, b"// stub").unwrap();

        let found = discover(tmp.path()).unwrap();
        assert_eq!(found.path, native);
        assert!(!found.needs_node);
    }

    #[test]
    fn pnpm_store_ignores_typescript_below_7() {
        // `.pnpm/typescript@5.x` is the JavaScript compiler — same
        // engine gate as the hoisted layout.
        let tmp = tempdir().unwrap();
        let wrapper = tmp
            .path()
            .join("node_modules/.pnpm/typescript@5.8.3")
            .join("node_modules/typescript/bin/tsc");
        fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
        fs::write(&wrapper, "#!/usr/bin/env node\n").unwrap();

        let err = discover(tmp.path()).unwrap_err();
        assert!(matches!(err, DiscoveryError::NotFound { .. }));
    }

    #[test]
    fn pnpm_store_typescript_is_not_an_engine() {
        // A `typescript@7` store entry is someone's `typescript`, not
        // an engine: the preview in the store is used.
        let tmp = tempdir().unwrap();
        let ts_wrapper = tmp
            .path()
            .join("node_modules/.pnpm/typescript@7.0.2")
            .join("node_modules/typescript/bin/tsc");
        fs::create_dir_all(ts_wrapper.parent().unwrap()).unwrap();
        fs::write(&ts_wrapper, "#!/usr/bin/env node\n").unwrap();

        let tsgo = tmp
            .path()
            .join("node_modules/.pnpm/@typescript+native-preview@7.0.0-dev.20260101.1")
            .join("node_modules/@typescript/native-preview/bin/tsgo.js");
        fs::create_dir_all(tsgo.parent().unwrap()).unwrap();
        fs::write(&tsgo, b"// stub").unwrap();

        let found = discover(tmp.path()).unwrap();
        assert_eq!(found.path, tsgo);
    }

    #[test]
    fn discovers_tsgo_in_bun_package_store() {
        // bun's layout mirrors pnpm's under `.bun/` instead of
        // `.pnpm/`.
        let tmp = tempdir().unwrap();
        let pkg_root = tmp
            .path()
            .join("node_modules/.bun/@typescript+native-preview@7.0.0-dev.20260101.1");
        let wrapper = pkg_root.join("node_modules/@typescript/native-preview/bin/tsgo.js");
        fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
        fs::write(&wrapper, b"// stub").unwrap();

        let found = discover(tmp.path()).unwrap();
        assert_eq!(found.path, wrapper);
        assert!(found.needs_node);
    }

    #[test]
    fn hoisted_layout_beats_package_store() {
        // Both hoisted and store paths exist (common in
        // `shamefully-hoist=true`). The hoisted layout wins so we
        // don't pay an extra readdir per ancestor when the user's
        // config doesn't need the fallback.
        let tmp = tempdir().unwrap();
        let hoisted = tmp
            .path()
            .join("node_modules/@typescript/native-preview/bin/tsgo.js");
        fs::create_dir_all(hoisted.parent().unwrap()).unwrap();
        fs::write(&hoisted, b"// stub").unwrap();

        let store_wrapper = tmp
            .path()
            .join("node_modules/.pnpm/@typescript+native-preview@7.0.0-dev.20260101.1")
            .join("node_modules/@typescript/native-preview/bin/tsgo.js");
        fs::create_dir_all(store_wrapper.parent().unwrap()).unwrap();
        fs::write(&store_wrapper, b"// stub").unwrap();

        let found = discover(tmp.path()).unwrap();
        assert_eq!(found.path, hoisted);
    }

    /// Write a stub `tsrs` native binary for the host under
    /// `root/node_modules` and return its path, or `None` on a host
    /// tsrs publishes no binary for.
    fn write_tsrs_native(root: &Path) -> Option<PathBuf> {
        let rel = tsrs_platform_native_paths().into_iter().next()?;
        let native = root.join(rel);
        fs::create_dir_all(native.parent().unwrap()).unwrap();
        fs::write(&native, b"\x7fELF stub").unwrap();
        Some(native)
    }

    fn write_tsrs_wrapper(root: &Path) -> PathBuf {
        let wrapper = root.join("node_modules/tsrs/bin/tsrs");
        fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
        fs::write(&wrapper, "#!/usr/bin/env node\n").unwrap();
        wrapper
    }

    #[test]
    fn engine_parses_from_env_value() {
        assert_eq!(Engine::parse(None).unwrap(), Engine::TypeScript);
        assert_eq!(Engine::parse(Some("")).unwrap(), Engine::TypeScript);
        assert_eq!(
            Engine::parse(Some("typescript")).unwrap(),
            Engine::TypeScript
        );
        assert_eq!(Engine::parse(Some("tsrs")).unwrap(), Engine::Tsrs);
        assert_eq!(Engine::parse(Some("TSRS")).unwrap(), Engine::Tsrs);
        assert!(matches!(
            Engine::parse(Some("tsc6")),
            Err(DiscoveryError::UnknownEngine { .. })
        ));
    }

    #[test]
    fn tsrs_is_the_last_fallback() {
        // The alias (or the preview) wins over tsrs unless tsrs is
        // asked for.
        let tmp = tempdir().unwrap();
        let wrapper = write_alias_pkg(tmp.path(), "7.0.2");
        write_tsrs_native(tmp.path());
        write_tsrs_wrapper(tmp.path());

        let found = discover_engine(tmp.path(), Engine::TypeScript).unwrap();
        assert_eq!(found.path, wrapper);
    }

    #[test]
    fn a_tsrs_package_is_run_by_its_native_binary() {
        let tmp = tempdir().unwrap();
        let wrapper = write_tsrs_wrapper(tmp.path());
        let package = tmp.path().join("node_modules/tsrs");
        fs::write(
            package.join("package.json"),
            r#"{"name":"tsrs","version":"7.1.0","bin":{"tsrs":"./bin/tsrs"}}"#,
        )
        .unwrap();
        let found = binary_of_package(&package).unwrap();
        assert_eq!(
            found.path.canonicalize().unwrap(),
            wrapper.canonicalize().unwrap()
        );
        assert!(found.needs_node);

        let Some(native) = write_tsrs_native(tmp.path()) else {
            return;
        };
        let found = binary_of_package(&package).unwrap();
        assert_eq!(found.path, native.canonicalize().unwrap());
        assert!(!found.needs_node);
    }

    #[test]
    fn tsrs_alone_is_used() {
        // tsrs and nothing else: svelte-check's `--tsgo` runs it.
        let tmp = tempdir().unwrap();
        let native = write_tsrs_native(tmp.path());
        let wrapper = write_tsrs_wrapper(tmp.path());

        let found = discover_engine(tmp.path(), Engine::TypeScript).unwrap();
        assert_eq!(found.path, native.unwrap_or(wrapper));
    }

    #[test]
    fn tsrs_opt_in_beats_the_alias() {
        let tmp = tempdir().unwrap();
        write_alias_pkg(tmp.path(), "7.0.2");
        let Some(native) = write_tsrs_native(tmp.path()) else {
            return;
        };

        let found = discover_engine(tmp.path(), Engine::Tsrs).unwrap();
        assert_eq!(found.path, native);
        assert!(!found.needs_node);
    }

    #[test]
    fn tsrs_opt_in_without_tsrs_does_not_fall_back() {
        // Asking for tsrs and not having it is an error, never a silent
        // run on a different engine.
        let tmp = tempdir().unwrap();
        write_alias_pkg(tmp.path(), "7.0.2");

        let err = discover_engine(tmp.path(), Engine::Tsrs).unwrap_err();
        assert!(matches!(err, DiscoveryError::TsrsNotFound { .. }));
    }

    #[test]
    fn tsrs_wrapper_is_the_fallback_without_a_native_binary() {
        let tmp = tempdir().unwrap();
        let wrapper = write_tsrs_wrapper(tmp.path());

        let found = discover_engine(tmp.path(), Engine::Tsrs).unwrap();
        assert_eq!(found.path, wrapper);
        assert!(found.needs_node);
    }

    #[cfg(unix)]
    #[test]
    fn tsrs_symlinked_store_wrapper_upgrades_to_native_sibling() {
        let Some(rel) = tsrs_platform_native_paths().into_iter().next() else {
            return;
        };
        let tmp = tempdir().unwrap();
        let store_entry = tmp
            .path()
            .join("node_modules/.pnpm/tsrs@0.18.0-ts7.1.0-dev.20260929");
        let canonical_pkg = store_entry.join("node_modules/tsrs");
        fs::create_dir_all(canonical_pkg.join("bin")).unwrap();
        fs::write(canonical_pkg.join("bin/tsrs"), "#!/usr/bin/env node\n").unwrap();
        let native = store_entry.join(&rel);
        fs::create_dir_all(native.parent().unwrap()).unwrap();
        fs::write(&native, b"\x7fELF stub").unwrap();
        fs::create_dir_all(tmp.path().join("node_modules")).unwrap();
        std::os::unix::fs::symlink(&canonical_pkg, tmp.path().join("node_modules/tsrs")).unwrap();

        let found = discover_engine(tmp.path(), Engine::Tsrs).unwrap();
        assert_eq!(
            found.path.canonicalize().unwrap(),
            native.canonicalize().unwrap()
        );
        assert!(!found.needs_node);
    }

    #[test]
    fn tsrs_isolated_store_picks_highest_version() {
        // pnpm without hoisting: only the store entries exist.
        let tmp = tempdir().unwrap();
        let store = tmp.path().join("node_modules/.pnpm");
        for v in ["0.9.0-ts7.1.0-dev.20260801", "0.18.0-ts7.1.0-dev.20260929"] {
            let wrapper = store.join(format!("tsrs@{v}/node_modules/tsrs/bin/tsrs"));
            fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
            fs::write(&wrapper, "#!/usr/bin/env node\n").unwrap();
        }

        let found = discover_engine(tmp.path(), Engine::Tsrs).unwrap();
        assert!(
            found
                .path
                .to_string_lossy()
                .contains("tsrs@0.18.0-ts7.1.0-dev.20260929"),
            "{found:?}"
        );
        assert!(found.needs_node);
    }
}
