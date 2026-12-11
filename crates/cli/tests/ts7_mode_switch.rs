//! The switch into svelte-check's TypeScript 7 mode and its setup
//! errors, with upstream's messages and exit codes (`test-ts7.js`):
//! default-mode flags conflict with `--experimental-ts7` (stderr, exit
//! 1), Svelte 4 and TypeScript 7.0 are failures (stdout, exit 1), and a
//! run that gets going prints the banner on stderr.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::Path;
use std::process::{Command, Output};

fn install(root: &Path, dir: &str, manifest: &str) {
    let pkg = root.join("node_modules").join(dir);
    std::fs::create_dir_all(pkg.join("bin")).unwrap();
    std::fs::write(pkg.join("package.json"), manifest).unwrap();
}

fn project(root: &Path) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("tsconfig.json"),
        r#"{ "compilerOptions": { "strict": true }, "include": ["src"] }"#,
    )
    .unwrap();
    std::fs::write(root.join("src/a.ts"), "export const a = 1;\n").unwrap();
}

fn run(ws: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
        .args(["--workspace", ws.to_str().unwrap()])
        .args(args)
        .env_remove("TSGO_BIN")
        .env_remove("SVN_ENGINE")
        .env("CLAUDECODE", "")
        .output()
        .expect("binary should run")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn default_mode_flags_conflict_with_the_flag() {
    let tmp = tempfile::tempdir().unwrap();
    project(tmp.path());
    let out = run(
        tmp.path(),
        &["--experimental-ts7", "--tsgo", "--incremental"],
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        text(&out.stderr).trim_end(),
        "Error: Invalid svelte-check CLI args: --experimental-ts7 cannot be used with --incremental, --tsgo"
    );
    assert!(out.stdout.is_empty(), "{out:?}");
}

#[test]
fn no_tsconfig_conflicts_with_the_flag() {
    let tmp = tempfile::tempdir().unwrap();
    project(tmp.path());
    let out = run(tmp.path(), &["--experimental-ts7", "--no-tsconfig"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        text(&out.stderr).trim_end(),
        "Error: Invalid svelte-check CLI args: --experimental-ts7 cannot be used with --no-tsconfig"
    );
}

#[test]
fn svelte_4_is_a_failure() {
    let tmp = tempfile::tempdir().unwrap();
    project(tmp.path());
    install(
        tmp.path(),
        "svelte",
        r#"{"name":"svelte","version":"4.2.19"}"#,
    );
    let out = run(tmp.path(), &["--experimental-ts7", "--output", "machine"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stdout = text(&out.stdout);
    let line = stdout.trim_end();
    assert!(
        line.ends_with(
            r#" FAILURE "svelte-check --experimental-ts7 supports Svelte 5 only, found Svelte 4.2.19""#
        ),
        "{stdout}"
    );
}

#[test]
fn typescript_7_0_is_a_failure() {
    let tmp = tempfile::tempdir().unwrap();
    project(tmp.path());
    install(
        tmp.path(),
        "@typescript/native",
        r#"{"name":"typescript","version":"7.0.2"}"#,
    );
    let out = run(tmp.path(), &["--experimental-ts7", "--output", "human"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stdout = text(&out.stdout);
    assert!(
        stdout.starts_with(
            "SvelteCheckTs7Error: svelte-check --experimental-ts7 requires TypeScript 7.1 or higher, found 7.0.2 ("
        ),
        "{stdout}"
    );
    assert!(
        stdout.contains("TypeScript 7.0 has no content mappers"),
        "{stdout}"
    );
}

#[test]
fn the_banner_names_the_typescript_it_runs() {
    let tmp = tempfile::tempdir().unwrap();
    project(tmp.path());
    install(
        tmp.path(),
        "tsrs",
        r#"{"name":"tsrs","version":"7.1.0-beta.tsrs7","bin":{"tsrs":"./bin/tsrs"}}"#,
    );
    let out = run(tmp.path(), &["--experimental-ts7", "--output", "machine"]);
    assert!(
        text(&out.stderr).starts_with(
            "svelte-check: experimental TypeScript 7 support, with TypeScript 7.1.0-beta.tsrs7 (tsrs)\n"
        ),
        "{out:?}"
    );
}

#[test]
fn typescript_is_read_beside_the_wrapper_package() {
    // pnpm's global virtual store keeps each package in a directory of
    // its own, with its peers linked beside it: `typescript` sits next
    // to the wrapper package, and nowhere above the platform binary.
    // svelte-check reads it from its own package, so the wrapper names
    // its directory. TypeScript 7.0 there is the failure this reports.
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let ws = root.join("app");
    project(&ws);
    let store = root.join("store");
    install(
        &store,
        "svelte-check-native",
        r#"{"name":"svelte-check-native","version":"0.0.0"}"#,
    );
    install(
        &store,
        "typescript",
        r#"{"name":"typescript","version":"7.0.2"}"#,
    );
    let out = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
        .args(["--workspace", ws.to_str().unwrap(), "--output", "machine"])
        .env_remove("TSGO_BIN")
        .env_remove("SVN_ENGINE")
        .env("CLAUDECODE", "")
        .env(
            "SVN_PACKAGE_DIR",
            store.join("node_modules/svelte-check-native"),
        )
        .output()
        .expect("binary should run");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let stdout = text(&out.stdout);
    let expected = format!(
        "svelte-check found TypeScript 7.0.2 as `typescript` ({})",
        store.join("node_modules/typescript/package.json").display()
    );
    assert!(stdout.contains(&expected), "{stdout}");
}

/// bun's isolated install: every package in `node_modules/.bun/<id>/`,
/// its dependencies linked beside it, and one copy of each package
/// hoisted into `node_modules/.bun/node_modules/` as a fallback for
/// code that resolves from inside the store. Here the project's own
/// `typescript` (linked beside the wrapper) is 6, the fallback 7.0.
fn bun_layout(root: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let bun = root.join("node_modules/.bun");
    let platform = format!(
        "svelte-check-native-{}-{}",
        match std::env::consts::OS {
            "macos" => "darwin",
            "windows" => "win32",
            os => os,
        },
        match std::env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x64",
            arch => arch,
        }
    );
    let wrapper_store = bun.join("svelte-check-native@1.0.0+0123456789abcdef");
    install(
        &wrapper_store,
        "svelte-check-native",
        r#"{"name":"svelte-check-native","version":"1.0.0"}"#,
    );
    let wrapper = wrapper_store.join("node_modules/svelte-check-native");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/templates/wrapper.js"),
        wrapper.join("bin/svelte-check-native.js"),
    )
    .unwrap();
    install(
        &wrapper_store,
        "typescript",
        r#"{"name":"typescript","version":"6.0.2"}"#,
    );
    let platform_store = bun.join(format!("{platform}@1.0.0"));
    install(
        &platform_store,
        &platform,
        &format!(r#"{{"name":"{platform}","version":"1.0.0"}}"#),
    );
    let platform_pkg = platform_store.join("node_modules").join(&platform);
    let binary = platform_pkg.join("bin").join(if cfg!(windows) {
        "svelte-check-native.exe"
    } else {
        "svelte-check-native"
    });
    std::fs::copy(env!("CARGO_BIN_EXE_svelte-check-native"), &binary).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        &platform_pkg,
        wrapper_store.join("node_modules").join(&platform),
    )
    .unwrap();
    #[cfg(not(unix))]
    install(
        &wrapper_store,
        &platform,
        &format!(r#"{{"name":"{platform}","version":"1.0.0"}}"#),
    );
    install(
        &bun,
        "typescript",
        r#"{"name":"typescript","version":"7.0.2"}"#,
    );
    (wrapper.join("bin/svelte-check-native.js"), binary)
}

#[cfg(unix)]
#[test]
fn bun_store_fallback_is_not_the_projects_typescript() {
    // Node's `require('typescript')` from the wrapper finds the 6 linked
    // beside it, as svelte-check finds the one linked beside itself.
    // From the platform binary, the nearest is bun's hoisted fallback.
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let ws = root.join("app");
    project(&ws);
    let (wrapper, binary) = bun_layout(&root);
    let failure = "svelte-check found TypeScript 7.0.2 as `typescript`";

    let direct = Command::new(&binary)
        .args(["--workspace", ws.to_str().unwrap(), "--output", "machine"])
        .env_remove("TSGO_BIN")
        .env_remove("SVN_ENGINE")
        .env_remove("SVN_PACKAGE_DIR")
        .env("CLAUDECODE", "")
        .output()
        .expect("binary should run");
    assert!(text(&direct.stdout).contains(failure), "{direct:?}");

    let Ok(out) = Command::new("node")
        .arg(&wrapper)
        .args(["--workspace", ws.to_str().unwrap(), "--output", "machine"])
        .env_remove("TSGO_BIN")
        .env_remove("SVN_ENGINE")
        .env_remove("SVN_PACKAGE_DIR")
        .env("CLAUDECODE", "")
        .output()
    else {
        eprintln!("skipping: node not found");
        return;
    };
    let all = format!("{}{}", text(&out.stdout), text(&out.stderr));
    assert!(!all.contains(failure), "{all}");
    assert!(
        !all.contains("could not find the `typescript` package"),
        "{all}"
    );
}
