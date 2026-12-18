//! A component whose script switches between JavaScript and TypeScript
//! gets its overlay under the other extension, and the one the previous
//! run wrote is gone before the compiler reads the cache: the compiler
//! prefers `.ts` when the `.js` overlay is imported, so a stale one
//! would be read in place of the new.

#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::fs;
use std::path::Path;
use std::process::Command;

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create dir");
    }
    fs::write(path, content).expect("write fixture file");
}

/// A scratch workspace inside the repo, where the compiler is found by
/// walking up to the repo's `node_modules`.
fn workspace_temp() -> tempfile::TempDir {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    tempfile::Builder::new()
        .prefix("lang-switch-scratch-")
        .tempdir_in(repo_root)
        .expect("tempdir in repo")
}

fn run(workspace: &Path) {
    let out = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
        .env("TSGO_BIN", support::generated_source_compiler())
        .args(["--workspace", workspace.to_str().unwrap()])
        .args(["--output", "machine"])
        .output()
        .expect("binary should run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn the_overlay_of_the_other_language_is_removed() {
    let ws = workspace_temp();
    let root = ws.path();
    write(
        &root.join("tsconfig.json"),
        r#"{ "compilerOptions": { "strict": true, "noEmit": true, "allowJs": true, "target": "es2022", "module": "esnext", "moduleResolution": "bundler", "skipLibCheck": true }, "include": ["src/**/*"] }"#,
    );
    let component = root.join("src/App.svelte");
    let overlays = root.join(".svelte-check/svelte/src");
    let (ts, js) = (
        overlays.join("App.svelte.svn.ts"),
        overlays.join("App.svelte.svn.js"),
    );

    write(
        &component,
        "<script lang=\"ts\">\n  const n: number = 1;\n</script>\n\n<p>{n}</p>\n",
    );
    run(root);
    assert!(ts.is_file() && !js.exists());

    write(
        &component,
        "<script>\n  const n = 1;\n</script>\n\n<p>{n}</p>\n",
    );
    run(root);
    assert!(js.is_file() && !ts.exists());

    write(
        &component,
        "<script lang=\"ts\">\n  const n: number = 2;\n</script>\n\n<p>{n}</p>\n",
    );
    run(root);
    assert!(ts.is_file() && !js.exists());
}
