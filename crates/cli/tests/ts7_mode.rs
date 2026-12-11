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

/// The program's own problems stop the check before the files' types,
/// as svelte-check's TypeScript 7 mode reports them: with `allowJs` and
/// no `noEmit`, emitting would overwrite `util.js` (TS5055), and the
/// type error in the component is not reported. Nothing is written.
#[test]
fn problems_emitting_would_have_stop_the_check() {
    let tmp = tempfile::tempdir().unwrap();
    let component = "<script lang=\"ts\">\n\timport { greeting } from './util.js';\n\tlet n: number = greeting;\n</script>\n\n<p>{n}</p>\n";
    if workspace_with(tmp.path(), true, component).is_none() {
        return;
    }
    std::fs::write(
        tmp.path().join("src/util.js"),
        "export const greeting = 'hi';\n",
    )
    .unwrap();
    let config = tmp.path().join("tsconfig.json");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        text.replace("\"strict\": true", "\"strict\": true, \"allowJs\": true"),
    )
    .unwrap();

    let out = run(tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(r#"ERROR "tsconfig.json" 1:1 "Cannot write file "#)
            && stdout.contains("because it would overwrite input file."),
        "{out:?}"
    );
    assert!(!stdout.contains("src/App.svelte"), "{out:?}");
    let mut written: Vec<_> = std::fs::read_dir(tmp.path().join("src"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    written.sort();
    assert_eq!(written, ["App.svelte", "util.js"], "nothing may be emitted");

    // With `noEmit`, there is nothing to overwrite and the files are checked.
    std::fs::write(
        &config,
        text.replace(
            "\"strict\": true",
            "\"strict\": true, \"allowJs\": true, \"noEmit\": true",
        ),
    )
    .unwrap();
    let out = run(tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(
            r#"ERROR "src/App.svelte" 3:6 "Type 'string' is not assignable to type 'number'.""#
        ),
        "{out:?}"
    );
}

/// Outside the TypeScript 7 mode the compiler is never told to run
/// external code, whatever the tsconfig declares: the components are
/// checked through generated files, and a mapper running beside those
/// would check each one a second time. The compiler then says the
/// declared mappers need the flag, on the tsconfig, as it does for
/// `svelte-check --tsgo` (4.7.9).
#[test]
fn the_default_mode_does_not_run_a_declared_content_mapper() {
    let tmp = tempfile::tempdir().unwrap();
    if workspace(tmp.path(), true).is_none() {
        return;
    }
    let out = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
        .args(["--workspace", tmp.path().to_str().unwrap()])
        .args(["--output", "machine"])
        .env_remove("TSGO_BIN")
        .env("CLAUDECODE", "")
        .output()
        .expect("binary should run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let on_component = stdout
        .lines()
        .filter(|l| l.contains(r#"ERROR "src/App.svelte""#))
        .count();
    assert_eq!(on_component, 1, "{stdout}");
    assert!(
        stdout.contains(r#"ERROR "tsconfig.json" 1:"#)
            && stdout.contains(
                "Content mappers require the '--runExternalCode' command line flag to be enabled."
            ),
        "{stdout}"
    );
    assert!(stdout.contains("COMPLETED 2 FILES 2 ERRORS"), "{stdout}");
}

#[test]
fn an_error_on_a_bind_key_covers_the_name_alone() {
    // The content mapper's span map has no segment for the key's quotes,
    // so the range is `bind:checked`, not `bind:checked=` (svelte-check's
    // own range in this mode).
    let tmp = tempfile::tempdir().unwrap();
    let component = "<script lang=\"ts\">\n\tlet count = $state(0);\n</script>\n\n<input bind:checked={count} type=\"checkbox\" />\n";
    if workspace_with(tmp.path(), true, component).is_none() {
        return;
    }
    let out = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
        .args([
            "--workspace",
            tmp.path().to_str().unwrap(),
            "--experimental-ts7",
            "--output",
            "machine-verbose",
        ])
        .env_remove("TSGO_BIN")
        .env("CLAUDECODE", "")
        .output()
        .expect("binary should run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(r#""start":{"line":4,"character":7},"end":{"line":4,"character":19}"#),
        "{stdout}"
    );
}

#[test]
fn an_error_outside_a_component_has_no_source() {
    // svelte-check labels only a component's errors in this mode; a `.ts`
    // file's come through with no source, and the human line ends at the
    // message's space.
    let tmp = tempfile::tempdir().unwrap();
    let component = "<script lang=\"ts\">\n\tconst n: number = 'x';\n</script>\n";
    if workspace_with(tmp.path(), true, component).is_none() {
        return;
    }
    std::fs::write(
        tmp.path().join("src/err.ts"),
        "export const s: string = 1;\n",
    )
    .unwrap();
    let output = |format: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
            .args([
                "--workspace",
                tmp.path().to_str().unwrap(),
                "--experimental-ts7",
                "--output",
                format,
            ])
            .env_remove("TSGO_BIN")
            .env("CLAUDECODE", "")
            .env("NO_COLOR", "1")
            .output()
            .expect("binary should run");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let verbose = output("machine-verbose");
    let line = |file: &str| {
        verbose
            .lines()
            .find(|l| l.contains(&format!(r#""filename":"src/{file}""#)))
            .unwrap_or_else(|| panic!("no error in {file}: {verbose}"))
            .to_string()
    };
    assert!(!line("err.ts").contains(r#""source""#), "{verbose}");
    assert!(line("App.svelte").contains(r#""source":"ts""#), "{verbose}");
    let human = output("human");
    assert!(
        human.contains("Error: Type 'number' is not assignable to type 'string'. \n"),
        "{human}"
    );
    assert!(
        human.contains("Error: Type 'string' is not assignable to type 'number'. (ts)\n"),
        "{human}"
    );
}
