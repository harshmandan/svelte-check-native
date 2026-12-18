// Node `--require` shim that runs upstream svelte-check's TypeScript 7.1
// mode tests (`language-tools/packages/svelte-check/test-ts7.js`,
// unmodified) against our binary: every start of upstream's CLI becomes
// a start of svelte-check-native with the same arguments.
//
// Env:
//   SVELTE_CHECK_BIN   absolute path to the svelte-check-native binary
//   TYPESCRIPT_6       a TypeScript 5/6 package directory
//   TYPESCRIPT_7       a TypeScript 7.1 package directory
//
// The test file resolves the packages it links into its workspaces
// (`typescript`, `@typescript/native`, `svelte`,
// `@sveltejs/ts-content-mapper`) from its own location; the harness
// points `NODE_PATH` at installs of ours for that.
//
// svelte-check also looks packages up from where it is installed, which
// in upstream's repository holds TypeScript 6 as `typescript` and
// TypeScript 7.1 as `@typescript/native`. Our equivalent of that place
// is `SVN_PACKAGE_DIR`, so each run gets a directory laid out the same.
// The test moves that `typescript` with a module hook
// (`--require <hook>` before the CLI, which makes
// `require.resolve('typescript/package.json')` return another package or
// throw); the hook's text says which, and the directory follows it.
// Its other hook records whether the `typescript` module was loaded and
// writes the list to a file on exit: we never load it, so the list is
// written empty.
'use strict';

const child_process = require('child_process');
const fs = require('fs');
const os = require('os');
const path = require('path');

const BIN = process.env.SVELTE_CHECK_BIN;
const TYPESCRIPT_6 = process.env.TYPESCRIPT_6;
const TYPESCRIPT_7 = process.env.TYPESCRIPT_7;
if (!BIN || !TYPESCRIPT_6 || !TYPESCRIPT_7) {
    throw new Error('shim.cjs: SVELTE_CHECK_BIN, TYPESCRIPT_6 and TYPESCRIPT_7 are required');
}

const norm = (p) => String(p).replace(/\\/g, '/');
const isCli = (arg) => /\/svelte-check\/dist\/src\/index\.js$/.test(norm(arg));

const scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'svn-upstream-ts7-'));
process.on('exit', () => fs.rmSync(scratch, { recursive: true, force: true }));

// A directory where `typescript` resolves to `typescript` (a package
// directory, or null for none) and `@typescript/native` to TypeScript 7.1.
const ownLocations = new Map();
function ownLocation(typescript) {
    const key = typescript ?? '';
    let dir = ownLocations.get(key);
    if (!dir) {
        dir = fs.mkdtempSync(path.join(scratch, 'own-'));
        fs.mkdirSync(path.join(dir, 'node_modules', '@typescript'), { recursive: true });
        fs.symlinkSync(TYPESCRIPT_7, path.join(dir, 'node_modules', '@typescript', 'native'));
        if (typescript) fs.symlinkSync(typescript, path.join(dir, 'node_modules', 'typescript'));
        ownLocations.set(key, dir);
    }
    return dir;
}

// What the hooks given with `--require` ask for.
function readHooks(nodeArgs) {
    let typescript = TYPESCRIPT_6;
    const markers = [];
    for (let i = 0; i + 1 < nodeArgs.length; i++) {
        if (nodeArgs[i] !== '--require') continue;
        let text = '';
        try {
            text = fs.readFileSync(nodeArgs[i + 1], 'utf-8');
        } catch {}
        const moved = /request === 'typescript\/package\.json'\) return ("(?:[^"\\]|\\.)*");/.exec(text);
        if (moved) typescript = path.dirname(JSON.parse(moved[1]));
        else if (/request === 'typescript\/package\.json'\) throw /.test(text)) typescript = null;
        const marker = /writeFileSync\(("(?:[^"\\]|\\.)*"), JSON\.stringify\(\[\.\.\.loaded\]\)\)/.exec(text);
        if (marker) markers.push(JSON.parse(marker[1]));
    }
    return { typescript, markers };
}

function redirect(args, opts) {
    const at = Array.isArray(args) ? args.findIndex(isCli) : -1;
    if (at === -1) return null;
    const { typescript, markers } = readHooks(args.slice(0, at));
    for (const marker of markers) fs.writeFileSync(marker, '[]');
    const env = { ...((opts && opts.env) || process.env), CLAUDECODE: '', GEMINI_CLI: '', CODEX_CI: '' };
    delete env.TSGO_BIN;
    env.SVN_PACKAGE_DIR = ownLocation(typescript);
    return { args: args.slice(at + 1), opts: { ...opts, env } };
}

const realSpawnSync = child_process.spawnSync;
child_process.spawnSync = function (file, args, opts) {
    const to = redirect(args, opts);
    return to ? realSpawnSync.call(this, BIN, to.args, to.opts) : realSpawnSync.call(this, file, args, opts);
};
const realSpawn = child_process.spawn;
child_process.spawn = function (file, args, opts) {
    const to = redirect(args, opts);
    return to ? realSpawn.call(this, BIN, to.args, to.opts) : realSpawn.call(this, file, args, opts);
};

// Adapt only the upstream test process's cache probes. Keep the checks
// for generated files, incremental state and diagnostics after edits.
const exists = fs.existsSync;
const readDir = fs.readdirSync;
function generatedPath(file) {
    if (typeof file !== 'string' || !norm(file).endsWith('/.svelte-check/svelte')) return file;
    return path.resolve(file, '../../node_modules/.cache/svelte-check-native/svelte');
}
fs.existsSync = function (file) {
    if (typeof file === 'string' && norm(file).endsWith('/node_modules/.svelte-check/manifest.json')) {
        const dir = path.resolve(file, '../../.cache/svelte-check-native/ts7');
        return exists(dir) && readDir(dir).some(name =>
            name.endsWith('.tsbuildinfo') && fs.statSync(path.join(dir, name)).size > 0);
    }
    return exists(generatedPath(file));
};
fs.readdirSync = (file, ...args) => readDir(generatedPath(file), ...args);
