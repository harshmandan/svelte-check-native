//! Which TypeScript the project has, and so which mode svelte-check runs
//! in. A port of svelte-check's `typescriptVersions.ts` and
//! `ts7/typescript.ts`, messages included.
//!
//! - TypeScript 7.1+ as `typescript` (or tsrs 7.1+ with no TypeScript
//!   5/6 as `typescript`) implies the TypeScript 7 mode (content
//!   mappers).
//! - TypeScript 5/6 as `typescript` keeps the default (`--tsgo`) mode,
//!   whose engine is TypeScript 7 under `@typescript/native`,
//!   `@typescript/native-preview` or tsrs.
//! - No `typescript`, or TypeScript 7.0 as `typescript`, can't run the
//!   default mode: [`typescript6_problem`] says why.
//!
//! svelte-check resolves `typescript` from its own install location for
//! the mode switch (`require.resolve('typescript/package.json')`), and
//! tsrs and the engine from the project. Our equivalent of that location
//! is the directory of the running binary: inside the project's
//! `node_modules` for an npm install, so its ancestors reach the same
//! `typescript` svelte-check's would.

use std::path::{Path, PathBuf};

/// The npm alias for TypeScript 7 while TypeScript 6 is `typescript`.
pub const TS7_ALIAS: &str = "@typescript/native";

/// tsrs, a Rust port of TypeScript 7, under its own name.
pub const TSRS: &str = "tsrs";

/// How to install TypeScript 7.1 or higher.
pub const INSTALL_TYPESCRIPT_7: &str = "Install a TypeScript 7.1 or higher\n\
    or, to keep TypeScript 6 as `typescript`, next to it: npm install --save-dev @typescript/native@npm:typescript@^7.1";

/// An installed package: its version and package.json.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundPackage {
    /// How it's imported: `typescript`, the alias, or `tsrs`.
    pub module_name: &'static str,
    pub version: String,
    pub package_json: PathBuf,
}

/// `major.minor` of a version string, `parseInt` style: leading digits
/// of the first two dot-separated parts, `None` where there are none.
pub fn parse_version(version: &str) -> (Option<u64>, Option<u64>) {
    let mut parts = version.split('.');
    let int = |part: Option<&str>| {
        let digits: String = part?.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    };
    (int(parts.next()), int(parts.next()))
}

/// 7.1 or newer, the first version with content mappers.
pub fn is_supported_typescript7(version: &str) -> bool {
    match parse_version(version) {
        (Some(major), _) if major > 7 => true,
        (Some(7), Some(minor)) => minor >= 1,
        _ => false,
    }
}

fn major(version: &str) -> Option<u64> {
    parse_version(version).0
}

/// A package resolved from `directory` the way Node resolves
/// `<name>/package.json`: the nearest `node_modules/<name>` above it.
pub fn find_package(module_name: &'static str, directory: &Path) -> Option<FoundPackage> {
    directory.ancestors().find_map(|dir| {
        let package_json = dir
            .join("node_modules")
            .join(module_name)
            .join("package.json");
        let text = std::fs::read_to_string(&package_json).ok()?;
        let manifest: serde_json::Value = serde_json::from_str(&text).ok()?;
        let version = manifest
            .get("version")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        Some(FoundPackage {
            module_name,
            version,
            package_json,
        })
    })
}

/// Why svelte-check runs its TypeScript 7 mode without being asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImpliedTs7 {
    /// TypeScript 7.1+ as `typescript`.
    TypeScript { version: String },
    /// tsrs 7.1+, with no `typescript` or TypeScript 7.0 as `typescript`.
    Tsrs { version: String },
}

/// The TypeScript 7.1+ that makes svelte-check use its TypeScript 7
/// mode without the flag (`getImpliedTypeScript7`). Next to TypeScript
/// 5 or 6 as `typescript`, tsrs (like the alias) needs the flag.
pub fn implied_typescript7(own_location: &Path, project_directory: &Path) -> Option<ImpliedTs7> {
    let typescript = find_package("typescript", own_location);
    if let Some(ts) = &typescript {
        if is_supported_typescript7(&ts.version) {
            return Some(ImpliedTs7::TypeScript {
                version: ts.version.clone(),
            });
        }
        if major(&ts.version).is_some_and(|m| m < 7) {
            return None;
        }
    }
    find_package(TSRS, project_directory)
        .filter(|tsrs| is_supported_typescript7(&tsrs.version))
        .map(|tsrs| ImpliedTs7::Tsrs {
            version: tsrs.version,
        })
}

/// Why the default mode can't run, if it can't (`getTypeScript6Problem`):
/// it needs TypeScript 5 or 6 as `typescript`.
pub fn typescript6_problem(own_location: &Path) -> Option<String> {
    let Some(ts) = find_package("typescript", own_location) else {
        return Some(
            "svelte-check requires TypeScript, but it could not find the `typescript` package. \
             Install TypeScript 6 with: npm install --save-dev typescript@^6\n\
             For the experimental TypeScript 7 support, see \
             https://github.com/sveltejs/language-tools/tree/master/packages/svelte-check#typescript-7-experimental"
                .to_string(),
        );
    };
    if major(&ts.version).is_some_and(|m| m < 7) {
        return None;
    }
    Some(format!(
        "svelte-check found TypeScript {} as `typescript` ({}), which it doesn't support: \
         its default mode needs TypeScript 5 or 6, its experimental TypeScript 7 support needs \
         TypeScript 7.1 or higher.\n{INSTALL_TYPESCRIPT_7}\n\
         or install TypeScript 6: npm install --save-dev typescript@^6",
        ts.version,
        ts.package_json.display()
    ))
}

/// The TypeScript 7 the TypeScript 7 mode runs (`resolveTypeScript7`):
/// from the tsconfig directory, `typescript`, the alias, then tsrs; the
/// first 7.1+ wins. The error is svelte-check's message.
pub fn resolve_typescript7(tsconfig_directory: &Path) -> Result<FoundPackage, String> {
    let found: Vec<FoundPackage> = ["typescript", TS7_ALIAS, TSRS]
        .into_iter()
        .filter_map(|name| find_package(name, tsconfig_directory))
        .collect();
    if let Some(supported) = found.iter().find(|p| is_supported_typescript7(&p.version)) {
        return Ok(supported.clone());
    }
    let requirement = "svelte-check --experimental-ts7 requires TypeScript 7.1 or higher";
    let detail = match found
        .iter()
        .find(|p| major(&p.version).is_some_and(|m| m >= 7))
    {
        Some(ts7) => format!(
            "{requirement}, found {} ({}). TypeScript 7.0 has no content mappers, so it would \
             silently skip Svelte files.",
            ts7.version,
            ts7.package_json.display()
        ),
        None => {
            let listed = if found.is_empty() {
                "none".to_string()
            } else {
                found
                    .iter()
                    .map(|p| format!("{} {}", p.module_name, p.version))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!(
                "{requirement} in the project, as `typescript`, as `{TS7_ALIAS}` or as `{TSRS}` \
                 (found {listed})."
            )
        }
    };
    Err(format!("{detail}\n{INSTALL_TYPESCRIPT_7}"))
}

/// The TypeScript 7 mode supports Svelte 5 only (`assertSvelte5`): the
/// error when the project's `svelte` resolves to an older major. An
/// unresolvable `svelte` is no error.
pub fn svelte4_problem(tsconfig_directory: &Path) -> Option<String> {
    let svelte = find_package("svelte", tsconfig_directory)?;
    major(&svelte.version).filter(|m| *m < 5).map(|_| {
        format!(
            "svelte-check --experimental-ts7 supports Svelte 5 only, found Svelte {}",
            svelte.version
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(root: &Path, name: &str, version: &str) {
        let dir = root.join("node_modules").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("package.json"),
            format!(r#"{{"name":"{name}","version":"{version}"}}"#),
        )
        .unwrap();
    }

    #[test]
    fn versions_compare_like_svelte_check() {
        assert!(is_supported_typescript7("7.1.0"));
        assert!(is_supported_typescript7("7.1.0-beta.tsrs7"));
        assert!(is_supported_typescript7("7.1.0-dev.20261124.1"));
        assert!(is_supported_typescript7("8.0.0"));
        assert!(!is_supported_typescript7("7.0.2"));
        assert!(!is_supported_typescript7("6.0.3"));
        assert!(!is_supported_typescript7(""));
    }

    #[test]
    fn typescript_7_1_implies_the_mode() {
        let tmp = tempfile::tempdir().unwrap();
        install(tmp.path(), "typescript", "7.1.0");
        assert_eq!(
            implied_typescript7(tmp.path(), tmp.path()),
            Some(ImpliedTs7::TypeScript {
                version: "7.1.0".into()
            })
        );
        assert!(typescript6_problem(tmp.path()).is_some());
    }

    #[test]
    fn tsrs_implies_the_mode_only_without_typescript_5_or_6() {
        let tmp = tempfile::tempdir().unwrap();
        install(tmp.path(), "tsrs", "7.1.0-beta.tsrs5");
        assert!(matches!(
            implied_typescript7(tmp.path(), tmp.path()),
            Some(ImpliedTs7::Tsrs { .. })
        ));
        install(tmp.path(), "typescript", "7.0.2");
        assert!(matches!(
            implied_typescript7(tmp.path(), tmp.path()),
            Some(ImpliedTs7::Tsrs { .. })
        ));
        install(tmp.path(), "typescript", "6.0.3");
        assert_eq!(implied_typescript7(tmp.path(), tmp.path()), None);
        assert_eq!(typescript6_problem(tmp.path()), None);
    }

    #[test]
    fn default_mode_problems() {
        let tmp = tempfile::tempdir().unwrap();
        let none = typescript6_problem(tmp.path()).unwrap();
        assert!(none.starts_with("svelte-check requires TypeScript, but it could not find"));
        install(tmp.path(), "typescript", "7.0.2");
        let seven = typescript6_problem(tmp.path()).unwrap();
        assert!(seven.starts_with("svelte-check found TypeScript 7.0.2 as `typescript` ("));
        assert!(seven.ends_with("or install TypeScript 6: npm install --save-dev typescript@^6"));
    }

    #[test]
    fn resolving_typescript_7_reports_what_it_found() {
        let tmp = tempfile::tempdir().unwrap();
        let none = resolve_typescript7(tmp.path()).unwrap_err();
        assert!(none.contains("(found none)."), "{none}");
        install(tmp.path(), "typescript", "6.0.3");
        let six = resolve_typescript7(tmp.path()).unwrap_err();
        assert!(six.contains("(found typescript 6.0.3)."), "{six}");
        install(tmp.path(), TS7_ALIAS, "7.0.2");
        let seven = resolve_typescript7(tmp.path()).unwrap_err();
        assert!(seven.contains("found 7.0.2 ("), "{seven}");
        install(tmp.path(), TSRS, "7.1.0-beta.tsrs5");
        let tsrs = resolve_typescript7(tmp.path()).unwrap();
        assert_eq!(tsrs.module_name, TSRS);
    }

    #[test]
    fn svelte_4_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(svelte4_problem(tmp.path()), None);
        install(tmp.path(), "svelte", "4.2.19");
        assert_eq!(
            svelte4_problem(tmp.path()).as_deref(),
            Some("svelte-check --experimental-ts7 supports Svelte 5 only, found Svelte 4.2.19")
        );
    }
}
