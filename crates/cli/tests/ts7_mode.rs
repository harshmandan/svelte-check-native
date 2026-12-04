//! End to end through the TypeScript 7 mode: the repository's own
//! TypeScript 7.1 (`@typescript/native`) reads a `.svelte` file through
//! our content mapper and reports in the original file; a project that
//! maps no `.svelte` file fails the way svelte-check does.

#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A workspace whose `node_modules/@typescript` is the repository's,
/// or `None` when the repository has no TypeScript 7.1 alias installed.
fn workspace(dir: &Path, content_mappers: bool) -> Option<()> {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let typescript = repo.join("node_modules/@typescript").canonicalize().ok()?;
    let version = std::fs::read_to_string(typescript.join("native/package.json")).ok()?;
    if !version.contains("\"version\": \"7.1") && !version.contains("\"version\":\"7.1") {
        return None;
    }
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("node_modules")).unwrap();
    std::os::unix::fs::symlink(&typescript, dir.join("node_modules/@typescript")).unwrap();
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
    std::fs::write(
        dir.join("src/App.svelte"),
        "<script lang=\"ts\">\n\tlet count: number = 'one';\n</script>\n\n<p>{count}</p>\n",
    )
    .unwrap();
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
