//! End to end through the TypeScript 7 mode: the repository's own
//! TypeScript 7.1 (`@typescript/native`) reads a `.svelte` file through
//! our content mapper and reports in the original file; a project that
//! maps no `.svelte` file fails the way svelte-check does.

#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A workspace whose `node_modules/@typescript` is the repository's and
/// whose `svelte` is the one `scripts/upstream-emit` pins, or `None`
/// when either isn't installed.
fn workspace(dir: &Path, content_mappers: bool) -> Option<()> {
    workspace_with(
        dir,
        content_mappers,
        "<script lang=\"ts\">\n\tlet count: number = 'one';\n</script>\n\n<p>{count}</p>\n",
    )
}

fn workspace_with(dir: &Path, content_mappers: bool, component: &str) -> Option<()> {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let typescript = repo.join("node_modules/@typescript").canonicalize().ok()?;
    let version = std::fs::read_to_string(typescript.join("native/package.json")).ok()?;
    if !version.contains("\"version\": \"7.1") && !version.contains("\"version\":\"7.1") {
        return None;
    }
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("node_modules")).unwrap();
    std::os::unix::fs::symlink(&typescript, dir.join("node_modules/@typescript")).unwrap();
    // The virtual code references Svelte's types, as svelte2tsx's does.
    let svelte = repo
        .join("scripts/upstream-emit/node_modules/svelte")
        .canonicalize()
        .ok()?;
    std::os::unix::fs::symlink(&svelte, dir.join("node_modules/svelte")).unwrap();
    let mappers = if content_mappers {
        r#", "contentMappers": [{ "package": "@sveltejs/ts-content-mapper" }]"#
    } else {
        ""
    };
    std::fs::write(
        dir.join("tsconfig.json"),
        format!(
            r#"{{ "compilerOptions": {{ "strict": true, "module": "esnext", "moduleResolution": "bundler", "target": "esnext", "skipLibCheck": true }}, "include": ["src/**/*"]{mappers} }}"#
        ),
    )
    .unwrap();
    std::fs::write(dir.join("src/App.svelte"), component).unwrap();
    Some(())
}

fn run(ws: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
        .args(["--workspace", ws.to_str().unwrap(), "--output", "machine"])
        .env_remove("TSGO_BIN")
        .env("CLAUDECODE", "")
        .output()
        .expect("binary should run")
}

#[test]
fn svelte_files_are_checked_through_the_content_mapper() {
    let tmp = tempfile::tempdir().unwrap();
    if workspace(tmp.path(), true).is_none() {
        return;
    }
    let out = run(tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(
            r#"ERROR "src/App.svelte" 2:6 "Type 'string' is not assignable to type 'number'.""#
        ),
        "{out:?}"
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn a_project_without_content_mappers_fails() {
    let tmp = tempfile::tempdir().unwrap();
    if workspace(tmp.path(), false).is_none() {
        return;
    }
    let out = run(tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(r#" FAILURE "No Svelte file is part of the TypeScript program of "#),
        "{out:?}"
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
}

#[test]
fn generated_code_problems_svelte2tsx_avoids_are_not_reported() {
    // A repeated event handler gets its own `createElement` call (no
    // duplicate property), and a `bind:contentRect` assignment sits in
    // an ignore region of the virtual code.
    let tmp = tempfile::tempdir().unwrap();
    let component = "<script lang=\"ts\">\n\tlet r: DOMRectReadOnly = $state(undefined as any);\n\tconst a = () => {};\n</script>\n\n<div on:click={a} on:click bind:contentRect={r}></div>\n";
    if workspace_with(tmp.path(), true, component).is_none() {
        return;
    }
    let out = run(tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains(" 0 ERRORS "), "{out:?}");
}

/// svelte-check runs the compiler with `--noEmit` whatever the tsconfig
/// says, so a project that would write over one of its inputs is checked
/// like any other, and nothing is written.
#[test]
fn a_project_that_would_emit_is_checked_without_emitting() {
    let tmp = tempfile::tempdir().unwrap();
    let component = "<script lang=\"ts\">\n\timport { greeting } from './util.js';\n\tlet n: number = greeting;\n</script>\n\n<p>{n}</p>\n";
    if workspace_with(tmp.path(), true, component).is_none() {
        return;
    }
    std::fs::write(
        tmp.path().join("src/util.js"),
        "export const greeting = 'hi';\n",
    )
    .unwrap();
    let config = tmp.path().join("tsconfig.json");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        text.replace("\"strict\": true", "\"strict\": true, \"allowJs\": true"),
    )
    .unwrap();

    let out = run(tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(
            r#"ERROR "src/App.svelte" 3:6 "Type 'string' is not assignable to type 'number'.""#
        ),
        "{out:?}"
    );
    assert!(!stdout.contains("would overwrite input file"), "{out:?}");
    let mut written: Vec<_> = std::fs::read_dir(tmp.path().join("src"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    written.sort();
    assert_eq!(written, ["App.svelte", "util.js"], "nothing may be emitted");
}

#[test]
fn an_error_on_a_bind_key_covers_the_name_alone() {
    // The content mapper's span map has no segment for the key's quotes,
    // so the range is `bind:checked`, not `bind:checked=` (svelte-check's
    // own range in this mode).
    let tmp = tempfile::tempdir().unwrap();
    let component = "<script lang=\"ts\">\n\tlet count = $state(0);\n</script>\n\n<input bind:checked={count} type=\"checkbox\" />\n";
    if workspace_with(tmp.path(), true, component).is_none() {
        return;
    }
    let out = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
        .args([
            "--workspace",
            tmp.path().to_str().unwrap(),
            "--output",
            "machine-verbose",
        ])
        .env_remove("TSGO_BIN")
        .env("CLAUDECODE", "")
        .output()
        .expect("binary should run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains(r#""start":{"line":4,"character":7},"end":{"line":4,"character":19}"#),
        "{stdout}"
    );
}

#[test]
fn an_error_outside_a_component_has_no_source() {
    // svelte-check labels only a component's errors in this mode; a `.ts`
    // file's come through with no source, and the human line ends at the
    // message's space.
    let tmp = tempfile::tempdir().unwrap();
    let component = "<script lang=\"ts\">\n\tconst n: number = 'x';\n</script>\n";
    if workspace_with(tmp.path(), true, component).is_none() {
        return;
    }
    std::fs::write(
        tmp.path().join("src/err.ts"),
        "export const s: string = 1;\n",
    )
    .unwrap();
    let output = |format: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
            .args([
                "--workspace",
                tmp.path().to_str().unwrap(),
                "--output",
                format,
            ])
            .env_remove("TSGO_BIN")
            .env("CLAUDECODE", "")
            .env("NO_COLOR", "1")
            .output()
            .expect("binary should run");
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let verbose = output("machine-verbose");
    let line = |file: &str| {
        verbose
            .lines()
            .find(|l| l.contains(&format!(r#""filename":"src/{file}""#)))
            .unwrap_or_else(|| panic!("no error in {file}: {verbose}"))
            .to_string()
    };
    assert!(!line("err.ts").contains(r#""source""#), "{verbose}");
    assert!(line("App.svelte").contains(r#""source":"ts""#), "{verbose}");
    let human = output("human");
    assert!(
        human.contains("Error: Type 'number' is not assignable to type 'string'. \n"),
        "{human}"
    );
    assert!(
        human.contains("Error: Type 'string' is not assignable to type 'number'. (ts)\n"),
        "{human}"
    );
}

/// An incremental run still consults TypeScript on every invocation.
#[test]
fn incremental_runs_preserve_errors_and_recheck_edits() {
    let tmp = tempfile::tempdir().unwrap();
    if workspace(tmp.path(), true).is_none() {
        return;
    }
    let timed = || {
        let out = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
            .args(["--workspace", tmp.path().to_str().unwrap()])
            .args(["--output", "machine", "--timings", "--incremental"])
            .env_remove("TSGO_BIN")
            .env_remove("SVN_DISABLE_REPLAY")
            .env("CLAUDECODE", "")
            .output()
            .expect("binary should run");
        let errors: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.split_once(' ').map(|(_, rest)| rest.to_string()))
            .filter(|l| l.starts_with("ERROR"))
            .collect();
        let replayed = String::from_utf8_lossy(&out.stderr).contains("nothing changed (replayed)");
        (errors, replayed)
    };
    let (first, replayed) = timed();
    assert!(!replayed, "the first run has nothing to replay");
    assert_eq!(first.len(), 1, "{first:?}");
    let (second, replayed) = timed();
    assert!(!replayed);
    assert_eq!(second, first);

    // An edit that fixes the error.
    std::fs::write(
        tmp.path().join("src/App.svelte"),
        "<script lang=\"ts\">\n\tlet count: number = 1;\n</script>\n\n<p>{count}</p>\n",
    )
    .unwrap();
    let (fixed, replayed) = timed();
    assert!(!replayed, "a component changed");
    assert_eq!(fixed, Vec::<String>::new());

    // A new file the tsconfig includes, with an error of its own.
    std::fs::write(
        tmp.path().join("src/new.ts"),
        "export const s: string = 1;\n",
    )
    .unwrap();
    let (added, replayed) = timed();
    assert!(!replayed, "a file was added");
    assert_eq!(added.len(), 1, "{added:?}");
    let (again, replayed) = timed();
    assert!(!replayed);
    assert_eq!(again, added);
}

/// The project's tsconfig with `extra` as further top-level members.
fn tsconfig_with(dir: &Path, compiler_options: &str, extra: &str) {
    std::fs::write(
        dir.join("tsconfig.json"),
        format!(
            r#"{{ "compilerOptions": {{ "strict": true, "noEmit": true, "module": "esnext", "moduleResolution": "bundler", "target": "esnext", "skipLibCheck": true{compiler_options} }}, "include": ["src/**/*"], "contentMappers": [{{ "package": "@sveltejs/ts-content-mapper" }}]{extra} }}"#
        ),
    )
    .unwrap();
}

const WITH_PROP: &str = "<script lang=\"ts\">\n\texport let foo: number = 1;\n</script>\n<div someAttr=\"x\">{foo}</div>\n";

/// `compilerOptions.customElement` can be a function of the file name.
/// svelte-check's mapper asks it for each component, and the ones it
/// says yes for get accessors: their exported props are properties of
/// the instance.
#[test]
fn a_custom_element_function_decides_accessors_per_file() {
    let tmp = tempfile::tempdir().unwrap();
    if workspace_with(tmp.path(), true, WITH_PROP).is_none() {
        return;
    }
    let ws = tmp.path();
    std::fs::write(ws.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(
        ws.join("svelte.config.js"),
        "export default { compilerOptions: { customElement: ({ filename }) => filename.endsWith('El.svelte') } };\n",
    )
    .unwrap();
    std::fs::write(ws.join("src/El.svelte"), WITH_PROP).unwrap();
    std::fs::write(
        ws.join("src/read.ts"),
        "import type El from './El.svelte';\nimport type App from './App.svelte';\nimport type LibEl from 'widgets/LibEl.svelte';\nexport const a = (c: El): string => c.foo;\nexport const b = (c: App): string => c.foo;\nexport const c = (c: LibEl): string => c.foo;\n",
    )
    .unwrap();
    // A component of an installed package is asked about too.
    std::fs::create_dir_all(ws.join("node_modules/widgets")).unwrap();
    std::fs::write(
        ws.join("node_modules/widgets/package.json"),
        r#"{ "name": "widgets", "version": "1.0.0", "type": "module", "peerDependencies": { "svelte": "^5.0.0" }, "exports": { "./*": "./*" } }"#,
    )
    .unwrap();
    std::fs::write(ws.join("node_modules/widgets/LibEl.svelte"), WITH_PROP).unwrap();
    let out = run(ws);
    let stdout = String::from_utf8_lossy(&out.stdout);
    // `c.foo` is a number on the custom elements alone.
    for place in ["4:37", "6:40"] {
        assert!(
            stdout.contains(&format!(
                r#"ERROR "src/read.ts" {place} "Type 'number' is not assignable to type 'string'.""#
            )),
            "{out:?}"
        );
    }
    assert!(!stdout.contains(r#""src/read.ts" 5:"#), "{out:?}");
}

/// The Svelte config's `namespace: 'foreign'` reaches svelte-check's
/// mapper, which then leaves attribute names as written; without it
/// they are lowercased.
#[test]
fn a_foreign_namespace_keeps_attribute_case() {
    let tmp = tempfile::tempdir().unwrap();
    if workspace_with(tmp.path(), true, WITH_PROP).is_none() {
        return;
    }
    let ws = tmp.path();
    let stdout = String::from_utf8_lossy(&run(ws).stdout).into_owned();
    assert!(
        stdout.contains(r#"'\"someattr\"' does not exist"#),
        "{stdout}"
    );
    std::fs::write(ws.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(
        ws.join("svelte.config.js"),
        "export default { compilerOptions: { namespace: 'foreign' } };\n",
    )
    .unwrap();
    let stdout = String::from_utf8_lossy(&run(ws).stdout).into_owned();
    assert!(
        stdout.contains(r#"'\"someAttr\"' does not exist"#),
        "{stdout}"
    );
}

/// The tsconfig's `svelteOptions.namespace` names the element typings
/// svelte-check's mapper writes in place of `svelteHTML`.
#[test]
fn the_tsconfig_names_the_element_typings() {
    let tmp = tempfile::tempdir().unwrap();
    if workspace_with(tmp.path(), true, WITH_PROP).is_none() {
        return;
    }
    let ws = tmp.path();
    tsconfig_with(
        ws,
        "",
        r#", "svelteOptions": { "namespace": "svelteNative" }"#,
    );
    let stdout = String::from_utf8_lossy(&run(ws).stdout).into_owned();
    assert!(stdout.contains("svelteNative"), "{stdout}");
    assert!(!stdout.contains("svelteHTML"), "{stdout}");
}

/// With `declaration` on, TypeScript reports a component whose type
/// names something only the render function has. A type the props name
/// moves to module scope where it can; one that reads a local value
/// cannot, and its component is the one reported.
#[test]
fn declaration_errors_follow_where_the_types_are() {
    let tmp = tempfile::tempdir().unwrap();
    let movable = "<script lang=\"ts\">\n\tinterface Props { a: number }\n\tlet { a }: Props = $props();\n</script>\n{a}\n";
    if workspace_with(tmp.path(), true, movable).is_none() {
        return;
    }
    let ws = tmp.path();
    tsconfig_with(ws, r#", "declaration": true"#, "");
    std::fs::write(
        ws.join("src/Local.svelte"),
        "<script lang=\"ts\">\n\tconst local = { k: 1 };\n\tinterface Props { v: typeof local }\n\tlet { v }: Props = $props();\n</script>\n{v.k}\n",
    )
    .unwrap();
    let stdout = String::from_utf8_lossy(&run(ws).stdout).into_owned();
    assert!(
        stdout.contains(
            r#"ERROR "src/Local.svelte" 1:1 "Exported variable 'Local' has or is using private name 'Props'.""#
        ),
        "{stdout}"
    );
    assert!(!stdout.contains(r#""src/App.svelte""#), "{stdout}");
}

/// With `isolatedDeclarations` a component's default export is
/// annotated where its type is written in the source, and TypeScript
/// reports the ones that could not be.
#[test]
fn isolated_declarations_reports_only_what_cannot_be_annotated() {
    let tmp = tempfile::tempdir().unwrap();
    let typed = "<script lang=\"ts\">\n\tlet { a }: { a: number } = $props();\n\texport function twice(): number { return a * 2; }\n</script>\n{a}\n";
    if workspace_with(tmp.path(), true, typed).is_none() {
        return;
    }
    let ws = tmp.path();
    tsconfig_with(
        ws,
        r#", "declaration": true, "isolatedDeclarations": true"#,
        "",
    );
    // No return type: the export's type is not in the source.
    std::fs::write(
        ws.join("src/Inferred.svelte"),
        "<script lang=\"ts\">\n\tlet { a }: { a: number } = $props();\n\texport function twice() { return a * 2; }\n</script>\n{a}\n",
    )
    .unwrap();
    let stdout = String::from_utf8_lossy(&run(ws).stdout).into_owned();
    assert!(
        stdout.contains(
            r#"ERROR "src/Inferred.svelte" 1:1 "Variable must have an explicit type annotation with --isolatedDeclarations.""#
        ),
        "{stdout}"
    );
    assert!(!stdout.contains(r#""src/App.svelte""#), "{stdout}");
}

/// A problem in a type parameter's constraint is reported in the
/// `generics` attribute, where it is written: the render function's
/// type parameters are that text.
#[test]
fn an_error_in_a_generics_constraint_is_reported_in_the_attribute() {
    let tmp = tempfile::tempdir().unwrap();
    let component = "<script lang=\"ts\" generics=\"T extends Missing\">\n\tlet { a }: { a: T } = $props();\n</script>\n{a}\n";
    if workspace_with(tmp.path(), true, component).is_none() {
        return;
    }
    let stdout = String::from_utf8_lossy(&run(tmp.path()).stdout).into_owned();
    assert!(
        stdout.contains(r#"ERROR "src/App.svelte" 1:39 "Cannot find name 'Missing'.""#),
        "{stdout}"
    );
}

fn expect_errors(out: Output, count: usize) {
    assert_eq!(out.status.code(), Some(i32::from(count > 0)), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stdout).contains(&format!(" {count} ERRORS ")),
        "{out:?}"
    );
}

#[test]
fn config_load_can_add_program_files_outside_kit_output() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path();
    if workspace_with(ws, true, "<p>ok</p>").is_none() {
        return;
    }
    for dir in [
        "node_modules/@sveltejs/kit",
        "node_modules/$app",
        ".svelte-kit/types",
    ] {
        std::fs::create_dir_all(ws.join(dir)).unwrap();
    }
    std::fs::write(
        ws.join("node_modules/@sveltejs/kit/package.json"),
        r#"{"name":"@sveltejs/kit","version":"3.5.3"}"#,
    )
    .unwrap();
    std::fs::write(
        ws.join("node_modules/$app/tsconfig.json"),
        r#"{"compilerOptions":{"rootDirs":["../..","../../.svelte-kit/types"]}}"#,
    )
    .unwrap();
    tsconfig_with(ws, "", r#", "extends":"$app/tsconfig""#);
    std::fs::write(
        ws.join("svelte.config.mjs"),
        r#"
        import fs from 'node:fs';
        await new Promise(resolve => setTimeout(resolve, 250));
        fs.writeFileSync(new URL('./src/new.ts', import.meta.url), 'const n: number = true;');
        export default {};
    "#,
    )
    .unwrap();
    for _ in 0..2 {
        let out = run(ws);
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("src/new.ts"),
            "{out:?}"
        );
        expect_errors(out, 1);
    }
}

#[test]
fn rechecks_imports_when_resolution_changes_outside_include() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path();
    if workspace_with(ws, true, "<p>ok</p>").is_none() {
        return;
    }
    std::fs::write(
        ws.join("src/read.ts"),
        "import { x } from '../lib'; export const s: string = x;",
    )
    .unwrap();
    expect_errors(run(ws), 1);
    std::fs::create_dir(ws.join("lib")).unwrap();
    std::fs::write(ws.join("lib/index.ts"), "export const x = 'ok';").unwrap();
    expect_errors(run(ws), 0);
    std::fs::write(ws.join("lib.ts"), "export const x = 1;").unwrap();
    expect_errors(run(ws), 1);
    std::fs::remove_file(ws.join("lib.ts")).unwrap();
    expect_errors(run(ws), 0);
}

#[test]
fn executable_configs_and_styles_run_with_the_current_environment() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path();
    if workspace_with(ws, true, "<p>ok</p><style>p { color: red }</style>").is_none() {
        return;
    }
    std::fs::write(
        ws.join("svelte.config.mjs"),
        r#"
        if (process.env.TEST_STAGE === 'config') throw Error('config failed');
        export default { preprocess: { style({content}) {
            if (process.env.TEST_STAGE === 'style') throw Error('style failed');
            return {code: content};
        } } };
    "#,
    )
    .unwrap();
    for (stage, disable) in [
        ("", ""),
        ("config", ""),
        ("", ""),
        ("style", ""),
        ("config", "1"),
        ("", "1"),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
            .arg("--workspace")
            .arg(ws)
            .args(["--output", "machine"])
            .env_remove("TSGO_BIN")
            .env("TEST_STAGE", stage)
            .env("SVN_DISABLE_REPLAY", disable)
            .output()
            .unwrap();
        if !stage.is_empty() {
            assert!(
                String::from_utf8_lossy(&out.stdout).contains(&format!("{stage} failed")),
                "{out:?}"
            );
        }
        expect_errors(out, usize::from(!stage.is_empty()));
    }
}

#[test]
fn custom_elements_use_transformed_paths_with_both_tsconfig_locations() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path();
    if workspace_with(ws, true, "<p>ok</p>").is_none() {
        return;
    }
    std::fs::create_dir(ws.join(".generated")).unwrap();
    std::fs::write(
        ws.join(".generated/Child.svelte"),
        WITH_PROP.replace(" someAttr=\"x\"", ""),
    )
    .unwrap();
    std::fs::write(ws.join("Unused.svelte"), WITH_PROP).unwrap();
    std::fs::write(ws.join("src/read.ts"), "import Child from '../.generated/Child.svelte'; export const read = (c: InstanceType<typeof Child>): string => c.foo;").unwrap();
    std::fs::write(
        ws.join("svelte.config.mjs"),
        r#"
        import fs from 'node:fs';
        export default {compilerOptions:{customElement: ({filename}) => {
            fs.appendFileSync(new URL('./calls', import.meta.url), filename + '\n');
            return filename.endsWith('Child.svelte');
        }}};
    "#,
    )
    .unwrap();
    tsconfig_with(ws, "", "");
    let config = ws.join("tsconfig.json");
    std::fs::write(
        &config,
        std::fs::read_to_string(&config)
            .unwrap()
            .replace("src/**/*", "${configDir}/src/**/*"),
    )
    .unwrap();
    let normal = run(ws);
    let issues = |out: &Output| {
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|line| {
                line.split_once(" ERROR ")
                    .map(|(_, issue)| issue.to_owned())
            })
            .collect::<Vec<_>>()
    };
    let expected = issues(&normal);
    expect_errors(normal, 1);
    // Force the same fallback as a read-only project without relying on permissions.
    let occupied = ws.join(".tsconfig.json.svelte-check-native.json");
    std::fs::write(&occupied, "untouched").unwrap();
    let fallback = run(ws);
    assert_eq!(issues(&fallback), expected);
    assert!(
        String::from_utf8_lossy(&fallback.stdout)
            .contains("Type 'number' is not assignable to type 'string'"),
        "{fallback:?}"
    );
    expect_errors(fallback, 1);
    assert_eq!(std::fs::read_to_string(occupied).unwrap(), "untouched");
    let calls = std::fs::read_to_string(ws.join("calls")).unwrap();
    assert!(!calls.contains("Unused.svelte"), "{calls}");
    assert_eq!(calls.matches("Child.svelte").count(), 2);
}

#[test]
fn custom_element_paths_do_not_fill_the_compiler_environment() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path();
    if workspace_with(ws, true, "<p>ok</p>").is_none() {
        return;
    }
    // The old pre-scan would serialize over 128 KiB into one environment
    // variable (E2BIG on Linux). None of these files enter the program.
    let dir = ws.join("unrelated").join("nested/".repeat(80));
    std::fs::create_dir_all(&dir).unwrap();
    for i in 0..240 {
        std::fs::write(dir.join(format!("Unused{i}.svelte")), "").unwrap();
    }
    std::fs::write(
        ws.join("svelte.config.mjs"),
        r#"
        import fs from 'node:fs';
        export default {compilerOptions:{customElement: ({filename}) => {
            fs.appendFileSync(new URL('./calls', import.meta.url), filename + '\n');
            return true;
        }}};
        "#,
    )
    .unwrap();
    expect_errors(run(ws), 0);
    let calls = std::fs::read_to_string(ws.join("calls")).unwrap();
    assert!(calls.contains("App.svelte"), "{calls}");
    assert!(!calls.contains("Unused"), "{calls}");
}
