// Records the race the site replays: svelte-check and svelte-check-native,
// cold, on a real SvelteKit app, with each tool's real diagnostics.
//
//   node scripts/record.mjs <path-to-app> <name> [runs]
//
// The app needs both tools installed in its node_modules. Every run starts
// cold: svelte-check-native's caches are wiped first (svelte-check keeps
// none). Writes src/lib/data/<name>.json.
import { spawnSync } from 'node:child_process';
import { rmSync, writeFileSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const [appArg, name, runsArg] = process.argv.slice(2);
if (!appArg || !name) {
	console.error('usage: node scripts/record.mjs <path-to-app> <name> [runs]');
	process.exit(2);
}
const app = resolve(appArg);
const runs = Number(runsArg ?? 5);
const out = join(dirname(fileURLToPath(import.meta.url)), '..', 'src', 'lib', 'data', `${name}.json`);

const wipe = () => {
	rmSync(join(app, '.svelte-check'), { recursive: true, force: true });
	rmSync(join(app, 'node_modules', '.cache', 'svelte-check-native'), { recursive: true, force: true });
};
const version = (pkg) =>
	JSON.parse(readFileSync(join(app, 'node_modules', pkg, 'package.json'), 'utf8')).version;

// `machine` output: one line per diagnostic, then a COMPLETED summary.
function parse(text) {
	const diagnostics = [];
	let summary = null;
	for (const line of text.split('\n')) {
		const d = line.match(/^\d+ (ERROR|WARNING) "([^"]+)" (\d+):(\d+) "(.*)"$/);
		if (d) {
			const message = JSON.parse(`"${d[5]}"`).split('\n')[0];
			diagnostics.push({ level: d[1], file: d[2], line: +d[3], col: +d[4], message });
			continue;
		}
		const s = line.match(/COMPLETED (\d+) FILES (\d+) ERRORS (\d+) WARNINGS (\d+) FILES_WITH_PROBLEMS/);
		if (s) summary = { files: +s[1], errors: +s[2], warnings: +s[3], filesWithProblems: +s[4] };
	}
	return { diagnostics, summary };
}

const lanes = [
	{ tool: 'svelte-check', pkg: 'svelte-check', args: [] },
	{ tool: 'svelte-check-native', pkg: 'svelte-check-native', args: [] }
];

const result = { app: name, recordedAt: new Date().toISOString().slice(0, 10), runs, lanes: [] };
for (const lane of lanes) {
	const bin = join(app, 'node_modules', '.bin', lane.pkg);
	const times = [];
	let parsed;
	for (let i = 0; i < runs; i++) {
		wipe();
		const t = performance.now();
		const r = spawnSync(bin, [...lane.args, '--output', 'machine'], { cwd: app, encoding: 'utf8' });
		times.push(performance.now() - t);
		parsed = parse(r.stdout + r.stderr);
		if (!parsed.summary) throw new Error(`${lane.tool} did not finish:\n${r.stdout}${r.stderr}`);
	}
	times.sort((a, b) => a - b);
	const ms = Math.round(times[Math.floor(times.length / 2)]);
	result.lanes.push({ tool: lane.tool, version: version(lane.pkg), ms, ...parsed });
	console.log(`${lane.tool} ${version(lane.pkg)}: ${ms} ms median of [${times.map(Math.round).join(', ')}]`, parsed.summary);
}
wipe();
writeFileSync(out, JSON.stringify(result, null, '\t') + '\n');
console.log('wrote', out);
