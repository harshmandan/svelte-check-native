//! Language-server diagnostic fixtures in svelte-check's default mode
//! (`--tsgo`).
//!
//! Runs upstream's TypeScript diagnostic fixtures
//! (`language-tools/packages/language-server/test/plugins/typescript/
//! features/diagnostics/fixtures/`) through our binary and compares
//! `(file, line, character, code)` on each fixture's `input.svelte` with
//! what upstream `svelte-check --tsgo` reports for it
//! (`ls_diagnostics/upstream/`, one file per fixture). The fixtures' own
//! expectation files are the language server's, which runs TypeScript
//! in-process and reports a different set; they aren't the target. Skips,
//! with reasons, live in `ls_diagnostics/skips/`; a skipped fixture that
//! starts matching fails the suite as stale.
//!
//! The runner, `ls_diagnostics/run.cjs`, is shared with the TypeScript 7
//! suite (`ls_diagnostics_ts7.rs`); this one runs it with `MODE=tsgo`.
//!
//! Regenerating the upstream results after a submodule bump: install the
//! svelte-check release that matches the pin, with its `svelte` replaced
//! by the Svelte below (so both sides load the same declarations), and
//! run `run.cjs` with `UPSTREAM_CLI` (its `bin/svelte-check`) and
//! `UPSTREAM_OUT` set to `ls_diagnostics/upstream`, plus the variables
//! this test sets below. Then drop any skip the new release makes stale.
//!
//! Needs the repository's TypeScript 6 (`node_modules/typescript`) and
//! TypeScript 7 (`node_modules/@typescript`), and the Svelte
//! `scripts/upstream-emit` pins; without them the test says so and
//! passes.

#![allow(clippy::expect_used, clippy::unwrap_used)]

mod support;

use std::path::PathBuf;
use std::process::Command;

#[test]
fn ls_diagnostics_suite() {
    let bin = env!("CARGO_BIN_EXE_svelte-check-native");
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let suite = crate_dir.join("tests/ls_diagnostics");
    let repo = crate_dir.join("../..");
    let Ok(fixtures) = repo
        .join("language-tools/packages/language-server/test/plugins/typescript/features/diagnostics/fixtures")
        .canonicalize()
    else {
        eprintln!(
            "SKIP: language-tools submodule fixtures not found. \
             Run `git submodule update --init --recursive` first."
        );
        return;
    };
    let Ok(typescript_7) = repo.join("node_modules/@typescript").canonicalize() else {
        eprintln!("SKIP: no TypeScript 7 at node_modules/@typescript");
        return;
    };
    let Ok(typescript_6) = repo.join("node_modules/typescript").canonicalize() else {
        eprintln!("SKIP: no TypeScript 6 at node_modules/typescript");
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
                let (suite, fixtures, typescript_7, typescript_6, svelte) =
                    (&suite, &fixtures, &typescript_7, &typescript_6, &svelte);
                scope.spawn(move || {
                    match Command::new("node")
                        .env("TSGO_BIN", support::generated_source_compiler())
                        .arg(suite.join("run.cjs"))
                        .env("MODE", "tsgo")
                        .env("SKIPS_DIR", suite.join("skips"))
                        .env("SVELTE_CHECK_BIN", bin)
                        .env("FIXTURE_ROOTS", format!("fixtures={}", fixtures.display()))
                        .env("TYPESCRIPT_DIR", typescript_7)
                        .env("TS6_DIR", typescript_6)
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
        "LS diagnostic fixtures did not pass cleanly: {passed} passed, {failed} failed{}",
        if missing_tally {
            " (a shard produced no tally)"
        } else {
            ""
        }
    );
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
