//! End to end through the TypeScript 7 mode: the repository's own
//! TypeScript 7.1 (`@typescript/native`) reads a `.svelte` file through
//! our content mapper and reports in the original file; a project that
//! maps no `.svelte` file fails the way svelte-check does.

#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A workspace whose `node_modules/@typescript` is the repository's and
/// whose `svelte` is the one `scripts/upstream-emit` pins, or `None`
/// when either isn't installed.
fn workspace(dir: &Path, content_mappers: bool) -> Option<()> {
    workspace_with(
        dir,
        content_mappers,
        "<script lang=\"ts\">\n\tlet count: number = 'one';\n</script>\n\n<p>{count}</p>\n",
    )
}

fn workspace_with(dir: &Path, content_mappers: bool, component: &str) -> Option<()> {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let typescript = repo.join("node_modules/@typescript").canonicalize().ok()?;
    let version = std::fs::read_to_string(typescript.join("native/package.json")).ok()?;
    if !version.contains("\"version\": \"7.1") && !version.contains("\"version\":\"7.1") {
        return None;
    }
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("node_modules")).unwrap();
    std::os::unix::fs::symlink(&typescript, dir.join("node_modules/@typescript")).unwrap();
    // The virtual code references Svelte's types, as svelte2tsx's does.
    let svelte = repo
        .join("scripts/upstream-emit/node_modules/svelte")
        .canonicalize()
        .ok()?;
    std::os::unix::fs::symlink(&svelte, dir.join("node_modules/svelte")).unwrap();
    let mappers = if content_mappers {
        r#", "contentMappers": [{ "package": "@sveltejs/ts-content-mapper" }]"#
    } else {
        ""
    };
    std::fs::write(
        dir.join("tsconfig.json"),
        format!(
            r#"{{ "compilerOptions": {{ "strict": true, "module": "esnext", "moduleResolution": "bundler", "target": "esnext", "skipLibCheck": true }}, "include": ["src/**/*"]{mappers} }}"#
        ),
    )
    .unwrap();
    std::fs::write(dir.join("src/App.svelte"), component).unwrap();
    Some(())
}

fn run(ws: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
        .args([
            "--workspace",
            ws.to_str().unwrap(),
            "--experimental-ts7",
            "--output",
            "machine",
        ])
        .env_remove("TSGO_BIN")
        .env("CLAUDECODE", "")
        .output()
        .expect("binary should run")
}

#[test]
fn svelte_files_are_checked_through_the_content_mapper() {
    let tmp = tempfile::tempdir().unwrap();
    if workspace(tmp.path(), true).is_none() {
        return;
    }
    let out = run(tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(
            r#"ERROR "src/App.svelte" 2:6 "Type 'string' is not assignable to type 'number'.""#
        ),
        "{out:?}"
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn a_project_without_content_mappers_fails() {
    let tmp = tempfile::tempdir().unwrap();
    if workspace(tmp.path(), false).is_none() {
        return;
    }
    let out = run(tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(r#" FAILURE "No Svelte file is part of the TypeScript program of "#),
        "{out:?}"
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn generated_code_problems_svelte2tsx_avoids_are_not_reported() {
    // A repeated event handler gets its own `createElement` call (no
    // duplicate property), and a `bind:contentRect` assignment sits in
    // an ignore region of the virtual code.
    let tmp = tempfile::tempdir().unwrap();
    let component = "<script lang=\"ts\">\n\tlet r: DOMRectReadOnly = $state(undefined as any);\n\tconst a = () => {};\n</script>\n\n<div on:click={a} on:click bind:contentRect={r}></div>\n";
    if workspace_with(tmp.path(), true, component).is_none() {
        return;
    }
    let out = run(tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains(" 0 ERRORS "), "{out:?}");
}
