//! `.svelte` files imported through package.json `imports`.
//!
//! SvelteKit's `"imports": { "#lib/*": "./src/lib/*" }` sends
//! `import Card from '#lib/Card.svelte'` to `src/lib/Card.svelte`, where
//! no generated type file sits: the component's types live in the
//! overlay's mirror of the source tree, and `rootDirs` only joins the
//! two trees for relative imports. svelte-check turns such entries into
//! `paths` entries, which get the same mirror candidate as the user's
//! own `paths`; every other import keeps the compiler's native
//! package.json resolution.
//!
//! A port of svelte-check's `getPackageImportPaths`
//! (`packages/svelte-check/src/incremental.ts`), rule for rule: it is
//! deliberately conservative, since `paths` and `imports` pick between
//! overlapping patterns differently.

use std::path::{Component, Path, PathBuf};

/// The `imports` entries of the package owning the tsconfig in
/// `tsconfig_dir`, as `paths` entries with absolute targets, in the
/// package's key order. `user_patterns` are the keys of the user's own
/// `paths`: an entry either of them could match is left out, so the
/// user's mapping wins.
///
/// An entry is used only when its key starts with `#`, its target is a
/// string inside the package starting with `./` (no `.`, `..` or
/// `node_modules` segment after the first), and pattern and target have
/// the same number of `*` (at most one). Then:
///
/// - no `*`: both end in `.svelte`;
/// - a trailing `*` on both (`#lib/*` → `./src/lib/*`): narrowed to
///   `#lib/*.svelte`, unless the package has that key itself (the more
///   specific entry Node picks for `.svelte` imports);
/// - otherwise both suffixes end in `.svelte`.
///
/// A wildcard entry is dropped when another key (other than its `*` /
/// `*.svelte` twins) starts with its prefix: the broader `paths` entry
/// would bypass the more specific one.
pub(crate) fn package_import_paths(
    tsconfig_dir: &Path,
    user_patterns: &[&str],
) -> Vec<(String, PathBuf)> {
    let Some(dir) = tsconfig_dir
        .ancestors()
        .find(|dir| dir.join("package.json").exists())
    else {
        return Vec::new();
    };
    let Some(imports) = std::fs::read_to_string(dir.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|pkg| match pkg.get("imports") {
            Some(serde_json::Value::Object(imports)) => Some(imports.clone()),
            _ => None,
        })
    else {
        return Vec::new();
    };

    let patterns: Vec<&str> = imports
        .keys()
        .map(String::as_str)
        .filter(|pattern| pattern.starts_with('#'))
        .collect();
    let mut paths = Vec::new();
    for &pattern in &patterns {
        let Some(target) = imports.get(pattern).and_then(serde_json::Value::as_str) else {
            continue;
        };
        if !target.starts_with("./")
            || target
                .split('/')
                .skip(1)
                .any(|segment| matches!(segment, ".." | "." | "node_modules"))
        {
            continue;
        }

        let pattern_parts: Vec<&str> = pattern.split('*').collect();
        let target_parts: Vec<&str> = target.split('*').collect();
        if pattern_parts.len() > 2 || target_parts.len() != pattern_parts.len() {
            continue;
        }

        let (key, svelte_target) = if let [prefix, suffix] = pattern_parts[..] {
            let target_suffix = target_parts[1];
            let svelte_twin = format!("{prefix}*.svelte");
            let entry = if suffix.is_empty() && target_suffix.is_empty() {
                if patterns.contains(&svelte_twin.as_str()) {
                    // Node picks the more specific `*.svelte` entry.
                    continue;
                }
                (svelte_twin.clone(), format!("{target}.svelte"))
            } else if suffix.ends_with(".svelte") && target_suffix.ends_with(".svelte") {
                (pattern.to_string(), target.to_string())
            } else {
                continue;
            };
            let star = format!("{prefix}*");
            let twins = [pattern, star.as_str(), svelte_twin.as_str()];
            if patterns
                .iter()
                .any(|other| !twins.contains(other) && other.starts_with(prefix))
            {
                // The broader `paths` entry would bypass a more specific one.
                continue;
            }
            entry
        } else {
            if !pattern.ends_with(".svelte") || !target.ends_with(".svelte") {
                continue;
            }
            (pattern.to_string(), target.to_string())
        };

        let key_prefix = key.split('*').next().unwrap_or_default();
        if user_patterns.iter().any(|user| {
            let user_prefix = user.split('*').next().unwrap_or_default();
            user_prefix.starts_with(key_prefix) || key_prefix.starts_with(user_prefix)
        }) {
            // The user's `paths` win when both could match an import.
            continue;
        }
        paths.push((key, resolve(dir, &svelte_target)));
    }
    paths
}

/// `path.resolve(dir, target)` for a target already known to stay
/// inside `dir`: joined, with `.` and empty segments dropped.
fn resolve(dir: &Path, target: &str) -> PathBuf {
    let mut out = dir.to_path_buf();
    for component in Path::new(target).components() {
        match component {
            Component::Normal(segment) => out.push(segment),
            Component::ParentDir => {
                out.pop();
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths_for(package_json: &str, user_patterns: &[&str]) -> Vec<(String, String)> {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("package.json"), package_json).unwrap();
        let app = tmp.path().join("app");
        std::fs::create_dir(&app).unwrap();
        package_import_paths(&app, user_patterns)
            .into_iter()
            .map(|(key, target)| {
                let target = target.strip_prefix(tmp.path()).unwrap();
                (key, target.to_string_lossy().replace('\\', "/"))
            })
            .collect()
    }

    fn pairs(entries: &[(&str, &str)]) -> Vec<(String, String)> {
        entries
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn sveltekit_lib_wildcard_is_narrowed_to_svelte_files() {
        let got = paths_for(
            r##"{ "imports": { "#lib": "./src/lib/index.js", "#lib/*": "./src/lib/*" } }"##,
            &[],
        );
        assert_eq!(got, pairs(&[("#lib/*.svelte", "src/lib/*.svelte")]));
    }

    #[test]
    fn entries_outside_the_rules_are_skipped() {
        let got = paths_for(
            r##"{ "imports": {
                "#cond/*": { "types": "./types/*", "default": "./src/*" },
                "#pkg": "some-package",
                "#up/*": "./../outside/*",
                "#dot/*": "./src/./x/*",
                "#nm/*": "./node_modules/x/*",
                "#mismatch/*": "./src/lib/x.js",
                "#card.svelte": "./card",
                "#ts/*.js": "./src/*.ts",
                "#ui/*": "./src/ui/*.svelte",
                "#two/*/*": "./src/*/*",
                "#app.svelte": "./src/App.svelte",
                "#comp/*.svelte": "./src/comp/*.svelte",
                "noHash/*": "./src/*"
            } }"##,
            &[],
        );
        assert_eq!(
            got,
            pairs(&[
                ("#app.svelte", "src/App.svelte"),
                ("#comp/*.svelte", "src/comp/*.svelte"),
            ])
        );
    }

    #[test]
    fn an_explicit_svelte_twin_wins_over_the_bare_wildcard() {
        let got = paths_for(
            r##"{ "imports": { "#lib/*": "./src/lib/*", "#lib/*.svelte": "./src/ui/*.svelte" } }"##,
            &[],
        );
        assert_eq!(got, pairs(&[("#lib/*.svelte", "src/ui/*.svelte")]));
    }

    #[test]
    fn a_wildcard_with_a_nested_key_is_left_alone() {
        let got = paths_for(
            r##"{ "imports": { "#lib/*": "./src/lib/*", "#lib/server/*": "./src/server/*" } }"##,
            &[],
        );
        assert_eq!(
            got,
            pairs(&[("#lib/server/*.svelte", "src/server/*.svelte")])
        );
    }

    #[test]
    fn user_paths_with_an_overlapping_prefix_win() {
        let package = r##"{ "imports": { "#lib/*": "./src/lib/*", "#ui/*": "./src/ui/*" } }"##;
        let got = paths_for(package, &["#lib/*", "$lib/*"]);
        assert_eq!(got, pairs(&[("#ui/*.svelte", "src/ui/*.svelte")]));
        let got = paths_for(package, &["#*"]);
        assert!(got.is_empty());
    }

    #[test]
    fn no_imports_field_means_no_paths() {
        assert!(paths_for(r#"{ "name": "x" }"#, &[]).is_empty());
        assert!(paths_for(r#"{ "imports": [] }"#, &[]).is_empty());
    }
}
