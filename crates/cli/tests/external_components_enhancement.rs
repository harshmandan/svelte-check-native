//! Components from another package of a monorepo, typed the way the
//! default svelte-check engine types them (a TSGO-ENHANCEMENT).
//!
//! The default engine answers for a `X.d.svelte.ts` beside every
//! `X.svelte` the compiler looks at, so a component reached through a
//! package's `exports`, a relative path out of the app, or a `.ts` barrel
//! is typed from its props. `--tsgo` can't: the `exports` import is
//! TS2307 and the other two fall to svelte's `*.svelte` wildcard, so a
//! callback prop's parameter is implicit `any`.
//!
//! Once a component is in the program its own errors are reported, as
//! both engines report every file of the program outside the workspace
//! (`--tsgo` reports a `.ts` barrel's).

#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::fs;
use std::path::Path;
use std::process::Command;

const LINK_LIST: &str = r#"<script lang="ts">
	import { fmt } from './fmt';
	import Item from './Item.svelte';
	let { keys, href }: { keys: string[]; href: (key: string) => string } = $props();
	const wrong: number = 'not a number';
</script>

{#each keys as key}<Item label={fmt(key)} {href} {key} />{/each}
"#;

const ITEM: &str = r#"<script lang="ts">
	let { label, key, href }: { label: string; key: string; href: (key: string) => string } = $props();
</script>

<a href={href(key)}>{label}</a>
"#;

const PAGE: &str = r#"<script lang="ts">
	import Exported from '@repro/ui/link-list';
	import Relative from '../../../../packages/ui/src/LinkList.svelte';
	import { LinkList as Barrel } from '@repro/ui';
</script>

<Exported keys={['a']} href={(key) => key.toUpperCase()} />
<Relative keys={['a']} href={(key) => key.toUpperCase()} />
<Barrel keys={['a']} href={(key) => key.toUpperCase()} />
<Exported keys={['a']} href={(key) => key.toFixed()} />
"#;

/// A pnpm-style monorepo: `packages/ui` holds the components and is
/// linked into `apps/web/node_modules/@repro/ui`; `apps/web` is the
/// workspace that gets checked. `extra` adds or replaces files. No
/// `svelte` package: the overlay's own shims stand in for its types, and
/// `ambient.d.ts` for its `*.svelte` wildcard.
fn monorepo(extra: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp monorepo");
    let root = dir.path();
    let mut files: Vec<(&str, &str)> = vec![
        (
            "packages/ui/package.json",
            r#"{ "name": "@repro/ui", "version": "0.0.0", "type": "module",
                 "exports": { ".": "./src/index.ts", "./link-list": "./src/LinkList.svelte" } }"#,
        ),
        ("packages/ui/src/LinkList.svelte", LINK_LIST),
        ("packages/ui/src/Item.svelte", ITEM),
        (
            "packages/ui/src/fmt.ts",
            "export const fmt = (s: string): string => s.toUpperCase();\n",
        ),
        (
            "packages/ui/src/index.ts",
            "export { default as LinkList } from './LinkList.svelte';\n",
        ),
        (
            "apps/web/package.json",
            r#"{ "name": "web", "private": true, "type": "module" }"#,
        ),
        (
            "apps/web/tsconfig.json",
            r#"{ "compilerOptions": { "strict": true, "module": "ESNext",
                 "moduleResolution": "bundler", "target": "ES2022",
                 "verbatimModuleSyntax": true, "skipLibCheck": true, "noEmit": true },
                 "include": ["src/**/*.ts", "src/**/*.svelte"] }"#,
        ),
        ("apps/web/src/routes/Page.svelte", PAGE),
        // svelte's own wildcard, which types every `.svelte` import
        // nothing else does.
        (
            "apps/web/src/ambient.d.ts",
            "declare module '*.svelte' {\n    const component: any;\n    export default component;\n}\n",
        ),
    ];
    for (path, text) in extra {
        files.retain(|(p, _)| p != path);
        files.push((path, text));
    }
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let link = root.join("apps/web/node_modules/@repro/ui");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("../../../../packages/ui", &link).unwrap();
    dir
}

/// `(file, 0-based line, 0-based character, code)` of every diagnostic,
/// and the COMPLETED line.
fn check(root: &Path, extra: &[&str]) -> (Vec<(String, u64, u64, String)>, String) {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = crate_dir.parent().and_then(Path::parent).unwrap();
    let tsgo = svn_typecheck::discover(repo_root)
        .expect("could not locate native TypeScript; install dependencies or set TSGO_BIN");
    let web = root.join("apps/web");
    let output = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
        .args(["--workspace", web.to_str().unwrap()])
        .args(["--output", "machine-verbose"])
        .args(extra)
        .env("TSGO_BIN", tsgo.path)
        .env_remove("SVN_DISABLE_ENHANCE")
        .env_remove("SVN_EXTERNAL_COMPONENTS")
        .output()
        .expect("run svelte-check-native");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut diagnostics = Vec::new();
    let mut completed = String::new();
    for line in stdout.lines() {
        let rest = line.split_once(' ').map_or("", |(_, rest)| rest);
        if rest.starts_with('{') {
            let d: serde_json::Value = serde_json::from_str(rest).unwrap();
            diagnostics.push((
                d["filename"].as_str().unwrap().to_string(),
                d["start"]["line"].as_u64().unwrap(),
                d["start"]["character"].as_u64().unwrap(),
                d["code"].to_string(),
            ));
        } else if rest.starts_with("COMPLETED") {
            completed = rest.to_string();
        }
    }
    diagnostics.sort();
    (diagnostics, completed)
}

fn at(line: u64, character: u64, code: &str) -> (String, u64, u64, String) {
    (
        "src/routes/Page.svelte".to_string(),
        line,
        character,
        code.to_string(),
    )
}

/// What `svelte-check --tsgo` reports for [`PAGE`].
fn tsgo_output() -> Vec<(String, u64, u64, String)> {
    vec![
        at(1, 22, "2307"),
        at(6, 30, "7006"),
        at(7, 30, "7006"),
        at(8, 28, "7006"),
        at(9, 30, "7006"),
    ]
}

#[test]
fn components_from_another_package_are_typed() {
    let dir = monorepo(&[]);
    let (diagnostics, completed) = check(dir.path(), &["--external-components"]);
    // The deliberate mistake (`key` is a `string`), and LinkList's own.
    let link_list = (
        "../../packages/ui/src/LinkList.svelte".to_string(),
        4,
        7,
        "2322".to_string(),
    );
    assert_eq!(diagnostics, vec![link_list, at(9, 42, "2551")]);
    assert_eq!(
        completed,
        "COMPLETED 2 FILES 2 ERRORS 0 WARNINGS 2 FILES_WITH_PROBLEMS"
    );
}

/// Typing another package's components is asked for; a plain run
/// reports what `svelte-check --tsgo` reports.
#[test]
fn the_default_run_keeps_the_tsgo_output() {
    let dir = monorepo(&[]);
    let (diagnostics, _) = check(dir.path(), &[]);
    assert_eq!(diagnostics, tsgo_output());
}

/// The environment variable asks for it as the flag does.
#[test]
fn the_environment_variable_types_them_too() {
    let dir = monorepo(&[]);
    let by_flag = check(dir.path(), &["--external-components"]);
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let repo_root = crate_dir.parent().and_then(Path::parent).unwrap();
    let tsgo = svn_typecheck::discover(repo_root).expect("native TypeScript");
    let output = Command::new(env!("CARGO_BIN_EXE_svelte-check-native"))
        .args(["--workspace", dir.path().join("apps/web").to_str().unwrap()])
        .args(["--output", "machine-verbose"])
        .env("TSGO_BIN", tsgo.path)
        .env_remove("SVN_DISABLE_ENHANCE")
        .env("SVN_EXTERNAL_COMPONENTS", "1")
        .output()
        .expect("run svelte-check-native");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let completed = stdout.lines().last().unwrap_or_default();
    assert!(
        completed.ends_with(&by_flag.1),
        "{completed} vs {}",
        by_flag.1
    );
    assert_ne!(by_flag.0, tsgo_output());
}

/// `--disable-enhance` wins over the flag.
#[test]
fn disable_enhance_keeps_the_tsgo_output() {
    let dir = monorepo(&[]);
    let (diagnostics, _) = check(dir.path(), &["--external-components", "--disable-enhance"]);
    assert_eq!(diagnostics, tsgo_output());
}

#[test]
fn a_component_with_its_own_declaration_is_left_to_it() {
    // The default engine steps aside for a `.svelte.d.ts` beside the
    // component, and the compiler doesn't look for one behind an
    // `exports` target: both engines report what `--tsgo` reports for
    // the `exports` import.
    let dir = monorepo(&[
        (
            "packages/ui/src/LinkList.svelte.d.ts",
            "import type { Component } from 'svelte';\n\
             declare const C: Component<{ keys: string[]; href: (key: number) => string }>;\n\
             export default C;\n",
        ),
        (
            "apps/web/src/routes/Page.svelte",
            "<script lang=\"ts\">\n\timport Exported from '@repro/ui/link-list';\n</script>\n\n\
             <Exported keys={['a']} href={(key) => key.toUpperCase()} />\n",
        ),
    ]);
    let (diagnostics, _) = check(dir.path(), &["--external-components"]);
    assert_eq!(diagnostics, vec![at(1, 22, "2307"), at(4, 30, "7006")]);
}

#[test]
fn a_svelte_only_export_condition_is_not_followed() {
    // The compiler's own conditions decide, as in the default engine:
    // `svelte` is not one of them.
    let dir = monorepo(&[
        (
            "packages/ui/package.json",
            r#"{ "name": "@repro/ui", "version": "0.0.0", "type": "module",
                 "exports": { "./link-list": { "svelte": "./src/LinkList.svelte" } } }"#,
        ),
        (
            "apps/web/src/routes/Page.svelte",
            "<script lang=\"ts\">\n\timport Exported from '@repro/ui/link-list';\n</script>\n\n\
             <Exported keys={['a']} href={(key) => key.toUpperCase()} />\n",
        ),
    ]);
    let (diagnostics, _) = check(dir.path(), &["--external-components"]);
    assert_eq!(diagnostics, vec![at(1, 22, "2307"), at(4, 30, "7006")]);
}

#[test]
fn a_javascript_component_gets_the_tsgo_output() {
    // The default engine types a JavaScript component only when the
    // compiler loads it as JavaScript, and reports TS7016 when it comes
    // through `node_modules`. Left out, it gets what `--tsgo` gives it.
    let dir = monorepo(&[
        (
            "packages/ui/package.json",
            r#"{ "name": "@repro/ui", "version": "0.0.0", "type": "module",
                 "exports": { "./tag": "./src/Tag.svelte" } }"#,
        ),
        (
            "packages/ui/src/Tag.svelte",
            "<script>\n\t/** @type {{ name: string; onpick: (name: string) => void }} */\n\
             \tlet { name, onpick } = $props();\n</script>\n\n\
             <button onclick={() => onpick(name)}>{name}</button>\n",
        ),
        (
            "apps/web/src/routes/Page.svelte",
            "<script lang=\"ts\">\n\timport Tag from '@repro/ui/tag';\n</script>\n\n\
             <Tag name=\"ok\" onpick={(name) => name.toUpperCase()} />\n",
        ),
    ]);
    let (diagnostics, _) = check(dir.path(), &["--external-components"]);
    assert_eq!(diagnostics, vec![at(1, 17, "2307"), at(4, 24, "7006")]);
}

#[test]
fn a_javascript_component_loaded_as_javascript_is_typed() {
    // Under `allowJs` the default engine types a JavaScript component the
    // compiler loads as JavaScript: one reached by a relative import out
    // of a barrel, whether a `paths` pattern or a `node_modules` link
    // (followed to its real path) found the barrel.
    let tag = "<script>\n\t/** @type {{ name: string; onpick: (name: string) => void }} */\n\
               \tlet { name, onpick } = $props();\n</script>\n\n\
               <button onclick={() => onpick(name)}>{name}</button>\n";
    let tsconfig = r#"{ "compilerOptions": { "strict": true, "module": "ESNext",
         "moduleResolution": "bundler", "target": "ES2022", "allowJs": true,
         "verbatimModuleSyntax": true, "skipLibCheck": true, "noEmit": true,
         "paths": { "$ui": ["../../packages/ui/src/index.ts"] } },
         "include": ["src/**/*.ts", "src/**/*.svelte"] }"#;
    for import in [
        "import { Tag } from '$ui';",
        "import { Tag } from '@repro/ui';",
    ] {
        let page = format!(
            "<script lang=\"ts\">\n\t{import}\n</script>\n\n\
             <Tag name=\"ok\" onpick={{(name) => name.toUpperCase()}} />\n"
        );
        let dir = monorepo(&[
            ("packages/ui/src/Tag.svelte", tag),
            (
                "packages/ui/src/index.ts",
                "export { default as Tag } from './Tag.svelte';\n",
            ),
            ("apps/web/tsconfig.json", tsconfig),
            ("apps/web/src/routes/Page.svelte", &page),
        ]);
        let (diagnostics, _) = check(dir.path(), &["--external-components"]);
        assert_eq!(diagnostics, vec![], "{import}");
    }
}

#[test]
fn imports_inside_another_package_resolve_from_that_package() {
    // `dep` is a dependency of `packages/ui` alone, and `#lib/*` maps
    // through `packages/ui`'s own `imports` (the app maps it elsewhere).
    // The default engine resolves both from the component, so the
    // callback parameter is typed `string` and only the deliberate
    // mistake is reported.
    let dir = monorepo(&[
        (
            "packages/ui/package.json",
            r##"{ "name": "@repro/ui", "version": "0.0.0", "type": "module",
                 "exports": { "./link-list": "./src/LinkList.svelte" },
                 "imports": { "#lib/*": "./src/lib/*" } }"##,
        ),
        (
            "packages/ui/node_modules/dep/package.json",
            r#"{ "name": "dep", "type": "module", "exports": { ".": { "types": "./index.d.ts" } } }"#,
        ),
        (
            "packages/ui/node_modules/dep/index.d.ts",
            "export declare function label(key: string): string;\n",
        ),
        (
            "packages/ui/src/lib/shout.ts",
            "export function shout(text: string): string {\n\treturn text.toUpperCase();\n}\n",
        ),
        (
            "packages/ui/src/LinkList.svelte",
            "<script lang=\"ts\">\n\timport { label } from 'dep';\n\timport { shout } from '#lib/shout.js';\n\
             \tlet { keys, href }: { keys: string[]; href: (text: ReturnType<typeof label>) => ReturnType<typeof shout> } = $props();\n\
             </script>\n\n{#each keys as key}<a href={href(label(key))}>{shout(key)}</a>{/each}\n",
        ),
        (
            "apps/web/package.json",
            r##"{ "name": "web", "private": true, "type": "module",
                 "imports": { "#lib/*": "./src/elsewhere/*" } }"##,
        ),
        (
            "apps/web/src/routes/Page.svelte",
            "<script lang=\"ts\">\n\timport Exported from '@repro/ui/link-list';\n</script>\n\n\
             <Exported keys={['a']} href={(text) => text.toUpperCase()} />\n\
             <Exported keys={['a']} href={(text) => text.toFixed()} />\n",
        ),
    ]);
    let (diagnostics, completed) = check(dir.path(), &["--external-components"]);
    assert_eq!(diagnostics, vec![at(5, 44, "2551")]);
    assert_eq!(
        completed,
        "COMPLETED 1 FILES 1 ERRORS 0 WARNINGS 1 FILES_WITH_PROBLEMS"
    );
    // Nothing of the cache is written into the other package.
    let entries: Vec<_> = fs::read_dir(dir.path().join("packages/ui/node_modules"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(entries, vec![std::ffi::OsString::from("dep")]);
}

#[test]
fn a_relative_import_in_another_package_is_not_taken_from_the_app() {
    // Both the app and the package have `src/kinds.ts`. The package's
    // component imports its own `./kinds.js`; the app's file at the
    // same relative path must not stand in for it.
    let dir = monorepo(&[
        (
            "packages/ui/src/kinds.ts",
            "export type Kind = 'info' | 'error';\n",
        ),
        (
            "packages/ui/src/LinkList.svelte",
            "<script lang=\"ts\">\n\timport type { Kind } from './kinds.js';\n\
             \tlet { kind }: { kind: Kind } = $props();\n</script>\n\n<p>{kind}</p>\n",
        ),
        ("apps/web/src/kinds.ts", "export type Other = number;\n"),
        (
            "apps/web/src/routes/Page.svelte",
            "<script lang=\"ts\">\n\timport Exported from '@repro/ui/link-list';\n</script>\n\n\
             <Exported kind=\"info\" />\n<Exported kind=\"nope\" />\n",
        ),
    ]);
    let (diagnostics, completed) = check(dir.path(), &["--external-components"]);
    assert_eq!(diagnostics, vec![at(5, 10, "2322")]);
    assert_eq!(
        completed,
        "COMPLETED 1 FILES 1 ERRORS 0 WARNINGS 1 FILES_WITH_PROBLEMS"
    );
}

#[test]
fn a_component_the_tsconfig_lists_from_another_package_is_checked() {
    // Nothing imports `LinkList.svelte`; the app's tsconfig names it in
    // `files`. The default engine checks it like the project's own files
    // and reports its error; `--tsgo` fails on the entry instead.
    let dir = monorepo(&[
        (
            "apps/web/tsconfig.json",
            r#"{ "compilerOptions": { "strict": true, "module": "ESNext",
                 "moduleResolution": "bundler", "target": "ES2022",
                 "verbatimModuleSyntax": true, "skipLibCheck": true, "noEmit": true },
                 "include": ["src/**/*.ts", "src/**/*.svelte"],
                 "files": ["../../packages/ui/src/LinkList.svelte"] }"#,
        ),
        (
            "apps/web/src/routes/Page.svelte",
            "<script lang=\"ts\">\n\tconst ok: string = 'ok';\n</script>\n\n<p>{ok}</p>\n",
        ),
    ]);
    let (diagnostics, completed) = check(dir.path(), &["--external-components"]);
    assert_eq!(
        diagnostics,
        vec![(
            "../../packages/ui/src/LinkList.svelte".to_string(),
            4,
            7,
            "2322".to_string()
        )]
    );
    assert_eq!(
        completed,
        "COMPLETED 2 FILES 1 ERRORS 0 WARNINGS 1 FILES_WITH_PROBLEMS"
    );
    let (diagnostics, _) = check(dir.path(), &["--disable-enhance"]);
    assert_eq!(diagnostics, vec![]);
}

const CLEAN_LINK_LIST: &str = r#"<script lang="ts">
	let { keys, href }: { keys: string[]; href: (key: string) => string } = $props();
</script>

{#each keys as key}<a href={href(key)}>{key}</a>{/each}
"#;

#[test]
fn components_at_the_same_path_in_two_packages_keep_their_own_types() {
    // `packages/other` has a component at the same path as `packages/ui`'s
    // (`src/LinkList.svelte`), with other props, behind its own barrel.
    // Each import must get its own package's component.
    let dir = monorepo(&[
        ("packages/ui/src/LinkList.svelte", CLEAN_LINK_LIST),
        (
            "packages/other/package.json",
            r#"{ "name": "@repro/other", "version": "0.0.0", "type": "module",
                 "exports": { ".": "./src/index.ts" } }"#,
        ),
        (
            "packages/other/src/LinkList.svelte",
            "<script lang=\"ts\">\n\tlet { count }: { count: number } = $props();\n</script>\n\n<p>{count}</p>\n",
        ),
        (
            "packages/other/src/index.ts",
            "export { default as LinkList } from './LinkList.svelte';\n",
        ),
        (
            "apps/web/src/routes/Page.svelte",
            "<script lang=\"ts\">\n\timport { LinkList } from '@repro/ui';\n\
             \timport { LinkList as Other } from '@repro/other';\n</script>\n\n\
             <LinkList keys={['a']} href={(key) => key.toUpperCase()} />\n\
             <Other count={1} />\n<Other count=\"nope\" />\n",
        ),
    ]);
    let link = dir.path().join("apps/web/node_modules/@repro/other");
    std::os::unix::fs::symlink("../../../../packages/other", &link).unwrap();
    let (diagnostics, completed) = check(dir.path(), &["--external-components"]);
    assert_eq!(diagnostics, vec![at(7, 7, "2322")]);
    assert_eq!(
        completed,
        "COMPLETED 1 FILES 1 ERRORS 0 WARNINGS 1 FILES_WITH_PROBLEMS"
    );
}

#[test]
fn an_app_component_at_the_same_path_as_the_one_it_wraps_is_not_its_own_import() {
    // The app's `src/LinkList.svelte` wraps the package's, which sits at
    // the same path relative to its package. The package's barrel must
    // reach the package's component, not the app's wrapper.
    let dir = monorepo(&[
        ("packages/ui/src/LinkList.svelte", CLEAN_LINK_LIST),
        (
            "apps/web/src/LinkList.svelte",
            "<script lang=\"ts\">\n\timport { LinkList } from '@repro/ui';\n</script>\n\n\
             <LinkList keys={['a']} href={(key) => key.toUpperCase()} />\n\
             <LinkList keys={['a']} href={(key) => key.toFixed()} />\n",
        ),
        (
            "apps/web/src/routes/Page.svelte",
            "<script lang=\"ts\">\n\timport Wrapper from '../LinkList.svelte';\n</script>\n\n<Wrapper />\n",
        ),
    ]);
    let (diagnostics, completed) = check(dir.path(), &["--external-components"]);
    assert_eq!(
        diagnostics,
        vec![("src/LinkList.svelte".to_string(), 5, 42, "2551".to_string())]
    );
    assert_eq!(
        completed,
        "COMPLETED 2 FILES 1 ERRORS 0 WARNINGS 1 FILES_WITH_PROBLEMS"
    );
}
