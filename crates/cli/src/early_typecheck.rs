//! Starting TypeScript before the project's configs have loaded.
//!
//! Loading a config runs the project's code. SvelteKit's Vite plugin
//! writes the generated types (`.svelte-kit`) while it loads, and
//! TypeScript reads those files, so the type check normally starts only
//! once the load is over. SvelteKit 3.4.1 and later leave a generated
//! file alone when its text is unchanged, which is the usual case: the
//! project was synced before the check. For those projects TypeScript
//! starts at once, and [`Guard`] says afterwards whether the load wrote
//! anything after all, in which case the caller runs TypeScript again.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The first SvelteKit that leaves every unchanged generated file in
/// place while it syncs. Earlier ones rewrite them all on each load,
/// and delete and recreate some.
const FIRST_QUIET_KIT: (u64, u64, u64) = (3, 4, 1);

/// What a file was when the run started.
type Stamp = (PathBuf, Option<SystemTime>, u64);

/// The generated files as they were before the configs loaded.
pub(crate) struct Guard {
    started: SystemTime,
    generated: Vec<PathBuf>,
    before: Vec<Stamp>,
}

/// A guard when every project of `tsconfigs` can be type-checked while
/// its config loads: its SvelteKit is recent enough, and its tsconfig
/// extends the one SvelteKit generates, which says where the generated
/// files are and that the project was synced before.
pub(crate) fn guard(tsconfigs: &[PathBuf]) -> Option<Guard> {
    if tsconfigs.is_empty() {
        return None;
    }
    let started = SystemTime::now();
    let mut generated = Vec::new();
    for tsconfig in tsconfigs {
        let project = tsconfig.parent()?;
        if !kit_version(project).is_some_and(leaves_unchanged_files) {
            return None;
        }
        let chain = svn_core::tsconfig::load_chain(tsconfig).ok()?;
        let directories = chain
            .iter()
            .find_map(|file| generated_directories(&file.path))?;
        for directory in directories {
            if !generated.contains(&directory) {
                generated.push(directory);
            }
        }
    }
    let before = stamps(&generated);
    Some(Guard {
        started,
        generated,
        before,
    })
}

/// The directories SvelteKit writes while it syncs, when `tsconfig` is
/// the one it generates (`$app/tsconfig`, a package it creates in
/// `node_modules`): that package, and the output directory, whose
/// `types` the tsconfig lists among its `rootDirs`.
fn generated_directories(tsconfig: &Path) -> Option<Vec<PathBuf>> {
    let package = tsconfig.parent()?;
    if tsconfig.file_name()? != "tsconfig.json"
        || package.file_name()? != "$app"
        || package.parent()?.file_name()? != "node_modules"
    {
        return None;
    }
    let text = std::fs::read_to_string(tsconfig).ok()?;
    let config: serde_json::Value = serde_json::from_str(&text).ok()?;
    let output = config
        .get("compilerOptions")?
        .get("rootDirs")?
        .as_array()?
        .iter()
        .filter_map(|dir| dir.as_str())
        .map(|dir| crate::ts7_check::lexical_normalize(&package.join(dir)))
        .find(|dir| dir.file_name().is_some_and(|name| name == "types"))?
        .parent()?
        .to_path_buf();
    output.is_dir().then(|| vec![package.to_path_buf(), output])
}

impl Guard {
    /// A generated file was written, added or removed since the guard
    /// was made.
    pub(crate) fn generated_files_changed(&self) -> bool {
        stamps(&self.generated) != self.before
    }

    /// One of `files` was written since the guard was made: something
    /// else the configs' code does (a plugin that generates sources).
    pub(crate) fn written_since_start<'a>(
        &self,
        files: impl IntoIterator<Item = &'a PathBuf>,
    ) -> bool {
        files.into_iter().any(|file| {
            std::fs::metadata(file)
                .and_then(|meta| meta.modified())
                .is_ok_and(|modified| modified > self.started)
        })
    }
}

/// SvelteKit's record of which source files each route's types were
/// made from. It writes the record on every sync, and no program reads
/// it.
const ROUTE_RECORD: &str = "route_meta_data.json";

/// Every file below `directories` that a program may read, in a fixed
/// order.
fn stamps(directories: &[PathBuf]) -> Vec<Stamp> {
    let mut found = Vec::new();
    let mut pending: Vec<PathBuf> = directories.to_vec();
    while let Some(directory) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_name() == ROUTE_RECORD {
                continue;
            }
            match entry.metadata() {
                Ok(meta) if meta.is_dir() => pending.push(path),
                Ok(meta) => found.push((path, meta.modified().ok(), meta.len())),
                Err(_) => found.push((path, None, 0)),
            }
        }
    }
    found.sort();
    found
}

/// The version of the `@sveltejs/kit` that `project` resolves.
fn kit_version(project: &Path) -> Option<String> {
    let mut dir = Some(project);
    while let Some(d) = dir {
        let manifest = d
            .join("node_modules")
            .join("@sveltejs")
            .join("kit")
            .join("package.json");
        if let Ok(text) = std::fs::read_to_string(&manifest) {
            let manifest: serde_json::Value = serde_json::from_str(&text).ok()?;
            return manifest.get("version")?.as_str().map(str::to_owned);
        }
        dir = d.parent();
    }
    None
}

/// `version` is [`FIRST_QUIET_KIT`] or later. A prerelease of that very
/// version comes before it.
fn leaves_unchanged_files(version: String) -> bool {
    let (core, prerelease) = match version.split_once('-') {
        Some((core, _)) => (core, true),
        None => (version.as_str(), false),
    };
    let core = core.split_once('+').map_or(core, |(core, _)| core);
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    let (Some(Some(major)), Some(Some(minor)), Some(Some(patch)), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let found = (major, minor, patch);
    found > FIRST_QUIET_KIT || (found == FIRST_QUIET_KIT && !prerelease)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet(version: &str) -> bool {
        leaves_unchanged_files(version.to_owned())
    }

    #[test]
    fn versions_from_the_first_quiet_one_on() {
        assert!(quiet("3.4.1"));
        assert!(quiet("3.5.3"));
        assert!(quiet("3.10.0"));
        assert!(quiet("4.0.0-next.1"));
        assert!(quiet("3.4.1+build.5"));
    }

    #[test]
    fn earlier_versions_and_unreadable_ones() {
        assert!(!quiet("3.4.0"));
        assert!(!quiet("3.1.0"));
        assert!(!quiet("2.70.4"));
        assert!(!quiet("3.4.1-next.2"));
        assert!(!quiet("3.4"));
        assert!(!quiet("latest"));
    }

    /// A project synced by SvelteKit `version`, and its tsconfig.
    fn synced_project(root: &Path, version: &str) -> PathBuf {
        let kit = root.join("node_modules/@sveltejs/kit");
        std::fs::create_dir_all(&kit).unwrap();
        std::fs::write(
            kit.join("package.json"),
            format!(r#"{{ "name": "@sveltejs/kit", "version": "{version}" }}"#),
        )
        .unwrap();
        let app = root.join("node_modules/$app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(
            app.join("tsconfig.json"),
            r#"{ "compilerOptions": { "rootDirs": ["../..", "../../.svelte-kit/types"] } }"#,
        )
        .unwrap();
        std::fs::create_dir_all(root.join(".svelte-kit/types")).unwrap();
        std::fs::write(root.join(".svelte-kit/types/app.d.ts"), "export {};").unwrap();
        let tsconfig = root.join("tsconfig.json");
        std::fs::write(&tsconfig, r#"{ "extends": "$app/tsconfig" }"#).unwrap();
        tsconfig
    }

    #[test]
    fn a_project_that_does_not_extend_the_generated_tsconfig_gets_no_guard() {
        let dir = tempfile::tempdir().unwrap();
        let tsconfig = synced_project(dir.path(), "3.5.3");
        std::fs::write(&tsconfig, "{}").unwrap();
        assert!(guard(&[tsconfig]).is_none());
    }

    #[test]
    fn a_project_that_was_never_synced_gets_no_guard() {
        let dir = tempfile::tempdir().unwrap();
        let tsconfig = synced_project(dir.path(), "3.5.3");
        std::fs::remove_dir_all(dir.path().join(".svelte-kit")).unwrap();
        assert!(guard(&[tsconfig]).is_none());
    }

    #[test]
    fn an_older_kit_gets_no_guard() {
        let dir = tempfile::tempdir().unwrap();
        let tsconfig = synced_project(dir.path(), "2.70.4");
        assert!(guard(&[tsconfig]).is_none());
    }

    #[test]
    fn the_guard_sees_a_generated_file_written_added_or_removed() {
        let dir = tempfile::tempdir().unwrap();
        let tsconfig = synced_project(dir.path(), "3.5.3");
        let generated = dir.path().join(".svelte-kit/types/app.d.ts");

        let unchanged = guard(std::slice::from_ref(&tsconfig)).unwrap();
        assert!(!unchanged.generated_files_changed());

        let rewritten = guard(std::slice::from_ref(&tsconfig)).unwrap();
        std::fs::write(&generated, "export {}; // longer").unwrap();
        assert!(rewritten.generated_files_changed());

        let added = guard(std::slice::from_ref(&tsconfig)).unwrap();
        std::fs::write(dir.path().join("node_modules/$app/env.d.ts"), "").unwrap();
        assert!(added.generated_files_changed());

        let record = guard(std::slice::from_ref(&tsconfig)).unwrap();
        std::fs::write(
            dir.path().join(".svelte-kit/types/route_meta_data.json"),
            "{}",
        )
        .unwrap();
        assert!(!record.generated_files_changed());

        let removed = guard(std::slice::from_ref(&tsconfig)).unwrap();
        std::fs::remove_file(&generated).unwrap();
        assert!(removed.generated_files_changed());
    }
}
