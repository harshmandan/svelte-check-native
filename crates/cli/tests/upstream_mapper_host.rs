//! Upstream's tests of its content mapper under TypeScript 7
//! (`language-tools/packages/typescript-content-mapper/test/host.test.mjs`),
//! run unmodified with our mapper in its place.
//!
//! The test file starts plain `tsc` on small projects that name the
//! mapper package, and links that package from its own parent
//! directory. Copied next to a package that starts our binary as the
//! mapper, it exercises ours: what TypeScript reports for annotated and
//! unannotated components under `isolatedDeclarations`, for mistyped
//! bindings, for JavaScript components.
//!
//! Our mapper is not made to be started by `tsc` alone (our check hands
//! it the shims and what the Svelte configs say), so the cases that
//! need more than its code are listed with their reasons in
//! `upstream_mapper_host/expected-failures.json`. A listed case that
//! passes fails this test as stale.
//!
//! Needs `node`, the repository's TypeScript 7.1 and the packages
//! pinned in `scripts/upstream-ts7`; without them the test says so and
//! passes.

#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Command;

#[test]
fn upstream_mapper_host_suite() {
    let crate_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo = crate_dir.join("../..").canonicalize().unwrap();
    let upstream = repo.join("language-tools/packages/typescript-content-mapper/test");
    let typescript = repo.join("node_modules/@typescript");
    let pinned = repo.join("scripts/upstream-ts7/node_modules");
    for needed in [
        upstream.join("host.test.mjs"),
        typescript.join("native/package.json"),
        pinned.join("svelte/package.json"),
        pinned.join("svelte2tsx/package.json"),
    ] {
        if !needed.is_file() {
            eprintln!("SKIP: {} is missing", needed.display());
            return;
        }
    }
    let bin = env!("CARGO_BIN_EXE_svelte-check-native");
    let tmp = tempfile::tempdir().unwrap();
    let scratch = tmp.path().canonicalize().unwrap();

    // The shims our check writes for the mapper's code: one run of the
    // check on a small project leaves them in its cache.
    let project = scratch.join("project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::create_dir_all(project.join("node_modules")).unwrap();
    std::os::unix::fs::symlink(&typescript, project.join("node_modules/@typescript")).unwrap();
    std::os::unix::fs::symlink(pinned.join("svelte"), project.join("node_modules/svelte")).unwrap();
    std::fs::write(
        project.join("tsconfig.json"),
        r#"{ "compilerOptions": { "strict": true, "noEmit": true }, "include": ["src/**/*"], "contentMappers": [{ "package": "@sveltejs/ts-content-mapper" }] }"#,
    )
    .unwrap();
    std::fs::write(project.join("src/App.svelte"), "<p>hi</p>\n").unwrap();
    let ran = Command::new(bin)
        .args([
            "--workspace",
            project.to_str().unwrap(),
            "--output",
            "machine",
        ])
        .env_remove("TSGO_BIN")
        .env("CLAUDECODE", "")
        .output();
    if matches!(&ran, Err(err) if err.kind() == std::io::ErrorKind::NotFound) {
        panic!("the binary did not start");
    }
    let cache = project.join("node_modules/.cache/svelte-check-native");
    let shims = [
        cache.join("svelte-shims.d.ts"),
        cache.join("ts7/svelte-native-jsx.d.ts"),
        pinned.join("svelte/svelte-html.d.ts"),
    ];
    assert!(
        shims.iter().all(|shim| shim.is_file()),
        "the check left no shims in {}: {ran:?}",
        cache.display()
    );

    // The test file beside a mapper package that starts our binary.
    let package = scratch.join("mapper");
    std::fs::create_dir_all(package.join("test")).unwrap();
    for file in ["host.test.mjs", "utils.mjs"] {
        std::fs::copy(upstream.join(file), package.join("test").join(file)).unwrap();
    }
    std::fs::write(
        package.join("package.json"),
        serde_json::json!({
            "name": "@sveltejs/ts-content-mapper",
            "version": "0.0.0",
            "private": true,
            "type": "module",
            "typescript": { "contentMapper": {
                "exec": [bin, "--content-mapper"],
                "compilerOptions": ["isolatedDeclarations"],
                "extensions": [".svelte"],
            }},
        })
        .to_string(),
    )
    .unwrap();

    // The test resolves TypeScript 7 and Svelte through `svelte2tsx`.
    // ESM imports in host.test.mjs do not consult NODE_PATH.
    std::os::unix::fs::symlink(&pinned, package.join("node_modules")).unwrap();
    let node_path = std::env::join_paths([pinned, repo.join("node_modules")]).unwrap();
    let output = match Command::new("node")
        .arg("--test-reporter=spec")
        .arg(package.join("test/host.test.mjs"))
        .current_dir(&package)
        .env("NODE_PATH", node_path)
        .env("SVN_MAPPER_SHIMS", std::env::join_paths(&shims).unwrap())
        .env("SVN_MAPPER_SVELTE_MAJOR", "5")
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
    eprintln!("{stdout}\n{}", String::from_utf8_lossy(&output.stderr));

    // Each case once, where it ran: `  ✔ <name> (<time>ms)`.
    let mut results: BTreeMap<String, bool> = BTreeMap::new();
    for line in stdout.lines() {
        let (passed, rest) = match (line.strip_prefix("  ✔ "), line.strip_prefix("  ✖ ")) {
            (Some(rest), _) => (true, rest),
            (_, Some(rest)) => (false, rest),
            _ => continue,
        };
        let name = rest.rfind(" (").map_or(rest, |at| &rest[..at]);
        results.insert(name.to_string(), passed);
    }
    assert!(
        results.len() >= 15,
        "the test file reported too few cases to trust: {}",
        results.len()
    );

    let listed: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            crate_dir.join("tests/upstream_mapper_host/expected-failures.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let expected: BTreeSet<String> = listed["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            assert!(
                entry["reason"].as_str().is_some_and(|r| !r.is_empty()),
                "{entry}: needs a reason"
            );
            let name = entry["test"].as_str().unwrap();
            if results.get(name) == Some(&false) {
                let details = stdout
                    .split("\n✖ ")
                    .find(|block| block.starts_with(name))
                    .unwrap_or_default();
                assert!(
                    details.contains("AssertionError [ERR_ASSERTION]"),
                    "{name}: {details}"
                );
                for marker in entry["assertion"].as_array().unwrap() {
                    assert!(
                        details.contains(marker.as_str().unwrap()),
                        "{name}: missing {marker} in {details}"
                    );
                }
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
        "upstream's content mapper host tests: {} passed.\n\
         failing but not listed: {unexpected:#?}\n\
         listed but no longer failing (remove them): {stale:#?}",
        results.values().filter(|passed| **passed).count()
    );
}
