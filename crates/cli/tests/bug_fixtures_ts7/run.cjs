// Runs the bug fixtures (`fixtures/bugs`) through svelte-check's
// TypeScript 7.1 mode (`--tsgo` with TypeScript 7.1) and compares what our binary
// reports for each with what upstream svelte-check reported for it,
// recorded in `upstream/<fixture>.json`.
//
// Each fixture is its own project. The fixtures are copied into a
// scratch workspace (nothing is written into the repository), every
// `tsconfig.json` there gets `noEmit` and a `contentMappers` entry, as
// a project using the mode would declare it, and the workspace's
// `node_modules` links the repository's TypeScript 7.1 and the packages
// pinned in `scripts/upstream-ts7` (Svelte, and what the fixtures'
// Svelte and Vite configs import).
//
// Compared per fixture: the number of files checked, and the multiset
// of `TYPE file:line:character [code]` over errors and warnings. A
// `FAILURE` line (the mode refusing the project) is one entry.
//
// Environment:
//   SVELTE_CHECK_BIN   our binary
//   BUGS_DIR           fixtures/bugs
//   TYPESCRIPT_DIR     node_modules/@typescript holding TypeScript 7.1
//   MODULES_DIR        scripts/upstream-ts7/node_modules
//   EXPECT_DIR         recorded upstream results
//   SKIPS_DIR          decided differences, one JSON each:
//                      { "fixture": "<name>", "reason": "<why>" }
//   SHARD_COUNT / SHARD_INDEX   optional sharding
//   ONLY               optional regular expression on fixture names
//   EXTRA_COMPILER_OPTIONS   optional JSON of compiler options set in every
//                      fixture's tsconfig, to survey both sides under an
//                      option the fixtures don't set (`{"declaration":true}`),
//                      with EXPECT_DIR pointing at results recorded the same way
//                      (`upstream-declaration/`, `upstream-isolated-declarations/`;
//                      the harness lists the options of each)
//   NAME_FILES         give our binary the root directory as the files to
//                      report on: every file, but named, which checks through TypeScript's API
//                      instead of its command line: the results must be the
//                      same
//   KEEP_WORKSPACE     leave the scratch workspace behind and print its path,
//                      to run either side on a fixture by hand
//
// A skipped fixture is still run: one that matches again fails the run
// as stale, so the skip list can only shrink.
//
// A fixture with no recorded result is listed as unrecorded and does not
// fail the run: recording needs a built language-tools checkout, which a
// new fixture should not have to wait for.
//
// Recording (after a submodule bump, or a new fixture): pin
// `svelte-check` and `@sveltejs/ts-content-mapper` in
// `scripts/upstream-ts7/package.json` to the releases the submodule is
// at and `npm install` there, then set `UPSTREAM_CLI` to
// `scripts/upstream-ts7/node_modules/svelte-check/bin/svelte-check`,
// `UPSTREAM_MAPPER` to `…/node_modules/@sveltejs/ts-content-mapper` and
// `UPSTREAM_OUT` to `EXPECT_DIR`. Upstream is then run in place of our
// binary and its results are written, not compared. Upstream's run
// blanks `declare module '*.svelte'` in that Svelte's types, as ours
// does.
'use strict';
const { execFile } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');

const need = (name) => {
    const value = process.env[name];
    if (!value) {
        console.error(`missing ${name}`);
        process.exit(2);
    }
    return value;
};
const BIN = need('SVELTE_CHECK_BIN');
const BUGS = need('BUGS_DIR');
const TYPESCRIPT = need('TYPESCRIPT_DIR');
const MODULES = need('MODULES_DIR');
const EXPECT = need('EXPECT_DIR');
const SKIPS = process.env.SKIPS_DIR;
const SHARD_COUNT = Number(process.env.SHARD_COUNT || 1);
const SHARD_INDEX = Number(process.env.SHARD_INDEX || 0);
const ONLY = process.env.ONLY ? new RegExp(process.env.ONLY) : null;
const UPSTREAM_CLI = process.env.UPSTREAM_CLI;
const UPSTREAM_MAPPER = process.env.UPSTREAM_MAPPER;
const UPSTREAM_OUT = process.env.UPSTREAM_OUT;
const RECORDING = !!UPSTREAM_CLI;
const EXTRA_OPTIONS = JSON.parse(process.env.EXTRA_COMPILER_OPTIONS || '{}');
if (RECORDING && (!UPSTREAM_MAPPER || !UPSTREAM_OUT)) {
    console.error('recording needs UPSTREAM_CLI, UPSTREAM_MAPPER and UPSTREAM_OUT');
    process.exit(2);
}
const TS = require(path.join(MODULES, 'typescript'));

const skips = new Map();
if (SKIPS && fs.existsSync(SKIPS)) {
    for (const file of fs.readdirSync(SKIPS).filter((f) => f.endsWith('.json'))) {
        const skip = JSON.parse(fs.readFileSync(path.join(SKIPS, file), 'utf-8'));
        if (!skip.fixture || !skip.reason) throw new Error(`skips/${file}: needs "fixture" and "reason"`);
        skips.set(skip.fixture, skip.reason);
    }
}

const fixtures = fs
    .readdirSync(BUGS)
    .filter((name) => /^\d/.test(name) && fs.existsSync(path.join(BUGS, name, 'tsconfig.json')))
    .filter((name) => !ONLY || ONLY.test(name))
    .sort()
    .filter((_, index) => index % SHARD_COUNT === SHARD_INDEX);

// A real path: under macOS's /var -> /private/var upstream counts a
// file twice and stops deduplicating a tsconfig's own problems.
const WS = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'svn-bugs-ts7-')));
if (process.env.KEEP_WORKSPACE) console.error(`workspace kept at ${WS}`);
else process.on('exit', () => fs.rmSync(WS, { recursive: true, force: true }));
fs.mkdirSync(path.join(WS, 'node_modules', '@sveltejs'), { recursive: true });
const link = (target, ...at) => fs.symlinkSync(target, path.join(WS, 'node_modules', ...at));
link(TYPESCRIPT, '@typescript');
link(path.join(MODULES, 'svelte'), 'svelte');
link(path.join(MODULES, 'vite'), 'vite');
link(path.join(MODULES, '@sveltejs', 'kit'), '@sveltejs', 'kit');
link(path.join(MODULES, '@sveltejs', 'vite-plugin-svelte'), '@sveltejs', 'vite-plugin-svelte');
if (RECORDING) link(UPSTREAM_MAPPER, '@sveltejs', 'ts-content-mapper');

const generated = (src) => /[\\/](\.svelte-check|\.cache)$/.test(src);
fs.mkdirSync(path.join(WS, 'bugs'));
for (const name of ['_shared', ...fixtures]) {
    const from = path.join(BUGS, name);
    if (fs.existsSync(from)) {
        fs.cpSync(from, path.join(WS, 'bugs', name), { recursive: true, filter: (src) => !generated(src) });
    }
}

const ENV = { ...process.env, CLAUDECODE: '', GEMINI_CLI: '', CODEX_CI: '' };
delete ENV.TSGO_BIN;
delete ENV.SVN_ENGINE;

function run(command, args) {
    return new Promise((resolve) => {
        execFile(command, args, { env: ENV, timeout: 180_000, maxBuffer: 64 << 20 }, (error, stdout, stderr) => {
            resolve({ stdout: stdout || '', stderr: stderr || '' });
        });
    });
}

function parse(stdout, dir) {
    const diagnostics = [];
    let files = null;
    for (const line of stdout.split('\n')) {
        const completed = /COMPLETED (\d+) FILES/.exec(line);
        if (completed) files = Number(completed[1]);
        if (/^\d+ FAILURE /.test(line)) {
            diagnostics.push('FAILURE');
            continue;
        }
        const at = line.indexOf('{');
        if (at < 0) continue;
        let entry;
        try {
            entry = JSON.parse(line.slice(at));
        } catch {
            continue;
        }
        if (entry.type !== 'ERROR' && entry.type !== 'WARNING') continue;
        const file = path.relative(dir, path.resolve(dir, entry.filename)).replace(/\\/g, '/');
        diagnostics.push(`${entry.type} ${file}:${entry.start?.line}:${entry.start?.character} [${entry.code}]`);
    }
    diagnostics.sort();
    return { files, diagnostics };
}

async function check(name) {
    const dir = path.join(WS, 'bugs', name);
    const tsconfig = path.join(dir, 'tsconfig.json');
    const parsed = TS.parseConfigFileTextToJson(tsconfig, fs.readFileSync(tsconfig, 'utf-8'));
    if (parsed.error) return { unreadable: true };
    const config = parsed.config;
    // Upstream runs the compiler without `--noEmit`; with it in the
    // tsconfig, a fixture's `.js` beside its `.ts` (TS5055) does not
    // stop the check on either side.
    config.compilerOptions = { ...(config.compilerOptions || {}), noEmit: true, ...EXTRA_OPTIONS };
    config.contentMappers = [{ package: '@sveltejs/ts-content-mapper', extensions: ['.svelte'] }];
    fs.writeFileSync(tsconfig, JSON.stringify(config, null, 4));
    const args = ['--workspace', dir, '--tsconfig', tsconfig, '--tsgo', '--output', 'machine-verbose'];
    const ran = RECORDING ? await run('node', [UPSTREAM_CLI, ...args]) : await run(BIN, process.env.NAME_FILES ? [...args, path.parse(dir).root] : args);
    const result = parse(ran.stdout, dir);
    // Neither a result nor a refusal: the run itself broke.
    if (result.files === null && !result.diagnostics.includes('FAILURE')) {
        result.crashed = (ran.stderr || ran.stdout).trim().split('\n').slice(-3).join(' | ').slice(0, 300);
    }
    return result;
}

function differences(expected, actual) {
    const out = [];
    if (expected.crashed) out.push(`upstream's run broke: ${expected.crashed}`);
    if (actual.crashed) out.push(`our run broke: ${actual.crashed}`);
    if (expected.files !== actual.files) out.push(`files: upstream ${expected.files}, ours ${actual.files}`);
    const count = (list) => list.reduce((m, k) => m.set(k, (m.get(k) || 0) + 1), new Map());
    const [theirs, ours] = [count(expected.diagnostics), count(actual.diagnostics)];
    for (const key of new Set([...theirs.keys(), ...ours.keys()])) {
        const [x, y] = [theirs.get(key) || 0, ours.get(key) || 0];
        if (y < x) out.push(`missing: ${key}${x - y > 1 ? ` (x${x - y})` : ''}`);
        if (y > x) out.push(`extra:   ${key}${y - x > 1 ? ` (x${y - x})` : ''}`);
    }
    return out;
}

(async () => {
    let passed = 0;
    let failed = 0;
    let skipped = 0;
    const stale = [];
    const unrecorded = [];
    const lines = [];
    let next = 0;
    const worker = async () => {
        while (next < fixtures.length) {
            const name = fixtures[next++];
            const result = await check(name);
            if (result.unreadable) continue;
            if (RECORDING) {
                fs.mkdirSync(UPSTREAM_OUT, { recursive: true });
                fs.writeFileSync(path.join(UPSTREAM_OUT, name + '.json'), JSON.stringify(result, null, 2) + '\n');
                passed++;
                continue;
            }
            const file = path.join(EXPECT, name + '.json');
            if (!fs.existsSync(file)) {
                unrecorded.push(name);
                continue;
            }
            const diff = differences(JSON.parse(fs.readFileSync(file, 'utf-8')), result);
            if (skips.has(name)) {
                if (diff.length === 0) stale.push(name);
                else skipped++;
            } else if (diff.length === 0) {
                passed++;
            } else {
                failed++;
                lines.push(`  FAIL: ${name}\n` + diff.map((d) => `        ${d}`).join('\n'));
            }
        }
    };
    await Promise.all(Array.from({ length: Number(process.env.JOBS || 2) }, worker));
    for (const line of lines.sort()) console.log(line);
    for (const name of stale.sort()) console.log(`  STALE: ${name} (matches upstream again: remove its skip)`);
    for (const name of unrecorded.sort()) console.log(`  UNRECORDED: ${name} (no upstream result yet: see the top of run.cjs)`);
    console.log(`${passed} passed, ${failed} failed, ${skipped} skipped, ${stale.length} stale, ${unrecorded.length} unrecorded`);
    process.exit(failed || stale.length ? 1 : 0);
})();
