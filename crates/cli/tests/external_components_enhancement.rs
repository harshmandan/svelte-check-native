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
//! `--tsgo` reports nothing for files outside the workspace, `.ts` files
//! included, so an error inside the other package's component stays
//! unreported here too.

#![cfg(unix)]
#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::fs;
use std::path::Path;
use std::process::Command;

const SVELTE_TYPES: &str = "\
/// <reference path=\"./ambient.d.ts\" />
export type Component<Props = any, Exports = any, Bindings = any> =
    (internals: unknown, props: Props) => Exports;
export interface ComponentConstructorOptions<Props = Record<string, any>> {
    target: any;
    props?: Props;
}
export declare class SvelteComponent<Props = any, Events = any, Slots = any> {}
export type Snippet<Parameters extends unknown[] = []> = (...args: Parameters) => unknown;
";

/// svelte's own wildcard: every `.svelte` import nothing else types.
const AMBIENT_TYPES: &str = "\
declare module '*.svelte' {
    const component: any;
    export default component;
}
";

const ELEMENT_TYPES: &str = "\
export interface HTMLAttributes<T> { [name: string]: any; }
export interface SvelteHTMLElements { [name: string]: HTMLAttributes<any>; }
";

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
/// workspace that gets checked. `extra` adds or replaces files.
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
        (
            "apps/web/node_modules/svelte/package.json",
            r#"{ "name": "svelte", "version": "5.55.0", "types": "./index.d.ts",
                 "exports": { ".": { "types": "./index.d.ts" },
                              "./elements": { "types": "./elements.d.ts" } } }"#,
        ),
        ("apps/web/node_modules/svelte/index.d.ts", SVELTE_TYPES),
        ("apps/web/node_modules/svelte/elements.d.ts", ELEMENT_TYPES),
        ("apps/web/node_modules/svelte/ambient.d.ts", AMBIENT_TYPES),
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
    let (diagnostics, completed) = check(dir.path(), &[]);
    // Only the deliberate mistake: `key` is a `string`. The error inside
    // LinkList.svelte is outside the workspace and is not reported.
    assert_eq!(diagnostics, vec![at(9, 42, "2551")]);
    assert_eq!(completed, "COMPLETED 1 FILES 1 ERRORS 0 WARNINGS 1 FILES_WITH_PROBLEMS");
}

#[test]
fn disable_enhance_keeps_the_tsgo_output() {
    let dir = monorepo(&[]);
    let (diagnostics, _) = check(dir.path(), &["--disable-enhance"]);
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
    let (diagnostics, _) = check(dir.path(), &[]);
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
    let (diagnostics, _) = check(dir.path(), &[]);
    assert_eq!(diagnostics, vec![at(1, 22, "2307"), at(4, 30, "7006")]);
}
