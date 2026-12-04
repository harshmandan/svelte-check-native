#!/usr/bin/env node
// Prototype probe: type-check a Svelte project with TypeScript 7.1's
// content mappers, using a mapper binary that speaks the content-mapper
// protocol (ours: `svelte-check-native --content-mapper`; upstream's:
// `@sveltejs/ts-content-mapper`).
//
// Writes a tsconfig beside the project's own that extends it and adds the
// mapper, runs `tsc -p <it> --runExternalCode`, and reports wall time and
// diagnostic counts. The generated files are removed on exit.
//
//   node scripts/content-mapper-probe.mjs --target <dir> [--tsconfig tsconfig.json]
//     [--mapper <binary> | --mapper-package <dir>] [--shims a.d.ts:b.d.ts]
//     [--tsc <path>] [--runs N] [--out <file>]

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const args = process.argv.slice(2);
const opt = (name, fallback) => {
    const i = args.indexOf(`--${name}`);
    return i >= 0 ? args[i + 1] : fallback;
};

const target = path.resolve(opt('target', '.'));
const tsconfig = opt('tsconfig', 'tsconfig.json');
const tsc = path.resolve(opt('tsc', path.join(repo, 'node_modules/@typescript/native/bin/tsc')));
const runs = Number(opt('runs', '1'));
const out = opt('out');

let mapperPackage = opt('mapper-package');
let scratch;
if (!mapperPackage) {
    const bin = path.resolve(opt('mapper', path.join(repo, 'target/release/svelte-check-native')));
    scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'svn-mapper-'));
    mapperPackage = path.join(scratch, 'mapper');
    fs.mkdirSync(mapperPackage);
    fs.writeFileSync(
        path.join(mapperPackage, 'package.json'),
        JSON.stringify({
            name: 'svelte-check-native-mapper',
            version: '0.0.0',
            typescript: { contentMapper: { exec: [bin, '--content-mapper'], extensions: ['.svelte'] } }
        })
    );
}

const generated = path.join(target, 'tsconfig.svn-mapper.json');
fs.writeFileSync(
    generated,
    JSON.stringify({
        extends: `./${tsconfig}`,
        // TS 7.1 compares a mapped file's module format with its declaration
        // output's (TS18125), even under noEmit. An outDir outside the
        // package (`type: module`) reads as CommonJS and fails every file.
        compilerOptions: { outDir: './node_modules/.cache/svn-mapper-out' },
        contentMappers: [{ package: path.resolve(mapperPackage) }]
    })
);
const cleanup = () => {
    fs.rmSync(generated, { force: true });
    if (scratch) fs.rmSync(scratch, { recursive: true, force: true });
};
process.on('exit', cleanup);
process.on('SIGINT', () => process.exit(130));

const env = { ...process.env };
if (opt('shims')) env.SVN_MAPPER_SHIMS = opt('shims');

const times = [];
let stdout = '';
for (let i = 0; i < runs; i++) {
    const start = process.hrtime.bigint();
    const r = spawnSync(
        tsc,
        ['-p', generated, '--runExternalCode', '--pretty', 'false', '--noErrorTruncation'],
        { cwd: target, env, encoding: 'utf8', maxBuffer: 1 << 30 }
    );
    times.push(Number(process.hrtime.bigint() - start) / 1e9);
    stdout = r.stdout + r.stderr;
}

// `file(line,col): error TSxxxx: message`, with continuation lines indented.
const diags = [...stdout.matchAll(/^(.+?)\((\d+),(\d+)\): (error|warning) (TS\d+|\w+): (.*)$/gm)].map(
    (m) => ({ file: m[1], line: +m[2], col: +m[3], code: m[5], message: m[6] })
);
const unmapped = (stdout.match(/has no corresponding location in the original file/g) || []).length;
const byExt = {};
for (const d of diags) {
    const ext = d.file.endsWith('.svelte') ? '.svelte' : path.extname(d.file) || '(none)';
    byExt[ext] = (byExt[ext] || 0) + 1;
}
const byCode = {};
for (const d of diags) byCode[d.code] = (byCode[d.code] || 0) + 1;

console.log(
    JSON.stringify(
        {
            target: path.relative(repo, target),
            times: times.map((t) => +t.toFixed(2)),
            diagnostics: diags.length,
            files: new Set(diags.map((d) => d.file)).size,
            unmapped,
            byExt,
            byCode
        },
        null,
        1
    )
);
if (out) fs.writeFileSync(out, stdout);
