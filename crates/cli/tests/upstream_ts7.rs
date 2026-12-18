//! Upstream svelte-check's own tests of its TypeScript 7.1 mode
//! (`language-tools/packages/svelte-check/test-ts7.js`), run unmodified
//! against our binary through a Node shim (`upstream_ts7/shim.cjs`).
//!
//! The test file builds small projects, starts svelte-check on each and
//! checks what it prints. Not every case can pass here:
//! `upstream_ts7/expected-failures.json` lists the ones that don't, each
//! as a difference we keep (`decided`) or behaviour not followed yet
//! (`gap`). A listed case that passes fails this test as stale, so the
//! list only shrinks. Watch mode is out of scope: cases named `--watch…`
//! are not compared.
//!
//! Needs `node`, the repository's TypeScripts (`node_modules`) and the
//! packages pinned in `scripts/upstream-ts7` (Svelte and the content
//! mapper the test links into its projects); without them the test says
//! so and passes.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Command;

// Compare every issue in a known failure. Only discard machine-output
// timestamps, temporary roots, compiler patch versions and library counts.
fn failure_details(stdout: &str, name: &str) -> Vec<String> {
    let prefix = format!("  FAIL: {name}");
    stdout
        .lines()
        .skip_while(|line| *line != prefix)
        .skip(1)
        .take_while(|line| !line.starts_with("  PASS: ") && !line.starts_with("  FAIL: "))
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let line = line
                .split_once(' ')
                .filter(|(time, _)| time.parse::<u64>().is_ok())
                .map_or(line, |(_, text)| text);
            if line.starts_with("START ") {
                return "START".into();
            }
            if line.starts_with("COMPLETED ")
                && let Some((_, counts)) = line.split_once(" FILES ")
            {
                return format!("COMPLETED {counts}");
            }
            if line.starts_with("svelte-check: experimental TypeScript 7 support, with TypeScript ")
            {
                return format!("compiler {}", line.split_whitespace().next_back().unwrap());
            }
            if let Ok(d) = serde_json::from_str::<serde_json::Value>(line) {
                let text = |key: &str| d[key].as_str().unwrap();
                return format!(
                    "{}:{}:{} {} {} {}",
                    text("filename"),
                    d["start"]["line"],
                    d["start"]["character"],
                    d["code"]
                        .as_str()
                        .map_or_else(|| d["code"].to_string(), str::to_owned),
                    text("type"),
                    text("message")
                );
            }
            line.to_owned()
        })
        .collect()
}

#[test]
fn an_additional_issue_in_an_expected_failure_is_visible() {
    let log = "  FAIL: known\n        cache location\n        lost diagnostic\n  PASS: next";
    assert_eq!(
        failure_details(log, "known"),
        ["cache location", "lost diagnostic"]
    );
}

#[test]
fn upstream_ts7_suite() {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo = crate_dir.join("../..").canonicalize().unwrap();
    let suite = crate_dir.join("tests/upstream_ts7");
    let package = repo.join("language-tools/packages/svelte-check");
    let test_file = package.join("test-ts7.js");
    let typescript_6 = repo.join("node_modules/typescript");
    let typescript_7 = repo.join("node_modules/@typescript/native");
    let pinned = repo.join("scripts/upstream-ts7/node_modules");
    for needed in [
        &test_file,
        &typescript_6.join("package.json"),
        &typescript_7.join("package.json"),
        &pinned.join("svelte/package.json"),
        &pinned.join("@sveltejs/ts-content-mapper/package.json"),
    ] {
        if !needed.is_file() {
            eprintln!("SKIP: {} is missing", needed.display());
            return;
        }
    }
    // The test resolves the packages it links into its projects from
    // its own location, then drops `NODE_PATH` for what it starts.
    let node_path = std::env::join_paths([repo.join("node_modules"), pinned]).unwrap();
    let output = match Command::new("node")
        .arg("--require")
        .arg(suite.join("shim.cjs"))
        .arg(&test_file)
        .current_dir(&package)
        .env("NODE_PATH", node_path)
        .env(
            "SVELTE_CHECK_BIN",
            env!("CARGO_BIN_EXE_svelte-check-native"),
        )
        .env("TYPESCRIPT_6", &typescript_6)
        .env("TYPESCRIPT_7", &typescript_7)
        .env_remove("TSGO_BIN")
        .output()
    {
        Ok(output) => output,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("SKIP: `node` is not on PATH");
            return;
        }
        Err(err) => panic!("failed to start node: {err}"),
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    eprintln!("{stdout}");
    eprintln!("{}", String::from_utf8_lossy(&output.stderr));

    // `  PASS: <name>` / `  FAIL: <name>`, the failure's details below.
    let mut results: BTreeMap<String, bool> = BTreeMap::new();
    for line in stdout.lines() {
        let (passed, name) = match (line.strip_prefix("  PASS: "), line.strip_prefix("  FAIL: ")) {
            (Some(name), _) => (true, name),
            (_, Some(name)) => (false, name),
            _ => continue,
        };
        if !name.starts_with("--watch") {
            results.insert(name.to_string(), passed);
        }
    }
    assert!(
        results.len() >= 54,
        "the test file reported too few cases to trust: {}",
        results.len()
    );

    let listed: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(suite.join("expected-failures.json")).unwrap(),
    )
    .unwrap();
    let expected: BTreeSet<String> = listed["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            assert!(
                matches!(entry["status"].as_str(), Some("decided" | "gap"))
                    && entry["reason"].as_str().is_some_and(|r| !r.is_empty()),
                "{entry}: needs a status and a reason"
            );
            let name = entry["test"].as_str().unwrap();
            if results.get(name) == Some(&false) {
                let expected = &listed["details"][entry["details"].as_str().unwrap()];
                assert_eq!(
                    &serde_json::json!(failure_details(&stdout, name)),
                    expected,
                    "{name}"
                );
            }
            name.to_owned()
        })
        .collect();
    let failed: BTreeSet<String> = results
        .iter()
        .filter(|(_, passed)| !**passed)
        .map(|(name, _)| name.clone())
        .collect();
    let unexpected: Vec<&String> = failed.difference(&expected).collect();
    let stale: Vec<&String> = expected.difference(&failed).collect();
    assert!(
        unexpected.is_empty() && stale.is_empty(),
        "upstream's TypeScript 7.1 mode tests: {} passed.\n\
         failing but not listed: {unexpected:#?}\n\
         listed but no longer failing (remove them): {stale:#?}",
        results.values().filter(|passed| **passed).count()
    );
}
