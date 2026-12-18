// The language server's diagnostic fixtures, run through our binary in
// one of svelte-check's two modes and compared with what upstream
// svelte-check reports for each fixture in the same mode.
//
// `MODE=tsgo` (the default mode): `--tsgo`, the TypeScript 7 compiler
// run on generated files next to TypeScript 6 as `typescript`.
// `MODE=ts7`: TypeScript 7.1 with the content mapper, which `--tsgo`
// selects when the TypeScript 7 beside TypeScript 6 is 7.1. Upstream's `content-mapper.test.ts` runs the TS6 diagnostics
// fixtures plus its own `typescript-go/.../fixtures` this way.
//
// The fixtures' own expectation files are the language server's: it runs
// TypeScript in-process and moves, drops and adds diagnostics svelte-check
// doesn't, so we compare with svelte-check's results instead
// (`UPSTREAM_EXPECT`, one file per fixture, written by the recording mode
// below). Without `UPSTREAM_EXPECT` the language server's files are used,
// for triage. The key is `(file, line, character, code)` on each fixture's
// `input.svelte`, numeric codes only (Svelte's own have string codes).
//
// The fixture roots are copied into one scratch workspace whose
// `node_modules` holds the TypeScripts and Svelte, so the fixtures'
// tsconfig (`"types": ["svelte"]`) and each component's
// `///<reference types="svelte" />` resolve the way they do in upstream's
// installed repository, and no run writes into the submodule. Per
// fixture, a wrapper tsconfig extends the fixture's and includes the
// fixture directory.
//
// Env:
//   SVELTE_CHECK_BIN   absolute path to the binary
//   MODE               `tsgo` or `ts7` (default)
//   FIXTURE_ROOTS      `name=dir` pairs separated by the path delimiter
//   TYPESCRIPT_DIR     a `node_modules/@typescript` holding TypeScript 7.1 as `native`
//   TS6_DIR            (tsgo) a TypeScript 6 package directory, installed as `typescript`
//   SVELTE_DIR         a Svelte 5 package directory
//   SKIPS_DIR          skip files: `{ "fixture", "reason" }` each
//   SHARD_COUNT / SHARD_INDEX  optional sharding

'use strict';

const { execFileSync } = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');

const BIN = process.env.SVELTE_CHECK_BIN;
const ROOTS = (process.env.FIXTURE_ROOTS || '')
    .split(path.delimiter)
    .filter(Boolean)
    .map((pair) => {
        const at = pair.indexOf('=');
        return { name: pair.slice(0, at), dir: pair.slice(at + 1) };
    });
const TYPESCRIPT_DIR = process.env.TYPESCRIPT_DIR;
const SVELTE_DIR = process.env.SVELTE_DIR;
const MODE = process.env.MODE || 'ts7';
const TS6_DIR = process.env.TS6_DIR;
if (!BIN || !ROOTS.length || !TYPESCRIPT_DIR || !SVELTE_DIR) {
    throw new Error('run.cjs: SVELTE_CHECK_BIN, FIXTURE_ROOTS, TYPESCRIPT_DIR, SVELTE_DIR required');
}
if (MODE !== 'ts7' && MODE !== 'tsgo') throw new Error(`run.cjs: unknown MODE ${MODE}`);
if (MODE === 'tsgo' && !TS6_DIR) throw new Error('run.cjs: MODE=tsgo needs TS6_DIR');
// Recording: run upstream's svelte-check (`UPSTREAM_CLI`, its
// `bin/svelte-check`) instead of our binary, in TS7 mode with its content
// mapper (`UPSTREAM_MAPPER`, a package dir whose dependencies resolve on
// their own), and write each fixture's diagnostics to
// `<UPSTREAM_OUT>/<fixture>.json` instead of comparing.
const UPSTREAM_CLI = process.env.UPSTREAM_CLI;
const UPSTREAM_MAPPER = process.env.UPSTREAM_MAPPER;
const UPSTREAM_OUT = process.env.UPSTREAM_OUT;
// Compare against upstream svelte-check's own results (written by the
// mode above; `upstream/` beside this runner holds them for the pinned
// submodule) instead of the language server's expectation files.
const UPSTREAM_EXPECT = process.env.UPSTREAM_EXPECT;
const SUGGESTIONS = !UPSTREAM_CLI && !UPSTREAM_EXPECT;
const SHARD_COUNT = Number(process.env.SHARD_COUNT || 1);
const SHARD_INDEX = Number(process.env.SHARD_INDEX || 0);
const CHILD_ENV = { ...process.env, CLAUDECODE: '', GEMINI_CLI: '', CODEX_CI: '' };
// A pinned compiler keeps the generated-source mode (`MODE=tsgo`, see the
// Rust harness); the TypeScript 7 mode picks its own.
if (MODE === 'ts7') delete CHILD_ENV.TSGO_BIN;

// Upstream's fixture tsconfig excludes these, and its content-mapper
// harness doesn't run them. svelte-check `--tsgo` takes a project's files
// from its tsconfig like ours, so in that mode every fixture is compared.
const UPSTREAM_EXCLUDED = new Set(
    MODE === 'ts7'
        ? [
              'fixtures/accessors-customElement-configs',
              'fixtures/svelte-native',
              'fixtures/node16',
              'fixtures/project-reference'
          ]
        : []
);

const SKIPS_DIR = process.env.SKIPS_DIR;
const SKIPS = Object.create(null);
if (SKIPS_DIR && fs.existsSync(SKIPS_DIR)) {
    for (const file of fs.readdirSync(SKIPS_DIR)) {
        if (!file.endsWith('.json')) continue;
        const data = JSON.parse(fs.readFileSync(path.join(SKIPS_DIR, file), 'utf-8'));
        if (typeof data.fixture !== 'string' || typeof data.reason !== 'string') {
            throw new Error(`skips/${file}: needs "fixture" and "reason"`);
        }
        SKIPS[data.fixture] = data.reason;
    }
}

function expectationFile(dir) {
    const mapper = path.join(dir, 'expected_tsgo_content_mapper.json');
    if (fs.existsSync(mapper)) return mapper;
    for (const name of [
        'expected_tsgo_svelte_5.json',
        'expected_svelte_5.json',
        'expected_tsgo.json',
        'expectedv2.json'
    ]) {
        const file = path.join(dir, name);
        if (fs.existsSync(file)) return file;
    }
    return null;
}

const key = (d) => `${d.file}:${d.line}:${d.character} [${d.code}]`;

function multiset(list) {
    const map = new Map();
    for (const d of list) map.set(key(d), (map.get(key(d)) ?? 0) + 1);
    return map;
}

function diff(expected, actual) {
    const missing = [];
    const extra = [];
    for (const k of new Set([...expected.keys(), ...actual.keys()])) {
        const e = expected.get(k) ?? 0;
        const a = actual.get(k) ?? 0;
        if (a < e) missing.push(`${k} (×${e - a})`);
        else if (a > e) extra.push(`${k} (×${a - e})`);
    }
    return { missing: missing.sort(), extra: extra.sort() };
}

const WS = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'svn-ls-ts7-')));
fs.mkdirSync(path.join(WS, 'node_modules'));
fs.symlinkSync(TYPESCRIPT_DIR, path.join(WS, 'node_modules', '@typescript'));
fs.symlinkSync(SVELTE_DIR, path.join(WS, 'node_modules', 'svelte'));
if (MODE === 'tsgo') fs.symlinkSync(TS6_DIR, path.join(WS, 'node_modules', 'typescript'));
if (UPSTREAM_MAPPER) {
    fs.mkdirSync(path.join(WS, 'node_modules', '@sveltejs'));
    fs.symlinkSync(UPSTREAM_MAPPER, path.join(WS, 'node_modules', '@sveltejs', 'ts-content-mapper'));
}
for (const root of ROOTS) {
    const copy = path.join(WS, 'fixtures', root.name);
    fs.cpSync(root.dir, copy, {
        recursive: true,
        // Caches earlier runs left beside the fixtures.
        filter: (src) => !/[\\/](\.svelte-check|\.cache)$/.test(src)
    });
    root.dir = copy;
}
process.on('exit', () => fs.rmSync(WS, { recursive: true, force: true }));

function fixtureTsconfig(dir, root) {
    let current = dir;
    while (current.startsWith(root.dir)) {
        const candidate = path.join(current, 'tsconfig.json');
        if (fs.existsSync(candidate)) return candidate;
        current = path.dirname(current);
    }
    return path.join(root.dir, 'tsconfig.json');
}

function runBinary(dir, root) {
    const ws = WS;
    const tsconfig = path.join(ws, 'tsconfig.json');
    fs.writeFileSync(
        tsconfig,
        JSON.stringify(
            MODE === 'ts7'
                ? {
                      extends: fixtureTsconfig(dir, root),
                      include: [path.join(dir, '**/*')],
                      // Declared here so the package resolves from this workspace,
                      // as it does next to the fixtures in upstream's installed repo.
                      contentMappers: [{ package: '@sveltejs/ts-content-mapper', extensions: ['.svelte'] }]
                  }
                : {
                      extends: fixtureTsconfig(dir, root),
                      // Relative, as in a real project: svelte-check --tsgo
                      // rebases an absolute include pattern under its
                      // generated directory and then matches nothing.
                      include: [path.relative(ws, path.join(dir, '**/*'))],
                      // The fixtures declare the content mapper for TS7 mode;
                      // `--tsgo` runs TypeScript 7 without `--runExternalCode`,
                      // which rejects a config that names one.
                      contentMappers: []
                  }
        )
    );
    let stdout = '';
    let crash = null;
    try {
        stdout = execFileSync(
            UPSTREAM_CLI ? 'node' : BIN,
            [
                ...(UPSTREAM_CLI ? [UPSTREAM_CLI] : []),
                '--workspace', ws,
                '--tsconfig', tsconfig,
                '--tsgo',
                '--output', 'machine-verbose',
                ...(SUGGESTIONS ? ['--include-suggestions'] : [])
            ],
            { encoding: 'utf-8', timeout: 60_000, env: CHILD_ENV, maxBuffer: 64 * 1024 * 1024 }
        );
    } catch (err) {
        stdout = err.stdout || '';
        if (!stdout) crash = `status=${err.status} ${String(err.stderr || err.message).slice(0, 400)}`;
    }
    const diagnostics = [];
    let failure = null;
    for (const line of stdout.split('\n')) {
        if (/^\d+ FAILURE /.test(line)) failure = line.replace(/^\d+ FAILURE /, '');
        const at = line.indexOf('{');
        if (at < 0) continue;
        let entry;
        try {
            entry = JSON.parse(line.slice(at));
        } catch {
            continue;
        }
        if (!['ERROR', 'WARNING', 'HINT'].includes(entry.type)) continue;
        const fname = String(entry.filename || '').replace(/\\/g, '/');
        if (path.basename(fname) !== 'input.svelte' || !fname.endsWith(
            path.relative(ws, path.join(dir, 'input.svelte')).replace(/\\/g, '/')
        )) continue;
        if (typeof entry.code !== 'number') continue;
        diagnostics.push({
            file: 'input.svelte',
            line: entry.start?.line ?? -1,
            character: entry.start?.character ?? -1,
            code: entry.code
        });
    }
    return { diagnostics, crash: crash || failure };
}

const fixtures = [];
function collect(root, dir, name) {
    if (fs.existsSync(path.join(dir, 'input.svelte'))) {
        fixtures.push({ root, dir, name });
        return;
    }
    for (const entry of fs.readdirSync(dir).sort()) {
        const sub = path.join(dir, entry);
        if (fs.statSync(sub).isDirectory()) collect(root, sub, `${name}/${entry}`);
    }
}
for (const root of ROOTS) collect(root, root.dir, root.name);

let passed = 0;
let failed = 0;
let skipped = 0;
const stale = [];
const lines = [];
fixtures.forEach((fixture, index) => {
    if (index % SHARD_COUNT !== SHARD_INDEX) return;
    const { name, dir, root } = fixture;
    if (UPSTREAM_EXCLUDED.has(name)) {
        skipped++;
        return;
    }
    const file = UPSTREAM_EXPECT
        ? path.join(UPSTREAM_EXPECT, name.replace(/[\/]/g, '__') + '.json')
        : expectationFile(dir);
    if (!file || !fs.existsSync(file)) {
        skipped++;
        lines.push(`  SKIP: ${name} — no expectation`);
        return;
    }
    const expected = UPSTREAM_EXPECT
        ? JSON.parse(fs.readFileSync(file, 'utf-8')).diagnostics
        : JSON.parse(fs.readFileSync(file, 'utf-8')).map((d) => ({
              file: 'input.svelte',
              line: d.range?.start?.line ?? -1,
              character: d.range?.start?.character ?? -1,
              code: d.code
          }));
    const { diagnostics, crash } = runBinary(dir, root);
    if (UPSTREAM_OUT) {
        const out = path.join(UPSTREAM_OUT, name.replace(/[\/]/g, '__') + '.json');
        fs.writeFileSync(out, JSON.stringify({ crash, diagnostics }, null, 1));
        lines.push(`  WROTE: ${name}`);
        return;
    }
    const { missing, extra } = crash
        ? { missing: ['(run failed)'], extra: [crash] }
        : diff(multiset(expected), multiset(diagnostics));
    const clean = !missing.length && !extra.length;
    if (name in SKIPS) {
        skipped++;
        if (clean) stale.push(name);
        lines.push(`  SKIP: ${name} — ${SKIPS[name]}`);
        return;
    }
    if (clean) {
        passed++;
        lines.push(`  PASS: ${name}`);
        return;
    }
    failed++;
    lines.push(`  FAIL: ${name} (${path.basename(file)})`);
    if (missing.length) lines.push(`    missing: ${missing.join(', ')}`);
    if (extra.length) lines.push(`    extra: ${extra.join(', ')}`);
});
console.log(lines.join('\n'));
for (const name of stale) console.log(`  STALE: ${name}`);
console.log(`${passed} passed, ${failed} failed, ${skipped} skipped, ${stale.length} stale`);
process.exit(failed || stale.length ? 1 : 0);
