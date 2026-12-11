// Records the race the site replays: svelte-check and svelte-check-native
// on a real SvelteKit app, in three scenarios, with each tool's real
// diagnostics.
//
//   node scripts/record.mjs <path-to-app> <name> [runs]
//
// The app needs both tools installed in its node_modules. Scenarios follow
// scripts/bench.mjs in the repo root:
//   cold  — svelte-check-native's caches wiped before each run
//           (svelte-check keeps none)
//   warm  — the run after a finished run, nothing changed
//   edit  — one component gets a real content change before each run
//           (the cache is keyed by content, so touching it is not enough);
//           restored when the script exits
// Every tool is timed for the chart; `svelte-check --tsgo` is not raced.
//
// NATIVE_BIN=<path> times a local svelte-check-native build instead of the
// app's installed one, reported as NATIVE_VERSION (e.g. an unreleased
// version about to ship). The build reads the app's typescript, as the npm
// wrapper makes it do.
//
// Writes src/lib/data/<name>.json.
import { spawnSync } from 'node:child_process';
import { readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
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

function firstSvelteFile(root) {
	const skip = new Set(['node_modules', 'build', 'dist']);
	const queue = [root];
	while (queue.length) {
		const dir = queue.shift();
		const entries = readdirSync(dir, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name));
		for (const e of entries) {
			if (e.isDirectory() && !skip.has(e.name) && !e.name.startsWith('.')) queue.push(join(dir, e.name));
			else if (e.isFile() && e.name.endsWith('.svelte')) return join(dir, e.name);
		}
	}
	throw new Error(`no .svelte file under ${root}`);
}

const edited = firstSvelteFile(join(app, 'src'));
const original = readFileSync(edited, 'utf8');
const restore = () => writeFileSync(edited, original);
process.on('exit', restore);
for (const sig of ['SIGINT', 'SIGTERM', 'SIGHUP']) process.on(sig, () => process.exit(130));
let edits = 0;
const editOne = () => writeFileSync(edited, `${original}\n<!-- bench edit ${++edits} -->\n`);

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

const scenarios = [
	{ name: 'cold', setup: wipe },
	{ name: 'warm', setup: () => {} },
	{ name: 'edit', setup: editOne }
];
const tools = [
	{ tool: 'svelte-check', pkg: 'svelte-check', args: [], race: true },
	{ tool: 'svelte-check --tsgo', pkg: 'svelte-check', args: ['--tsgo'], race: false },
	{ tool: 'svelte-check-native', pkg: 'svelte-check-native', args: [], race: true }
];
const nativeBin = process.env.NATIVE_BIN ? resolve(process.env.NATIVE_BIN) : null;
if (nativeBin && !process.env.NATIVE_VERSION) {
	console.error('NATIVE_BIN needs NATIVE_VERSION, the version to report it as');
	process.exit(2);
}

const result = {
	app: name,
	pick: 'best',
	recordedAt: new Date().toISOString().slice(0, 10),
	runs,
	editedFile: relative(app, edited),
	lanes: []
};
for (const { tool, pkg, args, race } of tools) {
	const local = pkg === 'svelte-check-native' && nativeBin;
	const bin = local ? nativeBin : join(app, 'node_modules', '.bin', pkg);
	const env = local ? { ...process.env, SVN_PACKAGE_DIR: app } : process.env;
	const lane = {
		tool,
		version: local ? process.env.NATIVE_VERSION : version(pkg),
		race,
		ms: {},
		diagnostics: null,
		summary: null
	};
	wipe();
	for (const s of scenarios) {
		const times = [];
		for (let i = 0; i < runs; i++) {
			s.setup();
			const t = performance.now();
			const r = spawnSync(bin, [...args, '--output', 'machine'], { cwd: app, encoding: 'utf8', env });
			times.push(performance.now() - t);
			const parsed = parse(r.stdout + r.stderr);
			if (!parsed.summary) throw new Error(`${tool} did not finish:\n${r.stdout}${r.stderr}`);
			// Every scenario must report the same problems; the race shows one list.
			const key = JSON.stringify(parsed.summary);
			if (lane.summary && JSON.stringify(lane.summary) !== key)
				throw new Error(`${tool} ${s.name} reported ${key}, earlier ${JSON.stringify(lane.summary)}`);
			lane.summary = parsed.summary;
			// Only a raced lane replays its output on the page.
			lane.diagnostics ??= race ? parsed.diagnostics : [];
		}
		// Each tool's best run, by the same rule for every tool.
		lane.ms[s.name] = Math.round(Math.min(...times));
		console.log(`${tool} ${s.name}: ${lane.ms[s.name]} ms best of [${times.map(Math.round).join(', ')}]`);
	}
	result.lanes.push(lane);
}
wipe();
restore();
writeFileSync(out, JSON.stringify(result, null, '\t') + '\n');
console.log('wrote', out, 'edited', result.editedFile);
