//! A run nothing has changed for is answered from the previous run's
//! stored results, and a run something has changed for is not.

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
        .prefix("run-cache-scratch-")
        .tempdir_in(repo_root)
        .expect("tempdir in repo")
}

struct Run {
    /// The diagnostics lines, without their timestamps.
    diagnostics: Vec<String>,
    /// Whether the run was answered from the stored results.
    replayed: bool,
}

fn run(workspace: &Path, extra: &[&str]) -> Run {
    let out = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
        .env("TSGO_BIN", support::generated_source_compiler())
        .args(["--workspace", workspace.to_str().unwrap()])
        .args(["--output", "machine", "--timings"])
        .args(extra)
        .env_remove("SVN_DISABLE_REPLAY")
        .output()
        .expect("binary should run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    Run {
        diagnostics: stdout
            .lines()
            .filter(|l| l.contains(" ERROR ") || l.contains(" WARNING "))
            .map(|l| l.split_once(' ').map_or(l, |(_, rest)| rest).to_string())
            .collect(),
        replayed: stderr.contains("nothing changed (replayed)"),
    }
}

/// Run until a run is answered from the stored results. A run is only
/// stored when every file it read was written before it began, which a
/// run started right after the fixture was written may not see.
fn run_until_replayed(workspace: &Path) -> Run {
    for _ in 0..5 {
        let run = run(workspace, &[]);
        if run.replayed {
            return run;
        }
        std::thread::sleep(std::time::Duration::from_millis(1100));
    }
    panic!("no run was answered from the stored results");
}

const BROKEN: &str = "<script lang=\"ts\">\n  const n: number = 'text';\n</script>\n\n<p>{n}</p>\n";
const FIXED: &str = "<script lang=\"ts\">\n  const n: number = 1;\n</script>\n\n<p>{n}</p>\n";

#[test]
fn an_unchanged_workspace_is_answered_from_the_previous_run() {
    let ws = workspace_temp();
    let root = ws.path();
    write(
        &root.join("tsconfig.json"),
        r#"{ "compilerOptions": { "strict": true, "noEmit": true, "target": "es2022", "module": "esnext", "moduleResolution": "bundler", "skipLibCheck": true }, "include": ["src/**/*"] }"#,
    );
    write(&root.join("src/App.svelte"), BROKEN);
    write(&root.join("src/lib.ts"), "export const one = 1;\n");

    let first = run(root, &[]);
    assert!(!first.replayed, "the first run has nothing to replay");
    assert_eq!(first.diagnostics.len(), 1, "{:?}", first.diagnostics);

    let again = run_until_replayed(root);
    assert_eq!(again.diagnostics, first.diagnostics);

    // What is checked differs, so the stored results don't answer it.
    let other_flags = run(root, &["--disable-enhance"]);
    assert!(!other_flags.replayed);
    run_until_replayed(root);

    // An edited component is checked again.
    write(&root.join("src/App.svelte"), FIXED);
    let fixed = run(root, &[]);
    assert!(!fixed.replayed);
    assert!(fixed.diagnostics.is_empty(), "{:?}", fixed.diagnostics);
    run_until_replayed(root);

    // So is an edited module...
    write(
        &root.join("src/lib.ts"),
        "export const one: number = 'one';\n",
    );
    let module_broken = run(root, &[]);
    assert!(!module_broken.replayed);
    assert_eq!(module_broken.diagnostics.len(), 1);
    run_until_replayed(root);

    // ...and a new component.
    write(&root.join("src/Other.svelte"), BROKEN);
    let created = run(root, &[]);
    assert!(!created.replayed);
    assert_eq!(created.diagnostics.len(), 2, "{:?}", created.diagnostics);
}

#[test]
fn the_kill_switch_turns_it_off() {
    let ws = workspace_temp();
    let root = ws.path();
    write(
        &root.join("tsconfig.json"),
        r#"{ "compilerOptions": { "strict": true, "noEmit": true, "module": "esnext", "moduleResolution": "bundler", "skipLibCheck": true }, "include": ["src/**/*"] }"#,
    );
    write(&root.join("src/App.svelte"), FIXED);
    run_until_replayed(root);
    let out = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
        .env("TSGO_BIN", support::generated_source_compiler())
        .args(["--workspace", root.to_str().unwrap()])
        .args(["--output", "machine", "--timings"])
        .env("SVN_DISABLE_REPLAY", "1")
        .output()
        .expect("binary should run");
    assert!(!String::from_utf8_lossy(&out.stderr).contains("nothing changed"));
}

/// A path and its content.
type File = (&'static str, &'static str);

/// What it is, the import, the files there at first, the one created,
/// and whether the check fails before and after.
type Case = (
    &'static str,
    &'static str,
    &'static [File],
    File,
    bool,
    bool,
);

/// Modules outside the tsconfig's `include`, reached only by imports.
#[test]
fn a_module_created_where_an_import_looks_is_seen() {
    const NUMBER: &str = "export const v: number = 1;\n";
    const TEXT: &str = "export const v: string = 'x';\n";
    let cases: [Case; 8] = [
        (
            "a file is taken before a directory's index",
            "../ext/foo",
            &[("ext/foo/index.ts", NUMBER)],
            ("ext/foo.ts", TEXT),
            false,
            true,
        ),
        (
            "a missing module",
            "../ext/foo",
            &[],
            ("ext/foo.ts", NUMBER),
            true,
            false,
        ),
        (
            "a missing component",
            "../ext/Foo.svelte",
            &[],
            (
                "ext/Foo.svelte",
                "<script module lang=\"ts\">\n  export const v: number = 1;\n</script>\n",
            ),
            true,
            false,
        ),
        (
            "an earlier target of a `paths` entry",
            "@ext/foo",
            &[("second/foo.ts", NUMBER)],
            ("first/foo.ts", TEXT),
            false,
            true,
        ),
        (
            "a package.json `imports` target",
            "#ext/foo",
            &[],
            ("ext/foo.ts", NUMBER),
            true,
            false,
        ),
        (
            "a directory's own package.json",
            "../ext/foo",
            &[("ext/foo/index.ts", NUMBER), ("ext/foo/other.ts", TEXT)],
            ("ext/foo/package.json", r#"{ "types": "./other.ts" }"#),
            false,
            true,
        ),
        (
            "a linked workspace package's file",
            "@ws/linked/foo",
            &[("linked/package.json", r#"{ "name": "@ws/linked" }"#)],
            ("linked/foo.ts", NUMBER),
            true,
            false,
        ),
        (
            "a linked workspace package's `exports` target",
            "@ws/exports/foo",
            &[(
                "exports/package.json",
                r#"{ "name": "@ws/exports", "exports": { "./*": { "types": "./src/*.ts" } } }"#,
            )],
            ("exports/src/foo.ts", NUMBER),
            true,
            false,
        ),
    ];
    std::thread::scope(|scope| {
        for (what, import, files, created, fails_before, fails_after) in cases {
            scope.spawn(move || {
                let ws = workspace_temp();
                let root = ws.path();
                write(
                    &root.join("tsconfig.json"),
                    r#"{ "compilerOptions": { "strict": true, "noEmit": true, "target": "es2022", "module": "esnext", "moduleResolution": "bundler", "allowImportingTsExtensions": true, "skipLibCheck": true, "paths": { "@ext/*": ["./first/*", "./second/*"] } }, "include": ["src/**/*"] }"#,
                );
                write(
                    &root.join("package.json"),
                    r##"{ "name": "app", "imports": { "#ext/*": "./ext/*.ts" } }"##,
                );
                write(
                    &root.join("src/a.ts"),
                    &format!("import {{ v }} from '{import}';\nexport const n: number = v;\n"),
                );
                write(&root.join("src/App.svelte"), FIXED);
                for (path, content) in files {
                    write(&root.join(path), content);
                }
                #[cfg(unix)]
                for package in ["linked", "exports"] {
                    let link = root.join("node_modules/@ws").join(package);
                    fs::create_dir_all(link.parent().unwrap()).unwrap();
                    std::os::unix::fs::symlink(root.join(package), link).unwrap();
                }
                if cfg!(not(unix)) && import.starts_with("@ws/") {
                    return;
                }
                let before = run_until_replayed(root);
                assert_eq!(!before.diagnostics.is_empty(), fails_before, "{what}: before: {:?}", before.diagnostics);

                write(&root.join(created.0), created.1);
                let after = run(root, &[]);
                assert!(!after.replayed, "{what}: replayed");
                assert_eq!(!after.diagnostics.is_empty(), fails_after, "{what}: after: {:?}", after.diagnostics);

                // And it is still answered from storage afterwards, until
                // the module is gone again.
                run_until_replayed(root);
                fs::remove_file(root.join(created.0)).unwrap();
                let removed = run(root, &[]);
                assert!(!removed.replayed, "{what}: replayed after the removal");
                assert_eq!(removed.diagnostics, before.diagnostics, "{what}: after the removal");
            });
        }
    });
}
