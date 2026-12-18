#!/usr/bin/env node
// diff-mapper.mjs — compare what svelte-check's content mapper and ours
// hand TypeScript 7.1 for the same components.
//
// Both are started as TypeScript starts them (a JSON-RPC server on
// stdio) and asked to transform every `.svelte` file of the samples:
// language-tools' svelte2tsx samples and our fixtures/bugs. The inputs
// are copied into a scratch workspace that resolves `svelte`,
// `typescript` and the mapper from scripts/upstream-ts7, so upstream's
// mapper loads the versions that rig pins.
//
// What is compared is where each declaration lives, which is what
// TypeScript's declaration output and "used before defined" rules see:
// the type aliases and interfaces at module level (name and text), and
// the annotation of the component's default export. The emitted text as
// a whole differs by design (our helper names, our layout).
//
//   node scripts/diff-mapper.mjs                 # every sample, summary
//   node scripts/diff-mapper.mjs <name-part>     # samples whose name has it, with details
//   ISOLATED=1 node scripts/diff-mapper.mjs      # the projects set `isolatedDeclarations`
//   OUT=<dir> node scripts/diff-mapper.mjs ...   # keep both sides' text under <dir>
//
// Needs a build of the binary (SVELTE_CHECK_BIN, else the newer of
// target/release and target/debug) and `(cd scripts/upstream-ts7 && npm install)`.

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawn } from 'node:child_process';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const RIG = path.join(ROOT, 'scripts/upstream-ts7');
const SAMPLES = path.join(ROOT, 'language-tools/packages/svelte2tsx/test/svelte2tsx/samples');
const BUGS = path.join(ROOT, 'fixtures/bugs');
const ALLOW = path.join(ROOT, 'scripts/diff-mapper-allow.json');
const filters = process.argv.slice(2);
const isolated = !!process.env.ISOLATED;

const bin =
    process.env.SVELTE_CHECK_BIN ??
    ['release', 'debug']
        .map((profile) => path.join(ROOT, 'target', profile, 'svelte-check-native'))
        .filter((candidate) => fs.existsSync(candidate))
        // The one built last.
        .sort((a, b) => fs.statSync(b).mtimeMs - fs.statSync(a).mtimeMs)[0];
if (!bin) {
    console.error('no svelte-check-native binary: build it, or set SVELTE_CHECK_BIN');
    process.exit(2);
}
const mapperPackage = path.join(RIG, 'node_modules/@sveltejs/ts-content-mapper');
if (!fs.existsSync(mapperPackage)) {
    console.error('missing pinned deps: run `(cd scripts/upstream-ts7 && npm install)`');
    process.exit(2);
}
const ts = createRequire(path.join(ROOT, 'package.json'))('typescript');

function svelteFiles(dir, base = dir, out = []) {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        if (entry.name === 'node_modules' || entry.name.startsWith('.')) continue;
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) svelteFiles(full, base, out);
        else if (entry.name.endsWith('.svelte')) out.push(path.relative(base, full));
    }
    return out.sort();
}

// The scratch workspace: one directory per sample.
const workspace = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'svn-diff-mapper-')));
process.on('exit', () => fs.rmSync(workspace, { recursive: true, force: true }));
fs.symlinkSync(path.join(RIG, 'node_modules'), path.join(workspace, 'node_modules'));
fs.writeFileSync(path.join(workspace, 'package.json'), '{"type":"module"}\n');
const tsconfig = path.join(workspace, 'tsconfig.json');
fs.writeFileSync(
    tsconfig,
    JSON.stringify({
        compilerOptions: { strict: true, noEmit: true, isolatedDeclarations: isolated },
        include: ['**/*'],
    })
);
const files = [];
for (const [corpus, dir] of [
    ['svelte2tsx', SAMPLES],
    ['bugs', BUGS],
]) {
    for (const name of fs.readdirSync(dir).sort()) {
        const sample = path.join(dir, name);
        if (!fs.statSync(sample).isDirectory()) continue;
        if (filters.length && !filters.some((part) => `${corpus}/${name}`.includes(part))) continue;
        for (const relative of svelteFiles(sample)) {
            const target = path.join(workspace, corpus, name, relative);
            fs.mkdirSync(path.dirname(target), { recursive: true });
            fs.copyFileSync(path.join(sample, relative), target);
            files.push({ id: `${corpus}/${name}/${relative}`, fileName: target });
        }
    }
}

// A content mapper process, spoken to as TypeScript does.
function startMapper(command, args, env) {
    const child = spawn(command, args, {
        cwd: workspace,
        env: { ...process.env, ...env },
        stdio: ['pipe', 'pipe', 'ignore'],
    });
    let buffer = Buffer.alloc(0);
    const waiting = new Map();
    child.stdout.on('data', (chunk) => {
        buffer = Buffer.concat([buffer, chunk]);
        for (;;) {
            const headerEnd = buffer.indexOf('\r\n\r\n');
            if (headerEnd === -1) return;
            const length = Number(/content-length:\s*(\d+)/i.exec(buffer.subarray(0, headerEnd))?.[1]);
            if (buffer.length < headerEnd + 4 + length) return;
            const message = JSON.parse(buffer.subarray(headerEnd + 4, headerEnd + 4 + length));
            buffer = buffer.subarray(headerEnd + 4 + length);
            waiting.get(message.id)?.(message);
            waiting.delete(message.id);
        }
    });
    let nextId = 1;
    const request = (method, params) =>
        new Promise((resolve) => {
            const id = nextId++;
            waiting.set(id, resolve);
            const body = Buffer.from(JSON.stringify({ jsonrpc: '2.0', id, method, params }));
            child.stdin.write(`Content-Length: ${body.length}\r\n\r\n`);
            child.stdin.write(body);
        });
    child.on('exit', () => {
        for (const resolve of waiting.values()) resolve({ error: { message: 'mapper exited' } });
        waiting.clear();
    });
    return { request, stop: () => child.stdin.end() };
}

async function transformAll(mapper) {
    await mapper.request('initialize', {});
    await mapper.request('openProject', {
        configFileName: tsconfig,
        projectHandle: 'p1',
        compilerOptions: { isolatedDeclarations: isolated },
    });
    const results = new Map();
    // A few at a time: upstream's mapper loads a compiler per request.
    for (let at = 0; at < files.length; at += 16) {
        await Promise.all(
            files.slice(at, at + 16).map(async ({ id, fileName }) => {
                const content = fs.readFileSync(fileName, 'utf8');
                const reply = await mapper.request('transform', {
                    fileName,
                    content,
                    projectHandle: 'p1',
                });
                results.set(id, reply.error ? { error: reply.error.message } : reply.result);
            })
        );
    }
    mapper.stop();
    return results;
}

const typescriptPackage = path.join(RIG, 'node_modules/@typescript/native');
const [upstream, ours] = await Promise.all([
    transformAll(
        startMapper('node', [path.join(mapperPackage, 'dist/server.js')], {
            SVELTE_CONTENT_MAPPER_TYPESCRIPT: fs.existsSync(typescriptPackage)
                ? typescriptPackage
                : path.join(ROOT, 'node_modules/@typescript/native'),
            SVELTE_TS_CONTENT_MAPPER_EMIT_ON_TEMPLATE_ERROR: 'false',
        })
    ),
    transformAll(
        startMapper(bin, ['--content-mapper'], {
            SVN_MAPPER_ROOT: workspace,
            SVN_MAPPER_SVELTE_MAJOR: '5',
        })
    ),
]);

// Names both sides spell differently for the same thing.
function normalise(text) {
    return text
        .replace(/__sveltets_2_IsomorphicComponent\b/g, 'IsomorphicComponent')
        .replace(/__SvnIsomorphicComponent\b/g, 'IsomorphicComponent')
        .replace(/\$\$render_[0-9a-f]+/g, '$$$$render')
        .replace(/\s+/g, ' ')
        .replace(/ ?([{}<>()\[\],;:=|&?]) ?/g, '$1')
        .replace(/;+$/, '')
        .trim();
}

/** The module-level type declarations and the default export's annotation. */
function shape(result) {
    if (!result) return ['<no answer>'];
    // Both fail the transform; each words its failure its own way.
    if (result.error) return ['<error>'];
    if (result.diagnostics?.length) return ['<fallback: script only>'];
    const source = ts.createSourceFile(
        'virtual' + (result.extension ?? '.ts'),
        result.text ?? '',
        ts.ScriptTarget.Latest,
        true,
        result.extension === '.js' ? ts.ScriptKind.JS : ts.ScriptKind.TS
    );
    const exported = new Set();
    for (const statement of source.statements) {
        if (ts.isExportAssignment(statement) && ts.isIdentifier(statement.expression)) {
            exported.add(statement.expression.text);
        }
    }
    const lines = [];
    for (const statement of source.statements) {
        if (ts.isTypeAliasDeclaration(statement) || ts.isInterfaceDeclaration(statement)) {
            const name = statement.name.text;
            // The export's own type alias and the generic component's
            // interface are part of the export, compared below.
            if (exported.has(name) || name === '$$IsomorphicComponent') continue;
            if (name === '__svn_component_default') continue;
            lines.push(`module type ${normalise(statement.getText(source))}`);
        } else if (ts.isVariableStatement(statement)) {
            for (const declaration of statement.declarationList.declarations) {
                if (!ts.isIdentifier(declaration.name) || !exported.has(declaration.name.text)) {
                    continue;
                }
                // Ours carries the generic component's interface in a
                // cast, with the events marker `$on` is narrowed by.
                const cast =
                    !declaration.type &&
                    declaration.initializer &&
                    ts.isAsExpression(declaration.initializer) &&
                    /^\$\$IsomorphicComponent\b/.test(declaration.initializer.type.getText(source));
                // Comments (svelte2tsx copies a prop's doc comment and
                // fences the bindings off) and our events marker are
                // not part of the type compared.
                const written = (node) =>
                    normalise(
                        node
                            .getText(source)
                            .replace(/\/\*[\s\S]*?\*\//g, '')
                            .replace(/\s*&\s*\{\s*readonly __svn_events:[\s\S]*\}\s*$/, '')
                    );
                const annotation = cast
                    ? '$$IsomorphicComponent'
                    : declaration.type
                      ? written(declaration.type)
                      : '<no>';
                lines.push(`export annotated ${annotation}`);
            }
        }
    }
    return lines.sort();
}

const allow = fs.existsSync(ALLOW) ? JSON.parse(fs.readFileSync(ALLOW, 'utf8')).entries : [];
const allowed = new Map(allow.map((entry) => [entry.file, entry]));
const used = new Set();
const out = process.env.OUT && path.resolve(process.env.OUT);
let same = 0;
const different = [];
for (const { id } of files) {
    const [theirs, mine] = [upstream.get(id), ours.get(id)];
    if (out) {
        for (const [side, result] of [
            ['upstream', theirs],
            ['ours', mine],
        ]) {
            const target = path.join(out, side, id + (result?.extension ?? '.txt'));
            fs.mkdirSync(path.dirname(target), { recursive: true });
            fs.writeFileSync(target, result?.text ?? JSON.stringify(result));
        }
    }
    const [a, b] = [shape(theirs), shape(mine)];
    if (a.join('\n') === b.join('\n')) {
        same++;
        continue;
    }
    if (allowed.has(id)) {
        used.add(id);
        continue;
    }
    different.push({
        id,
        onlyUpstream: a.filter((line) => !b.includes(line)),
        onlyOurs: b.filter((line) => !a.includes(line)),
    });
}
for (const { id, onlyUpstream, onlyOurs } of different.slice(0, filters.length ? Infinity : 400)) {
    console.log(`DIFF ${id}`);
    for (const line of onlyUpstream) console.log(`   upstream: ${line.slice(0, filters.length ? 2000 : 220)}`);
    for (const line of onlyOurs) console.log(`   ours:     ${line.slice(0, filters.length ? 2000 : 220)}`);
}
const stale = filters.length ? [] : allow.filter((entry) => !used.has(entry.file));
for (const entry of stale) console.log(`STALE allow entry (no longer differs): ${entry.file}`);
console.log(
    `${files.length} components: ${same} same, ${different.length} different, ${used.size} known differences`
);
process.exit(different.length || stale.length ? 1 : 0);
