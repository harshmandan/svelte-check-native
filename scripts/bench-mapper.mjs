// node scripts/bench-mapper.mjs /path/to/before /path/to/after
// Synthetic, already synced Kit layout. Cold means an empty checker cache.
// Alternate binary order to reduce bias from changing system load.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const bins = process.argv.slice(2).map(file => path.resolve(file));
if (!bins.length) throw new Error('Pass at least one release binary');
const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'bench-mapper-')));
const write = (file, text) => fs.writeFileSync(path.join(dir, file), text);
const count = Number(process.env.COMPONENTS || 500);
const rounds = Number(process.env.ROUNDS || 7);
const vite = process.env.BENCH_VITE === '1';
const env = { ...process.env };
delete env.TSGO_BIN;
delete env.SVN_DISABLE_REPLAY;
try {
    for (const folder of ['src', 'node_modules/@sveltejs/kit', 'node_modules/$app', '.svelte-kit/types']) {
        fs.mkdirSync(path.join(dir, folder), { recursive: true });
    }
    fs.symlinkSync(path.join(root, 'node_modules/@typescript'), path.join(dir, 'node_modules/@typescript'), 'dir');
    fs.cpSync(path.join(root, 'scripts/upstream-ts7/node_modules/svelte'), path.join(dir, 'node_modules/svelte'), { recursive: true });
    write('node_modules/@sveltejs/kit/package.json', '{"name":"@sveltejs/kit","version":"3.5.3"}');
    write('node_modules/$app/tsconfig.json', '{"compilerOptions":{"rootDirs":["../..","../../.svelte-kit/types"]}}');
    write('package.json', '{"type":"module"}');
    write('tsconfig.json', JSON.stringify({
        extends: '$app/tsconfig', include: ['src/**/*'],
        compilerOptions: { strict: true, skipLibCheck: true, module: 'esnext', moduleResolution: 'bundler' },
        contentMappers: [{package: '@sveltejs/ts-content-mapper'}]
    }));
    if (vite) {
        for (const name of ['vite', '@sveltejs/vite-plugin-svelte']) {
            fs.symlinkSync(path.join(root, 'scripts/upstream-ts7/node_modules', name),
                path.join(dir, 'node_modules', name), 'dir');
        }
        write('vite.config.js', `
            import fs from 'node:fs';
            import { svelte } from '@sveltejs/vite-plugin-svelte';
            fs.appendFileSync('vite-loads', '1');
            export default { plugins: [svelte()] };
        `);
    } else {
        write('svelte.config.js', 'export default {};');
    }
    const component = i => '<script lang="ts">let n: number = ' + i + ';</script><p>{n}</p>';
    for (let i = 0; i < count; i++) write('src/C' + i + '.svelte', component(i));
    const results = bins.map(() => ({}));
    let expected;
    for (let r = -1; r < rounds; r++) {
        const order = bins.map((_, i) => i);
        if (r % 2) order.reverse();
        for (const i of order) {
            for (const incremental of [false, true]) {
                fs.rmSync(path.join(dir, 'node_modules/.cache'), { recursive: true, force: true });
                write('src/C0.svelte', component(0));
                for (const scenario of ['cold', 'warm', 'edited']) {
                    if (scenario === 'edited') write('src/C0.svelte', component(count));
                    const start = performance.now();
                    const out = spawnSync(bins[i], ['--output', 'machine', ...(incremental ? ['--incremental'] : [])],
                        { cwd: dir, env, encoding: 'utf8' });
                    const ms = performance.now() - start;
                    const summary = out.stdout?.match(/COMPLETED .+/)?.[0];
                    expected ??= summary;
                    if (vite && !fs.existsSync(path.join(dir, 'vite-loads'))) {
                        throw new Error('Vite did not load the benchmark config');
                    }
                    if (out.status || !summary || summary !== expected || !out.stderr.includes('TypeScript 7.1')) {
                        throw new Error(JSON.stringify(out));
                    }
                    const key = (incremental ? 'incremental ' : '') + scenario;
                    if (r >= 0) (results[i][key] ??= []).push(Math.round(ms));
                }
            }
        }
    }
    console.log({ count, rounds, vite, expected });
    results.forEach((result, i) => {
        console.log(bins[i]);
        for (const [name, samples] of Object.entries(result)) {
            console.log(name, samples.toSorted((a,b) => a-b)[Math.floor(rounds/2)], 'ms', samples.join(','));
        }
    });
} finally {
    fs.rmSync(dir, { recursive: true, force: true });
}
