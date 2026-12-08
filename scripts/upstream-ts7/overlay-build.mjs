#!/usr/bin/env node
// Puts the pinned language-tools build where `npm install` put the
// released packages, so upstream's TypeScript 7 mode can be run as it
// is at the submodule's commit.
//
// Two of the packages npm installs here are not what the submodule is:
// `svelte2tsx` on npm predates emit changes the submodule already has,
// and `@sveltejs/ts-content-mapper@0.1.1` was published without its
// built files. Both are replaced by the build of a language-tools
// checkout at the submodule's commit. They have to sit here, beside
// the pinned `svelte`: a mapper left in its own checkout resolves a
// second copy of Svelte's types, which adds files to every program and
// turns some errors into others.
//
// Usage:
//   (cd scripts/upstream-ts7 && npm install)
//   git clone <language-tools> lt && git -C lt checkout <submodule commit>
//   (cd lt && pnpm install && pnpm -r build)
//   node scripts/upstream-ts7/overlay-build.mjs lt
//
// Then record with `UPSTREAM_CLI=lt/packages/svelte-check/bin/svelte-check`
// and `UPSTREAM_MAPPER=scripts/upstream-ts7/node_modules/@sveltejs/ts-content-mapper`
// (see crates/cli/tests/bug_fixtures_ts7/run.cjs).
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, '../..');
const build = process.argv[2] && path.resolve(process.argv[2]);
if (!build) {
    console.error('usage: overlay-build.mjs <built language-tools checkout>');
    process.exit(2);
}
const head = (dir) => execFileSync('git', ['-C', dir, 'rev-parse', 'HEAD'], { encoding: 'utf8' }).trim();
const [built, pinned] = [head(build), head(path.join(repo, 'language-tools'))];
if (built !== pinned) {
    console.error(`the checkout is at ${built}, the submodule at ${pinned}`);
    process.exit(2);
}
const modules = path.join(here, 'node_modules');
if (!fs.existsSync(path.join(modules, 'svelte2tsx'))) {
    console.error('run `npm install` in scripts/upstream-ts7 first');
    process.exit(2);
}

// svelte2tsx: the files its package.json publishes.
const s2t = path.join(build, 'packages/svelte2tsx');
const published = JSON.parse(fs.readFileSync(path.join(s2t, 'package.json'), 'utf8')).files;
for (const name of published) {
    const from = path.join(s2t, name);
    if (!fs.existsSync(from)) {
        console.error(`${from} is missing: build the checkout first`);
        process.exit(2);
    }
    fs.cpSync(from, path.join(modules, 'svelte2tsx', name), { recursive: true });
}

// The content mapper: its built files and its own package.json, which
// declares what the build relies on (`dynamicConfig`).
const mapper = path.join(build, 'packages/typescript-content-mapper');
const target = path.join(modules, '@sveltejs/ts-content-mapper');
if (!fs.existsSync(path.join(mapper, 'dist/server.js'))) {
    console.error(`${mapper}/dist is missing: build the checkout first`);
    process.exit(2);
}
fs.rmSync(path.join(target, 'dist'), { recursive: true, force: true });
fs.cpSync(path.join(mapper, 'dist'), path.join(target, 'dist'), { recursive: true });
fs.copyFileSync(path.join(mapper, 'package.json'), path.join(target, 'package.json'));
console.log(`svelte2tsx and the content mapper are now the build of ${built.slice(0, 8)}`);
