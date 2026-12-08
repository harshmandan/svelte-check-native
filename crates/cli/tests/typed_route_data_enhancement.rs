//! TSGO-ENHANCEMENT: a route's `data` is typed through a JavaScript
//! load function.
//!
//! SvelteKit's generated `$types.d.ts` reads a JavaScript `+page.js` by
//! a relative path to the user's source. `svelte-check --tsgo` resolves
//! that to the untyped source, so whatever the load function builds
//! from its untyped parameter is `any` in `data`. The default engine
//! types the parameter, and `data` with it; so do we, unless the
//! enhancement layer is off.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::fs;
use std::path::Path;
use std::process::Command;

fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp workspace");
    let files = [
        (
            "tsconfig.json",
            r#"{ "compilerOptions": { "strict": true, "module": "ESNext",
                 "moduleResolution": "bundler", "target": "ES2022",
                 "allowJs": true, "checkJs": false, "skipLibCheck": true,
                 "noEmit": true, "rootDirs": [".", ".svelte-kit/types"] },
                 "include": [".svelte-kit/types/**/$types.d.ts", "src/**/*.js",
                             "src/**/*.ts", "src/**/*.svelte"] }"#,
        ),
        (
            "src/routes/+page.js",
            "export function load(event) {\n\treturn { id: event.params.id };\n}\n",
        ),
        (
            "src/routes/+page.svelte",
            "<script lang=\"ts\">\n\tlet { data } = $props();\n\
             \tconst wrong: number = data.id;\n</script>\n\n<p>{wrong}</p>\n",
        ),
        (
            ".svelte-kit/types/src/routes/$types.d.ts",
            "export type PageLoadEvent = { params: { id: string } };\n\
             export type PageLoad = (event: PageLoadEvent) => unknown;\n\
             export type PageData = Awaited<ReturnType<typeof import('../../../../src/routes/+page.js').load>>;\n\
             export type PageProps = { data: PageData };\n",
        ),
    ];
    for (path, text) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    dir
}

/// `(file, 0-based line, 0-based character, code)` of every error.
fn check(root: &Path, extra: &[&str]) -> Vec<(String, u64, u64, String)> {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = crate_dir.parent().and_then(Path::parent).unwrap();
    let tsgo = svn_typecheck::discover(repo_root)
        .expect("could not locate native TypeScript; install dependencies or set TSGO_BIN");
    let output = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
        .args(["--workspace", root.to_str().unwrap()])
        .args(["--output", "machine-verbose"])
        .args(extra)
        .env("TSGO_BIN", tsgo.path)
        .env_remove("SVN_DISABLE_ENHANCE")
        .output()
        .expect("run svelte-check-native");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut diagnostics = Vec::new();
    for line in stdout.lines() {
        let rest = line.split_once(' ').map_or("", |(_, rest)| rest);
        if rest.starts_with('{') {
            let d: serde_json::Value = serde_json::from_str(rest).unwrap();
            if d["type"] == "ERROR" {
                diagnostics.push((
                    d["filename"].as_str().unwrap().to_string(),
                    d["start"]["line"].as_u64().unwrap(),
                    d["start"]["character"].as_u64().unwrap(),
                    d["code"].to_string(),
                ));
            }
        }
    }
    diagnostics.sort();
    diagnostics
}

#[test]
fn data_is_typed_through_a_javascript_load_function() {
    let dir = workspace();
    assert_eq!(
        check(dir.path(), &[]),
        vec![(
            "src/routes/+page.svelte".to_string(),
            2,
            7,
            "2322".to_string()
        )]
    );
}

#[test]
fn disable_enhance_reads_the_untyped_source_as_tsgo_does() {
    let dir = workspace();
    assert_eq!(check(dir.path(), &["--disable-enhance"]), vec![]);
}
