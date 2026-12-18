//! Components whose styles the Svelte config preprocesses: the compiler
//! reads the preprocessors' CSS, and svelte-check maps what it reports
//! back. The preprocessors run on Node (see `style_preprocess.rs`).
//!
//! The workspace uses the repository's Svelte (the one
//! `scripts/upstream-emit` installs) and a config whose preprocessors are
//! written out here: one renames a class, one throws like Sass does.
//! What it checks is what svelte-check 4.7.8 reports for the same
//! workspace.

#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap()
        .to_path_buf()
}

const CONFIG: &str = r#"
export default {
    preprocess: [{
        name: 'test',
        style({ content, attributes }) {
            if (attributes.lang === 'broken') {
                const e = new Error('Undefined variable.');
                e.formatted = 'Error: Undefined variable.\n  ╷\n2 │   color: $missing;';
                e.line = 2;
                e.column = 9;
                throw e;
            }
            if (attributes.lang !== 'renamed') return;
            return { code: content.replaceAll('.was-a', '.a') };
        },
    }],
};
"#;

/// A workspace with the repository's Svelte, the config and `files`;
/// `None` when that Svelte is not installed.
fn workspace(files: &[(&str, &str)]) -> Option<tempfile::TempDir> {
    let svelte = repo_root().join("scripts/upstream-emit/node_modules/svelte");
    if !svelte.join("package.json").is_file() {
        eprintln!("SKIP: run `npm install` in scripts/upstream-emit for its Svelte");
        return None;
    }
    let dir = tempfile::tempdir().expect("temp workspace");
    let root = dir.path();
    fs::create_dir_all(root.join("node_modules")).unwrap();
    std::os::unix::fs::symlink(&svelte, root.join("node_modules/svelte")).unwrap();
    fs::write(root.join("package.json"), r#"{ "type": "module" }"#).unwrap();
    fs::write(root.join("svelte.config.js"), CONFIG).unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{ "compilerOptions": { "strict": true, "module": "esnext",
             "moduleResolution": "bundler", "target": "esnext", "noEmit": true, "types": [] },
             "include": ["src/**/*.ts", "src/**/*.svelte"] }"#,
    )
    .unwrap();
    for (name, text) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    Some(dir)
}

/// Each diagnostic as (file, source, start line, start character,
/// first message line).
fn check(root: &Path, extra: &[&str]) -> Vec<(String, String, u64, u64, String)> {
    let tsgo = svn_typecheck::discover(&repo_root())
        .expect("could not locate native TypeScript; install dependencies or set TSGO_BIN");
    let mut command = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"));
    command
        .args(["--workspace", root.to_str().unwrap()])
        .args(["--output", "machine-verbose"])
        .args(extra);
    // TypeScript 7 mode finds its own TypeScript.
    if extra.is_empty() {
        command.env("TSGO_BIN", tsgo.path);
    }
    let output = command.output().expect("run svelte-check-native");
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let rest = line.split_once(' ')?.1;
            let d: serde_json::Value = serde_json::from_str(rest).ok()?;
            Some((
                d["filename"].as_str()?.to_string(),
                d["source"].as_str()?.to_string(),
                d["start"]["line"].as_u64()?,
                d["start"]["character"].as_u64()?,
                d["message"].as_str()?.lines().next()?.to_string(),
            ))
        })
        .collect()
}

#[test]
fn preprocessed_styles_are_checked_as_the_compiler_reads_them() {
    let Some(dir) = workspace(&[
        // Renamed to `.a`, which the `<p>` has: used.
        (
            "src/Renamed.svelte",
            "<p class=\"a\">x</p>\n<style lang=\"renamed\">\n\t.was-a { color: red; }\n\t.b { color: blue; }\n</style>\n",
        ),
        (
            "src/Broken.svelte",
            "<img src=\"a\">\n<style lang=\"broken\">\n\t.a { color: $missing; }\n</style>\n",
        ),
        // Left alone: checked as written.
        (
            "src/Plain.svelte",
            "<p class=\"a\">x</p>\n<style>\n\t.gone { color: red; }\n</style>\n",
        ),
    ]) else {
        return;
    };
    let expected = vec![
        // The CSS plugin checks the style as written, whatever the
        // preprocessor does: `broken` is no language it knows, so CSS.
        (
            "src/Broken.svelte".to_string(),
            "css".to_string(),
            2,
            13,
            "property value expected".to_string(),
        ),
        (
            "src/Broken.svelte".to_string(),
            "css".to_string(),
            2,
            23,
            "at-rule or selector expected".to_string(),
        ),
        // Only the preprocessor's error of the compiler's side: the
        // component is never compiled, so its `<img>` warning is not
        // reported either.
        (
            "src/Broken.svelte".to_string(),
            "svelte(style)".to_string(),
            2,
            9,
            "Error: Undefined variable.".to_string(),
        ),
        (
            "src/Plain.svelte".to_string(),
            "svelte".to_string(),
            2,
            1,
            "Unused CSS selector \".gone\"".to_string(),
        ),
        // The preprocessor gave no source map, so the selector maps
        // nowhere, and svelte-check shows it at the style's content.
        (
            "src/Renamed.svelte".to_string(),
            "svelte".to_string(),
            1,
            22,
            "Unused CSS selector \".b\"".to_string(),
        ),
    ];
    let mut first = check(dir.path(), &[]);
    first.sort();
    assert_eq!(first, expected);
    // The answers come from the cache the second time.
    let cache = dir
        .path()
        .join("node_modules/.cache/svelte-check-native/styles");
    assert_eq!(fs::read_dir(&cache).unwrap().count(), 3);
    let mut second = check(dir.path(), &[]);
    second.sort();
    assert_eq!(second, expected);

    // TypeScript 7 mode compiles with the same config, so its Svelte
    // diagnostics are the same, when the repository has TypeScript 7.1
    // as `@typescript/native`.
    let typescript_7 = repo_root().join("node_modules/@typescript");
    if !typescript_7.join("native/package.json").is_file() {
        eprintln!("SKIP TypeScript 7 mode: no TypeScript 7.1 at node_modules/@typescript/native");
        return;
    }
    std::os::unix::fs::symlink(&typescript_7, dir.path().join("node_modules/@typescript")).unwrap();
    fs::write(
        dir.path().join("tsconfig.ts7.json"),
        r#"{ "extends": "./tsconfig.json",
             "contentMappers": [{ "package": "@sveltejs/ts-content-mapper", "extensions": [".svelte"] }] }"#,
    )
    .unwrap();
    fs::remove_dir_all(&cache).unwrap();
    let mut ts7 = check(
        dir.path(),
        &["--experimental-ts7", "--tsconfig", "tsconfig.ts7.json"],
    );
    ts7.retain(|d| d.1.starts_with("svelte") || d.1 == "css");
    ts7.sort();
    assert_eq!(ts7, expected);
}

/// Loading a project's config runs its code, which may write a file the
/// program imports (a Vite plugin that generates a module, say).
/// svelte-check loads the config before it type-checks, so the compiler
/// reads what the config wrote. Here the generated module has no
/// exports until the config, some time into loading, writes them.
#[test]
fn the_compiler_reads_what_loading_the_config_wrote() {
    let Some(dir) = workspace(&[
        ("src/generated.ts", ""),
        (
            "src/use.ts",
            "import { c } from './generated';\nexport const n: number = c;\n",
        ),
        ("src/App.svelte", "<p>x</p>\n"),
    ]) else {
        return;
    };
    let config = format!(
        "import fs from 'node:fs';\n\
         await new Promise((done) => setTimeout(done, 1500));\n\
         fs.writeFileSync(new URL('./src/generated.ts', import.meta.url), 'export const c = 1;\\n');\n\
         {CONFIG}"
    );
    fs::write(dir.path().join("svelte.config.js"), config).unwrap();
    assert_eq!(check(dir.path(), &[]), vec![]);
}

/// A config with no style preprocessor leaves every `<style>` as it is,
/// which is known once the config has been loaded: a later run with a
/// changed component does not load the config again to learn it.
#[test]
fn a_config_without_style_preprocessors_is_loaded_once() {
    let component = |color: &str| {
        format!("<p class=\"a\">x</p>\n<style>\n\t.a {{ color: {color}; }}\n</style>\n")
    };
    let Some(dir) = workspace(&[("src/App.svelte", &component("red"))]) else {
        return;
    };
    let root = dir.path();
    fs::write(
        root.join("svelte.config.js"),
        "import fs from 'node:fs';\n\
         fs.appendFileSync(new URL('./loads.log', import.meta.url), 'x');\n\
         export default {};\n",
    )
    .unwrap();
    let loads = || fs::read_to_string(root.join("loads.log")).unwrap_or_default();

    assert_eq!(check(root, &[]), vec![]);
    assert_eq!(loads(), "x");

    fs::write(root.join("src/App.svelte"), component("blue")).unwrap();
    assert_eq!(check(root, &[]), vec![]);
    assert_eq!(loads(), "x");
}

/// A preprocessor may load its own config only when it first runs
/// (`vitePreprocess` resolves the Vite config then, plugins and all, when
/// the project's config is a `svelte.config`). That is still the
/// project's code writing files: the compiler waits for it too.
#[test]
fn the_compiler_reads_what_a_preprocessors_first_run_wrote() {
    let Some(dir) = workspace(&[
        ("src/generated.ts", ""),
        (
            "src/use.ts",
            "import { c } from './generated';\nexport const n: number = c;\n",
        ),
        (
            "src/App.svelte",
            "<p class=\"a\">x</p>\n<style>\n\t.a { color: red; }\n</style>\n",
        ),
    ]) else {
        return;
    };
    fs::write(
        dir.path().join("svelte.config.js"),
        "import fs from 'node:fs';\n\
         let ready;\n\
         export default {\n\
             preprocess: [{\n\
                 name: 'lazy',\n\
                 async style() {\n\
                     ready ??= new Promise((done) => setTimeout(done, 1500)).then(() =>\n\
                         fs.writeFileSync(\n\
                             new URL('./src/generated.ts', import.meta.url),\n\
                             'export const c = 1;\\n'\n\
                         )\n\
                     );\n\
                     await ready;\n\
                 },\n\
             }],\n\
         };\n",
    )
    .unwrap();
    assert_eq!(check(dir.path(), &[]), vec![]);
}
