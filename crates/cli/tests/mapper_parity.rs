//! What our content mapper hands TypeScript 7.1, compared with
//! svelte-check's own mapper for the same components.
//!
//! `scripts/diff-mapper.mjs` starts both mappers the way TypeScript
//! does and asks each to transform every sample component
//! (language-tools' svelte2tsx samples and `fixtures/bugs`). It
//! compares where the type declarations live (at module scope or in
//! the render function) and what the default export is annotated with:
//! what TypeScript's declaration output and `isolatedDeclarations`
//! see. Run once as a project without `isolatedDeclarations` and once
//! with it. A component that differs fails the test, unless
//! `scripts/diff-mapper-allow.json` lists it with a reason; an entry
//! there that no longer differs fails it too.
//!
//! Needs `node` and the packages pinned in `scripts/upstream-ts7`;
//! without them the test says so and passes.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::Command;

#[test]
fn mapper_code_declares_what_upstreams_does() {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    if !repo
        .join("scripts/upstream-ts7/node_modules/@sveltejs/ts-content-mapper/package.json")
        .is_file()
    {
        eprintln!("SKIP: run `npm install` in scripts/upstream-ts7 for svelte-check's mapper");
        return;
    }
    for isolated in [false, true] {
        let mut command = Command::new("node");
        command
            .arg(repo.join("scripts/diff-mapper.mjs"))
            .current_dir(&repo)
            .env(
                "SVELTE_CHECK_BIN",
                env!("CARGO_BIN_EXE_svelte-check-native"),
            );
        if isolated {
            command.env("ISOLATED", "1");
        } else {
            command.env_remove("ISOLATED");
        }
        let output = match command.output() {
            Ok(output) => output,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("SKIP: `node` is not on PATH");
                return;
            }
            Err(err) => panic!("failed to start node: {err}"),
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "isolatedDeclarations {isolated}: the mappers' code differs\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        // `<n> components: <n> same, …`: an empty comparison is no proof.
        let compared: usize = stdout
            .lines()
            .last()
            .and_then(|line| line.split(' ').next())
            .and_then(|count| count.parse().ok())
            .unwrap_or(0);
        assert!(compared > 1000, "too few components compared: {stdout}");
    }
}
