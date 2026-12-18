// Node `--require` shim that redirects upstream svelte-check's
// `execFileSync('node', [dist/src/index.js, ...args])` invocation
// to our svelte-check-native binary.
//
// Loaded via:
//   node --require <path>/shim.cjs <path>/language-tools/.../test-sanity.js
//
// Env:
//   SVELTE_CHECK_BIN — absolute path to the svelte-check-native binary
//   GENERATED_SOURCE_COMPILER — the repository's TypeScript 7 compiler
//
// Why this exists:
// Upstream's test-sanity.js is a black-box subprocess test — it only cares
// what the binary prints to stdout. We intercept the spawn so their test file
// runs byte-for-byte unmodified against our Rust implementation. When they
// update their test, we bump the submodule and pick up the change for free.

'use strict';

const child_process = require('child_process');

const OUR_BIN = process.env.SVELTE_CHECK_BIN;
if (!OUR_BIN) {
    throw new Error(
        'shim.cjs: SVELTE_CHECK_BIN env var must point to the svelte-check-native binary'
    );
}

// Normalize backslashes so the match works on Windows.
const norm = (p) => String(p).replace(/\\/g, '/');

// Upstream calls execFileSync('node', [CLI, ...cliArgs]) where CLI ends in
// `/svelte-check/dist/src/index.js`.
function isUpstreamSvelteCheckCli(candidate) {
    return /\/svelte-check\/dist\/src\/index\.js$/.test(norm(candidate));
}

const realExecFileSync = child_process.execFileSync;
const fs = require('fs');
const path = require('path');

// Upstream's test exercises the generated-source mode, which svelte-check
// keeps for TypeScript 7.0 and for its TypeScript 6 engine; from 7.1 it
// checks through content mappers. For its `--tsgo` cases the test hooks
// module resolution (`--require <hook>` before the CLI) so that upstream
// sees a 7.0 that delegates to the installed compiler. Ours gets the same
// effect from a pinned compiler, which skips the mode switch. The cases
// that install a stand-in compiler inside their workspace are left alone:
// that compiler is a 7.0 and has to be the one that runs.
function cliIndex(args) {
    let i = 0;
    while (args[i] === '--require') i += 2;
    return isUpstreamSvelteCheckCli(args[i]) ? i : -1;
}
function withGeneratedSourceCompiler(cliArgs, opts) {
    const at = cliArgs.indexOf('--workspace');
    const cwd = (opts && opts.cwd) || process.cwd();
    const workspace = at === -1 ? cwd : path.resolve(cwd, cliArgs[at + 1]);
    const ownCompiler = path.join(workspace, 'node_modules', '@typescript', 'native');
    if (fs.existsSync(ownCompiler) || !process.env.GENERATED_SOURCE_COMPILER) return opts;
    return { ...opts, env: { ...opts.env, TSGO_BIN: process.env.GENERATED_SOURCE_COMPILER } };
}

/** Did the caller ask for the child's stderr to be piped back to it? */
function capturesStderr(opts) {
    const stdio = opts && opts.stdio;
    return Array.isArray(stdio) && stdio[2] === 'pipe';
}

// The binary forces `--output machine` when it sees CLAUDECODE / GEMINI_CLI /
// CODEX_CI set to `"1"` in its environment (see crates/cli/src/main.rs).
// Upstream's test-sanity.js requests `--output machine-verbose` and parses
// JSON per line; inheriting those vars from an agentic parent shell would
// make every diagnostic invisible and every test falsely "pass". Blank them
// out when spawning our binary (not delete — the binary only rejects literal
// `"1"`, so `""` is the minimal override).
function blankAgentEnv(opts) {
    const base = (opts && opts.env) || process.env;
    return { ...opts, env: { ...base, CLAUDECODE: '', GEMINI_CLI: '', CODEX_CI: '' } };
}

child_process.execFileSync = function patchedExecFileSync(file, args, opts) {
    if (
        (file === 'node' || file === 'node.exe') &&
        Array.isArray(args) &&
        cliIndex(args) !== -1
    ) {
        const cliArgs = args.slice(cliIndex(args) + 1);
        try {
            return realExecFileSync.call(
                this,
                OUR_BIN,
                cliArgs,
                withGeneratedSourceCompiler(cliArgs, blankAgentEnv(opts))
            );
        } catch (err) {
            // svelte-check exits 1 when diagnostics exist — `err.stdout` is
            // populated and upstream's own catch parses it. Re-throw so that
            // path runs unchanged. A genuine crash (signal/timeout/missing
            // binary) leaves stdout empty; upstream would silently count it
            // as zero diagnostics and `passed++` against a clean expected
            // list. Fail the whole run loudly instead.
            //
            // The exception: a caller that captures stderr is checking HOW
            // the run failed (upstream's crashed-compiler tests), so it can
            // tell a reported failure from a clean run — hand it back. A
            // missing binary or a binary killed by a signal still fails
            // loudly either way.
            const e = /** @type {any} */ (err);
            if (e && e.stdout && e.stdout.length > 0) {
                throw err;
            }
            if (e && typeof e.status === 'number' && capturesStderr(opts)) {
                throw err;
            }
            console.error(
                `shim: native binary crashed with no stdout ` +
                    `(signal=${e?.signal}, status=${e?.status}, msg=${e?.message})`
            );
            process.exit(2);
        }
    }
    return realExecFileSync.call(this, file, args, opts);
};
