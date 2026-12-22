//! Naming files (`svelte-check-native a.svelte`, `--files-from`) reports
//! only on them, in both modes, with imports resolved as in a full check.

#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const MAPPED: &str = r#", "contentMappers": [{ "package": "@sveltejs/ts-content-mapper" }]"#;

/// A project with an error in each of three files. `A.svelte` passes a
/// wrong prop to `B.svelte`, which only a check that reads both sees.
fn project(extra: &str) -> Option<tempfile::TempDir> {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let typescript = repo.join("node_modules/@typescript").canonicalize().ok()?;
    let version = std::fs::read_to_string(typescript.join("native/package.json")).ok()?;
    let svelte = repo
        .join("scripts/upstream-emit/node_modules/svelte")
        .canonicalize()
        .ok()?;
    if !version.contains("\"version\": \"7.1") {
        return None;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("src/lib")).unwrap();
    std::fs::create_dir_all(dir.join("node_modules")).unwrap();
    std::os::unix::fs::symlink(&typescript, dir.join("node_modules/@typescript")).unwrap();
    std::os::unix::fs::symlink(&svelte, dir.join("node_modules/svelte")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
    write(
        "tsconfig.json",
        &format!(
            r#"{{ "compilerOptions": {{ "strict": true, "module": "esnext", "moduleResolution": "bundler", "target": "esnext", "skipLibCheck": true }}, "include": ["src/**/*"]{extra} }}"#
        ),
    );
    write(
        "src/A.svelte",
        "<script lang=\"ts\">\n\timport B from './lib/B.svelte';\n</script>\n\n<B size=\"big\" />\n",
    );
    write(
        "src/lib/B.svelte",
        "<script lang=\"ts\">\n\tlet { size }: { size: number } = $props();\n\tconst text: string = size;\n</script>\n\n<p>{text}</p>\n",
    );
    write("src/lib/util.ts", "export const n: number = 'one';\n");
    write("src/Clean.svelte", "<p>hi</p>\n");
    Some(tmp)
}

fn command(ws: &Path, args: &[&str], generated: bool) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"));
    cmd.args(["--output", "machine"])
        .args(args)
        .current_dir(ws)
        .env_remove("TSGO_BIN")
        .env("CLAUDECODE", "");
    if generated {
        cmd.env("TSGO_BIN", support::generated_source_compiler());
    }
    cmd
}

/// The files with errors, sorted, and the output.
fn check(ws: &Path, args: &[&str], generated: bool) -> (Vec<String>, Output) {
    let out = command(ws, args, generated).output().unwrap();
    (files_with_errors(&out), out)
}

fn files_with_errors(out: &Output) -> Vec<String> {
    let mut files: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| Some(l.split_once(" ERROR \"")?.1.split_once('"')?.0.to_string()))
        .collect();
    files.sort();
    files
}

fn completed(out: &Output) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout.lines().find(|l| l.contains(" COMPLETED "));
    line.and_then(|l| l.split_once(" COMPLETED "))
        .map(|(_, counts)| counts.to_string())
        .unwrap_or_else(|| panic!("no COMPLETED line: {out:?}"))
}

/// Each mode with the project it checks.
fn modes() -> Vec<(bool, tempfile::TempDir)> {
    [(false, MAPPED), (true, "")]
        .into_iter()
        .filter_map(|(generated, extra)| Some((generated, project(extra)?)))
        .collect()
}

#[test]
fn only_the_named_files_are_reported() {
    for (generated, tmp) in modes() {
        let ws = tmp.path();
        let (all, _) = check(ws, &[], generated);
        assert_eq!(
            all,
            ["src/A.svelte", "src/lib/B.svelte", "src/lib/util.ts"],
            "generated: {generated}"
        );
        // The wrong prop is found through the import of a file not named.
        let (found, out) = check(ws, &["src/A.svelte"], generated);
        assert_eq!(found, ["src/A.svelte"], "{out:?}");
        assert!(completed(&out).starts_with("1 FILES 1 ERRORS"), "{out:?}");
        assert_eq!(out.status.code(), Some(1));

        let (found, out) = check(ws, &["src/lib/util.ts", "src/Clean.svelte"], generated);
        assert_eq!(found, ["src/lib/util.ts"], "{out:?}");

        let (found, out) = check(ws, &["src/Clean.svelte"], generated);
        assert!(found.is_empty(), "{out:?}");
        assert!(completed(&out).starts_with("1 FILES 0 ERRORS"), "{out:?}");
        assert_eq!(out.status.code(), Some(0));

        // A directory stands for what is in it, and paths are relative
        // to where the command runs.
        let (found, out) = check(ws, &["src/lib"], generated);
        assert_eq!(found, ["src/lib/B.svelte", "src/lib/util.ts"], "{out:?}");
        let out = command(
            &ws.join("src"),
            &["--workspace", "..", "A.svelte"],
            generated,
        )
        .output()
        .unwrap();
        assert_eq!(files_with_errors(&out), ["src/A.svelte"], "{out:?}");

        // A full run after a narrowed one still reports everything.
        assert_eq!(check(ws, &[], generated).0, all);
    }
}

#[test]
fn files_can_come_from_a_list() {
    for (generated, tmp) in modes() {
        for list in ["src/A.svelte\nREADME.md\n", "src/A.svelte\0README.md\0"] {
            let mut child = command(tmp.path(), &["--files-from", "-"], generated)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(list.as_bytes())
                .unwrap();
            let out = child.wait_with_output().unwrap();
            assert_eq!(files_with_errors(&out), ["src/A.svelte"], "{out:?}");
        }
    }
}

#[test]
fn a_list_with_nothing_to_check_is_not_a_full_check() {
    for (generated, tmp) in modes() {
        let ws = tmp.path();
        std::fs::write(ws.join("empty"), "").unwrap();
        std::fs::write(ws.join("notes.md"), "").unwrap();
        for args in [&["--files-from", "empty"][..], &["notes.md"], &["gone.ts"]] {
            let (_, out) = check(ws, args, generated);
            assert!(completed(&out).starts_with("0 FILES 0 ERRORS"), "{out:?}");
            assert_eq!(out.status.code(), Some(0));
        }
        let (_, out) = check(ws, &["gone.ts"], generated);
        assert!(String::from_utf8_lossy(&out.stderr).contains("gone.ts: no such file"));
        let (_, out) = check(ws, &["--files-from", "nowhere"], generated);
        assert_eq!(out.status.code(), Some(2), "{out:?}");
    }
}

#[test]
fn a_file_outside_the_project_is_said_not_to_be_checked() {
    // The generated-source mode checks every component of the workspace,
    // whatever the tsconfig includes, so only this mode has such files.
    let Some(tmp) = project(MAPPED) else {
        return;
    };
    let ws = tmp.path();
    std::fs::write(ws.join("Outside.svelte"), "<p>hi</p>\n").unwrap();
    let (_, out) = check(ws, &["Outside.svelte"], false);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Outside.svelte is not part of the project"),
        "{out:?}"
    );
}

#[test]
fn a_problem_in_the_tsconfig_is_reported_for_any_file() {
    for (generated, tmp) in modes() {
        let ws = tmp.path();
        let config = ws.join("tsconfig.json");
        let text = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, text.replace("\"bundler\"", "\"nonsense\"")).unwrap();
        let (found, out) = check(ws, &["src/Clean.svelte"], generated);
        assert!(found.contains(&"tsconfig.json".to_string()), "{out:?}");
        assert_eq!(out.status.code(), Some(1));
    }
}

/// Through TypeScript's API only the named files are checked, which a
/// syntax error elsewhere shows: the command line stops at it.
#[test]
fn a_syntax_error_elsewhere_does_not_hide_the_named_files_errors() {
    let Some(tmp) = project(MAPPED) else {
        return;
    };
    let ws = tmp.path();
    let config = std::fs::read_to_string(ws.join("tsconfig.json")).unwrap();
    std::fs::write(ws.join("src/broken.ts"), "export const = ;\n").unwrap();
    let (found, out) = check(ws, &["src/lib/util.ts"], false);
    assert_eq!(found, ["src/lib/util.ts"], "{out:?}");

    // Declaration problems depend on the whole program, so all of it is
    // checked: the syntax error hides the rest, and the run says so.
    std::fs::write(
        ws.join("tsconfig.json"),
        config.replace("\"strict\"", "\"declaration\": true, \"strict\""),
    )
    .unwrap();
    let (found, out) = check(ws, &["src/lib/util.ts"], false);
    assert!(found.is_empty(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("src/broken.ts:1 may have a syntax error"),
        "{out:?}"
    );
    // The copy of the tsconfig made for the run is gone.
    let left: Vec<_> = std::fs::read_dir(ws)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().contains("svelte-check-native.json"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// Without the API (no runtime for its client) the compiler checks the
/// project, and the report is the same.
#[test]
fn a_run_without_the_api_reports_the_same() {
    let Some(tmp) = project(MAPPED) else {
        return;
    };
    let ws = tmp.path();
    let through_api = check(ws, &["src/A.svelte"], false).0;
    let out = command(ws, &["src/A.svelte"], false)
        .env("SVN_JS_RUNTIME", "/usr/bin/false")
        .env("SVN_DEBUG_LISTED", "1")
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("checking every file instead"),
        "{out:?}"
    );
    assert_eq!(files_with_errors(&out), through_api);
    assert_eq!(through_api, ["src/A.svelte"]);
}
