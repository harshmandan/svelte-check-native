//! `<N> FILES` denominator parity with upstream svelte-check.
//!
//! Upstream's COMPLETED denominator is `|entries ∪ files-with-
//! diagnostics|` (index.ts `writeDiagnostics`, fed by
//! `getSvelteDiagnosticsForIncremental`), where `entries` is every
//! `.svelte` + Kit file discovered by `findFiles` WORKSPACE-WIDE —
//! only node_modules / dot-dir / `--ignore` filtering, no tsconfig
//! `include`/`exclude` scoping (incremental.ts `emitSvelteFiles`).
//! When `--diagnostic-sources` disables both `svelte` and `css`,
//! `getSvelteDiagnosticsForIncremental` returns no entry records at
//! all (index.ts early return), so the denominator collapses to just
//! the files that produced TS diagnostics.
//!
//! These tests lock both halves of that rule:
//!   1. A tsconfig whose `include` covers only a subtree must NOT
//!      shrink the denominator — out-of-scope `.svelte` files still
//!      count (they were discovered, and upstream counts them).
//!   2. A js-only invocation counts only diagnostic-bearing files.

#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create dir");
    }
    fs::write(path, content).expect("write fixture file");
}

/// A scratch workspace created INSIDE the repo.
///
/// The compiler is discovered by walking up for `node_modules`, so a
/// workspace in the system temp dir has no engine to check with. These
/// tests used to dodge that by passing `--diagnostic-sources svelte`,
/// which skipped tsgo entirely — an idiom built on the very divergence
/// from upstream that has since been fixed, and one that made this
/// suite structurally unable to notice it. Rooting the scratch dir in
/// the repo lets the real engine run, the way every fixture suite does.
fn workspace_temp() -> tempfile::TempDir {
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    tempfile::Builder::new()
        .prefix("denominator-scratch-")
        .tempdir_in(repo_root)
        .expect("tempdir in repo")
}

/// Extract `N` from the machine-output `… COMPLETED N FILES …` line.
fn completed_files(stdout: &str) -> Option<u64> {
    let line = stdout.lines().find(|l| l.contains("COMPLETED"))?;
    let mut words = line.split_whitespace();
    while let Some(w) = words.next() {
        if w == "COMPLETED" {
            let n = words.next()?.parse().ok()?;
            assert_eq!(
                words.next(),
                Some("FILES"),
                "unexpected COMPLETED shape: {line}"
            );
            return Some(n);
        }
    }
    None
}

#[test]
fn scoped_tsconfig_include_does_not_shrink_the_denominator() {
    let bin = env!("CARGO_BIN_EXE_svelte-check-native");
    let ws = workspace_temp();
    let root = ws.path();

    // Include covers only src/**; the .svelte file under other/ is
    // out of project scope but still discovered — upstream counts it.
    write(
        &root.join("tsconfig.json"),
        r#"{ "include": ["src/**/*"] }"#,
    );
    write(
        &root.join("src/App.svelte"),
        "<script>let a = 1;</script><p>{a}</p>",
    );
    write(
        &root.join("other/Out.svelte"),
        "<script>let b = 2;</script><p>{b}</p>",
    );
    // A Kit route file — upstream's findFiles counts kit files too.
    write(
        &root.join("src/routes/+page.ts"),
        "export function load() { return {}; }\n",
    );

    // `--diagnostic-sources svelte` exercises the entries half of the
    // denominator. It no longer skips tsgo — TS diagnostics run on every
    // source selection, matching upstream — so the count below is the
    // real discovery count, not an artefact of a skipped phase.
    let output = Command::new(bin)
        .env("TSGO_BIN", support::generated_source_compiler())
        .args([
            "--workspace",
            root.to_str().unwrap(),
            "--tsconfig",
            root.join("tsconfig.json").to_str().unwrap(),
            "--output",
            "machine",
            "--diagnostic-sources",
            "svelte",
        ])
        .output()
        .expect("binary should run");
    let stdout = String::from_utf8_lossy(&output.stdout);

    // 2 .svelte files (one in scope, one out) + 1 kit file.
    assert_eq!(
        completed_files(&stdout),
        Some(3),
        "expected the workspace-wide discovery count. stdout:\n{stdout}"
    );
}

#[test]
fn js_only_sources_count_only_files_with_diagnostics() {
    let bin = env!("CARGO_BIN_EXE_svelte-check-native");
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    // Clean fixture (expected.json: clean) with a real tsconfig and a
    // repo-root tsgo install reachable via node_modules walk-up.
    let fixture = crate_dir
        .join("../../fixtures/bugs/170-dotted-rune-variants-shims")
        .canonicalize()
        .expect("fixture 170 should exist");

    let output = Command::new(bin)
        .env("TSGO_BIN", support::generated_source_compiler())
        .args([
            "--workspace",
            fixture.to_str().unwrap(),
            "--tsconfig",
            fixture.join("tsconfig.json").to_str().unwrap(),
            "--output",
            "machine",
            "--diagnostic-sources",
            "js",
        ])
        .output()
        .expect("binary should run");
    let stdout = String::from_utf8_lossy(&output.stdout);

    // No svelte/css sources → upstream produces no per-entry records;
    // the fixture is clean, so no file carries a diagnostic either.
    assert_eq!(
        completed_files(&stdout),
        Some(0),
        "js-only runs count only diagnostic-bearing files. stdout:\n{stdout}"
    );
}

#[test]
fn solution_root_is_checked_as_written() {
    // A project-references solution root is not swapped for one of its
    // references: svelte-check extends the solution itself, so every
    // component under the workspace is discovered and counted, the run
    // stays anchored where the user pointed it, and — the solution
    // listing no sources — the compiler checks nothing.
    let bin = env!("CARGO_BIN_EXE_svelte-check-native");
    let ws = workspace_temp();
    let root = ws.path();

    write(
        &root.join("tsconfig.json"),
        r#"{
            "files": [],
            "references": [{ "path": "./app-a" }, { "path": "./app-b" }]
        }"#,
    );
    for app in ["app-a", "app-b"] {
        write(
            &root.join(app).join("tsconfig.json"),
            r#"{
                "compilerOptions": { "composite": true, "paths": { "$lib/*": ["./src/lib/*"] } },
                "include": ["src/**/*"]
            }"#,
        );
        write(
            &root.join(app).join("src/App.svelte"),
            "<script lang=\"ts\">const a: number = \"x\";</script><p>{a}</p>",
        );
    }

    // `--diagnostic-sources svelte` still runs the type checker.
    let output = Command::new(bin)
        .env("TSGO_BIN", support::generated_source_compiler())
        .args([
            "--workspace",
            root.to_str().unwrap(),
            "--output",
            "machine",
            "--diagnostic-sources",
            "svelte",
        ])
        .output()
        .expect("binary should run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        !stderr.contains("redirected workspace to"),
        "the workspace must not be relocated. stderr:\n{stderr}"
    );
    assert_eq!(
        completed_files(&stdout),
        Some(2),
        "both apps' components enter the denominator. stdout:\n{stdout}"
    );
    assert!(
        stdout.contains(" 0 ERRORS"),
        "a solution root type-checks nothing. stdout:\n{stdout}"
    );
}

/// Every `--diagnostic-sources` selection still runs the type checker.
///
/// On the command surface we mirror, upstream calls
/// `runTypeScriptDiagnostics` unconditionally and consults
/// `diagnosticSources` only for seeding svelte/css records
/// (`index.ts:444-510` vs `:324-330`). We used to gate the whole
/// emit->tsgo pipeline on the `js` source, so `--diagnostic-sources
/// svelte` reported zero type errors and exited 0 on a workspace full of
/// them — a run that checked nothing, indistinguishable from a clean one.
#[test]
fn type_errors_surface_for_every_diagnostic_source_selection() {
    let bin = env!("CARGO_BIN_EXE_svelte-check-native");
    let ws = workspace_temp();
    let root = ws.path();

    write(
        &root.join("tsconfig.json"),
        r#"{ "extends": "../fixtures/bugs/_shared/tsconfig.base.json", "include": ["src/**/*"] }"#,
    );
    write(
        &root.join("src/bad.ts"),
        "export const x: number = \"not a number\";\n",
    );

    for sources in ["js", "svelte", "css", "ts"] {
        let output = Command::new(bin)
            .env("TSGO_BIN", support::generated_source_compiler())
            .args([
                "--workspace",
                root.to_str().unwrap(),
                "--tsconfig",
                root.join("tsconfig.json").to_str().unwrap(),
                "--output",
                "machine",
                "--diagnostic-sources",
                sources,
            ])
            .output()
            .expect("binary should run");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("ERROR"),
            "--diagnostic-sources {sources} reported no type error. stdout:\n{stdout}"
        );
    }
}

/// Symlinked files count and get checked; symlinked directories do not.
///
/// We walk with `follow_links = false`, so a symlink to a file reports
/// `is_symlink()` rather than `is_file()` — a bare `is_file()` filter
/// dropped it entirely, meaning a symlinked `+page.svelte` got no
/// overlay, was never type-checked, and lost its route autotyping.
/// Upstream's `fdir` admits symlinked files (`utils.ts:63-75`) while
/// descending neither side's symlinked directories.
#[cfg(unix)]
#[test]
fn symlinked_files_are_discovered_but_symlinked_dirs_are_not() {
    let bin = env!("CARGO_BIN_EXE_svelte-check-native");
    let ws = workspace_temp();
    let root = ws.path();

    write(
        &root.join("tsconfig.json"),
        r#"{ "include": ["src/**/*"] }"#,
    );
    write(
        &root.join("real/Linked.svelte"),
        "<script>let a = 1;</script><p>{a}</p>",
    );
    write(
        &root.join("outside/Hidden.svelte"),
        "<script>let b = 2;</script><p>{b}</p>",
    );
    write(
        &root.join("src/App.svelte"),
        "<script>let c = 3;</script><p>{c}</p>",
    );
    std::os::unix::fs::symlink("../real/Linked.svelte", root.join("src/Linked.svelte"))
        .expect("file symlink");
    std::os::unix::fs::symlink("../outside", root.join("src/linkeddir")).expect("dir symlink");

    let output = Command::new(bin)
        .env("TSGO_BIN", support::generated_source_compiler())
        .args([
            "--workspace",
            root.to_str().unwrap(),
            "--tsconfig",
            root.join("tsconfig.json").to_str().unwrap(),
            "--output",
            "machine",
        ])
        .output()
        .expect("binary should run");
    let stdout = String::from_utf8_lossy(&output.stdout);

    // real/Linked.svelte, outside/Hidden.svelte, src/App.svelte and the
    // symlink src/Linked.svelte — but NOT a second copy of Hidden.svelte
    // reached by descending src/linkeddir.
    assert_eq!(
        completed_files(&stdout),
        Some(4),
        "symlinked files must count once; symlinked dirs must not be descended. stdout:\n{stdout}"
    );
}

/// Runs the check on `root` with only Svelte diagnostics, returning the
/// `<N> FILES` count.
fn files_with_svelte_sources(root: &Path) -> Option<u64> {
    let output = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
        .env("TSGO_BIN", support::generated_source_compiler())
        .args([
            "--workspace",
            root.to_str().unwrap(),
            "--output",
            "machine",
            "--diagnostic-sources",
            "svelte",
        ])
        .output()
        .expect("binary should run");
    completed_files(&String::from_utf8_lossy(&output.stdout))
}

/// Hooks and params files of the project, and copies of them in a
/// nested example app (as the svelte.dev tutorial keeps its apps).
fn project_with_nested_example_app(root: &Path) {
    write(
        &root.join("tsconfig.json"),
        r#"{ "include": ["src/**/*"] }"#,
    );
    for dir in ["", "examples/app/"] {
        write(
            &root.join(format!("{dir}src/hooks.server.js")),
            "export const handle = ({ event, resolve }) => resolve(event);\n",
        );
        write(
            &root.join(format!("{dir}src/server-hooks.js")),
            "export const handle = ({ event, resolve }) => resolve(event);\n",
        );
        write(
            &root.join(format!("{dir}src/params/slug.js")),
            "export const match = (param) => param.length > 0;\n",
        );
    }
}

#[test]
fn sveltekit_plugin_paths_are_the_projects_own() {
    // SvelteKit's Vite plugin resolves every `files` path against the
    // Vite root, and svelte-check reads them from the plugin, so only
    // the project's own `src/hooks.server` and `src/params` are kit
    // files; the example app's copies, which end the same way, are not.
    let ws = workspace_temp();
    let root = ws.path();
    project_with_nested_example_app(root);
    write(
        &root.join("vite.config.js"),
        "import { sveltekit } from '@sveltejs/kit/vite';\n\
         export default { plugins: [sveltekit()] };\n",
    );
    assert_eq!(files_with_svelte_sources(root), Some(2));
}

#[test]
fn sveltekit_plugin_options_paths_are_the_projects_own() {
    let ws = workspace_temp();
    let root = ws.path();
    project_with_nested_example_app(root);
    write(
        &root.join("vite.config.js"),
        "import { sveltekit } from '@sveltejs/kit/vite';\n\
         export default { plugins: [sveltekit({ files: { hooks: { server: 'src/server-hooks' } } })] };\n",
    );
    assert_eq!(files_with_svelte_sources(root), Some(2));
}

#[test]
fn svelte_config_paths_match_anywhere() {
    // A `svelte.config.js` is read as written: its relative paths (and
    // the defaults) match a file in any directory that ends with them.
    let ws = workspace_temp();
    let root = ws.path();
    project_with_nested_example_app(root);
    write(&root.join("svelte.config.js"), "export default {};\n");
    assert_eq!(files_with_svelte_sources(root), Some(4));
}

#[test]
fn sveltekit_plugin_found_through_a_plugins_variable() {
    // svelte.dev's shape: the plugins in a top-level variable, the
    // SvelteKit plugin behind a TypeScript assertion.
    let ws = workspace_temp();
    let root = ws.path();
    project_with_nested_example_app(root);
    write(
        &root.join("vite.config.ts"),
        "import { sveltekit } from '@sveltejs/kit/vite';\n\
         import type { PluginOption, UserConfig } from 'vite';\n\
         const plugins: PluginOption[] = [sveltekit() as PluginOption];\n\
         const config: UserConfig = { plugins };\n\
         export default config;\n",
    );
    assert_eq!(files_with_svelte_sources(root), Some(2));
}
