//! The bug fixtures (`fixtures/bugs`) in svelte-check's TypeScript 7.1
//! mode (content mappers).
//!
//! Every fixture is run as its own project through our binary with
//! TypeScript 7.1 and our content mapper, and the files checked and
//! `(type, file, line, character, code)` of each error and warning are
//! compared with what upstream svelte-check reports for it in the same
//! mode (`bug_fixtures_ts7/upstream/`, one file per fixture). Skips,
//! with reasons, live in `bug_fixtures_ts7/skips/`; a skipped fixture
//! that starts matching fails the suite as stale. A fixture with no
//! recorded result is listed and does not fail.
//!
//! The same comparison is made twice more with compiler options the
//! fixtures don't set themselves, because the mapper's code changes
//! what TypeScript reports under them: `declaration` (the declaration
//! errors depend on which types are at module scope) and
//! `isolatedDeclarations` (the default export is annotated where its
//! type is statically known). Upstream's results under each are in
//! `upstream-declaration/` and `upstream-isolated-declarations/`.
//!
//! It is made once more with every file named on our command line, which
//! checks through TypeScript's API (`listed_check.mjs`).
//!
//! The runner is `bug_fixtures_ts7/run.cjs`; its header says how to
//! record upstream's results after a submodule bump or for a new
//! fixture.
//!
//! Needs the repository's TypeScript 7.1 (`node_modules/@typescript`)
//! and the packages pinned in `scripts/upstream-ts7`; without either
//! the test says so and passes.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::Command;

/// The options each comparison adds to every fixture's tsconfig, and
/// where upstream's results under them are recorded. `allowJs` is off
/// with `isolatedDeclarations`, which TypeScript refuses beside it.
const VARIANTS: [(&str, &str); 3] = [
    ("upstream", "{}"),
    ("upstream-declaration", r#"{"declaration":true}"#),
    (
        "upstream-isolated-declarations",
        r#"{"declaration":true,"isolatedDeclarations":true,"allowJs":false,"checkJs":false}"#,
    ),
];

#[test]
fn bug_fixtures_ts7_suite() {
    // One after the other: each run already uses every core.
    for (recorded, options) in VARIANTS {
        eprintln!("===== compiler options {options} =====");
        compare(recorded, options, false);
    }
    // Every file by name: checked through TypeScript's API instead of
    // its command line, with the same results.
    eprintln!("===== files named =====");
    compare("upstream", "{}", true);
}

fn compare(recorded: &str, options: &str, name_files: bool) {
    let bin = env!("CARGO_BIN_EXE_svelte-check-native");
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let suite = crate_dir.join("tests/bug_fixtures_ts7");
    let repo = crate_dir.join("../..");
    let bugs = repo
        .join("fixtures/bugs")
        .canonicalize()
        .expect("fixtures/bugs exists");
    let Some(typescript) = typescript_7_1(&repo) else {
        eprintln!("SKIP: no TypeScript 7.1 at node_modules/@typescript/native");
        return;
    };
    let modules = repo.join("scripts/upstream-ts7/node_modules");
    let Ok(modules) = modules.join("svelte").canonicalize().map(|_| modules) else {
        eprintln!("SKIP: run `npm install` in scripts/upstream-ts7 for the fixtures' packages");
        return;
    };

    let shards = shard_count();
    let results: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..shards)
            .map(|index| {
                let (suite, typescript, modules, bugs) = (&suite, &typescript, &modules, &bugs);
                scope.spawn(move || {
                    let mut command = Command::new("node");
                    if name_files {
                        command.env("NAME_FILES", "1");
                    }
                    match command
                        .arg(suite.join("run.cjs"))
                        .env("SVELTE_CHECK_BIN", bin)
                        .env("BUGS_DIR", bugs)
                        .env("TYPESCRIPT_DIR", typescript)
                        .env("MODULES_DIR", modules)
                        .env("EXPECT_DIR", suite.join(recorded))
                        .env("EXTRA_COMPILER_OPTIONS", options)
                        .env("SKIPS_DIR", suite.join("skips"))
                        .env("SHARD_COUNT", shards.to_string())
                        .env("SHARD_INDEX", index.to_string())
                        .output()
                    {
                        Ok(output) => output,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                            panic!("`node` must be on PATH to run the bug fixtures ({err})");
                        }
                        Err(err) => panic!("failed to spawn node: {err}"),
                    }
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });

    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut missing_tally = false;
    for (index, output) in results.iter().enumerate() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        eprintln!("----- shard {index} stdout -----\n{stdout}");
        if !stderr.trim().is_empty() {
            eprintln!("----- shard {index} stderr -----\n{stderr}");
        }
        match parse_tally(&stdout) {
            Some((p, f)) => {
                passed += p;
                failed += f;
            }
            None => missing_tally = true,
        }
        if !output.status.success() {
            failed = failed.max(1);
        }
    }
    assert!(
        !missing_tally && failed == 0,
        "TypeScript 7 bug fixtures did not pass cleanly with {options}: {passed} passed, {failed} failed{}",
        if missing_tally {
            " (a shard produced no tally)"
        } else {
            ""
        }
    );
}

/// The repository's `node_modules/@typescript` when it holds TypeScript
/// 7.1 as `native`.
fn typescript_7_1(repo: &std::path::Path) -> Option<PathBuf> {
    let dir = repo.join("node_modules/@typescript").canonicalize().ok()?;
    let manifest = std::fs::read_to_string(dir.join("native/package.json")).ok()?;
    let version: serde_json::Value = serde_json::from_str(&manifest).ok()?;
    version["version"]
        .as_str()?
        .starts_with("7.1")
        .then_some(dir)
}

/// How many runner processes to split the fixtures across. Kept below
/// the core count because each drives a threaded compiler subprocess.
fn shard_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| (n.get() / 2).clamp(1, 4))
        .unwrap_or(1)
}

/// Pull `(passed, failed)` out of the runner's `N passed, M failed…` line.
fn parse_tally(stdout: &str) -> Option<(usize, usize)> {
    let line = stdout.lines().rev().find(|l| l.contains(" passed, "))?;
    let mut parts = line.split(',').map(str::trim);
    let passed = parts.next()?.strip_suffix(" passed")?.parse().ok()?;
    let failed = parts.next()?.strip_suffix(" failed")?.parse().ok()?;
    Some((passed, failed))
}
