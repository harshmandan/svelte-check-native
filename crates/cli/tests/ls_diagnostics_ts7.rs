//! Language-server diagnostic fixtures in svelte-check's TypeScript 7.1
//! mode (content mappers).
//!
//! Runs upstream's TypeScript 6 diagnostic fixtures and its
//! `typescript-go` ones through our binary with TypeScript 7.1 and our
//! content mapper, and compares `(file, line, character, code)` on each
//! fixture's `input.svelte` with what upstream svelte-check reports for
//! it in the same mode (`ls_diagnostics_ts7/upstream/`, one file per
//! fixture). Skips, with reasons, live in `ls_diagnostics_ts7/skips/`;
//! a skipped fixture that starts matching fails the suite as stale.
//!
//! The runner, `ls_diagnostics/run.cjs`, is shared with the default-mode
//! suite (`ls_diagnostics.rs`); this one runs it with `MODE=ts7`.
//!
//! Regenerating the upstream results after a submodule bump: pin
//! `svelte-check` and `@sveltejs/ts-content-mapper` in
//! `scripts/upstream-ts7/package.json` to the releases the submodule is
//! at, `npm install` there, and run `run.cjs` with `UPSTREAM_CLI`
//! (`scripts/upstream-ts7/node_modules/svelte-check/bin/svelte-check`),
//! `UPSTREAM_MAPPER` (`…/node_modules/@sveltejs/ts-content-mapper`) and
//! `UPSTREAM_OUT` set to `ls_diagnostics_ts7/upstream`, plus the
//! variables this test sets below — but with `SVELTE_DIR` the Svelte
//! beside that mapper (`scripts/upstream-ts7/node_modules/svelte`): the
//! mapper loads the Svelte next to it, and a second copy in the program
//! turns some 2345 into 2769.
//!
//! Needs the repository's TypeScript 7.1 (`node_modules/@typescript`)
//! and the Svelte `scripts/upstream-emit` pins; without either the test
//! says so and passes.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::Command;

#[test]
fn ls_diagnostics_ts7_suite() {
    let bin = env!("CARGO_BIN_EXE_svelte-check-native");
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let suite = crate_dir.join("tests/ls_diagnostics_ts7");
    let repo = crate_dir.join("../..");
    let plugins = repo.join("language-tools/packages/language-server/test/plugins");
    let roots = [
        (
            "fixtures",
            plugins.join("typescript/features/diagnostics/fixtures"),
        ),
        (
            "typescript-go/fixtures",
            plugins.join("typescript-go/features/diagnostics/fixtures"),
        ),
    ];
    let mut fixture_roots = Vec::new();
    for (name, dir) in &roots {
        let Ok(dir) = dir.canonicalize() else {
            eprintln!(
                "SKIP: language-tools submodule fixtures not found at {}. \
                 Run `git submodule update --init --recursive` first.",
                dir.display()
            );
            return;
        };
        fixture_roots.push(format!("{name}={}", dir.display()));
    }
    let Some(typescript) = typescript_7_1(&repo) else {
        eprintln!("SKIP: no TypeScript 7.1 at node_modules/@typescript/native");
        return;
    };
    let Ok(svelte) = repo
        .join("scripts/upstream-emit/node_modules/svelte")
        .canonicalize()
    else {
        eprintln!("SKIP: run `npm install` in scripts/upstream-emit for its Svelte");
        return;
    };

    let shards = shard_count();
    let results: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..shards)
            .map(|index| {
                let (suite, typescript, svelte) = (&suite, &typescript, &svelte);
                let fixture_roots = fixture_roots.join(":");
                scope.spawn(move || {
                    match Command::new("node")
                        .arg(suite.join("../ls_diagnostics/run.cjs"))
                        .env("MODE", "ts7")
                        .env("SKIPS_DIR", suite.join("skips"))
                        .env("SVELTE_CHECK_BIN", bin)
                        .env("FIXTURE_ROOTS", fixture_roots)
                        .env("TYPESCRIPT_DIR", typescript)
                        .env("SVELTE_DIR", svelte)
                        .env("UPSTREAM_EXPECT", suite.join("upstream"))
                        .env("SHARD_COUNT", shards.to_string())
                        .env("SHARD_INDEX", index.to_string())
                        .output()
                    {
                        Ok(output) => output,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                            panic!("`node` must be on PATH to run LS diagnostic fixtures ({err})");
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
        "TypeScript 7 LS diagnostic fixtures did not pass cleanly: {passed} passed, {failed} failed{}",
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
