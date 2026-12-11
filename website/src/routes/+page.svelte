<script lang="ts">
	import { onMount } from 'svelte';
	import race, { source, type Lane, type Scenario } from '#lib/data/race.ts';
	import { benchmarks } from '#lib/data/benchmarks.ts';

	let { data } = $props();

	const REPO_URL = 'https://github.com/harshmandan/svelte-check-native';
	const NPM_URL = 'https://www.npmjs.com/package/svelte-check-native';
	const INSTALL = 'npm i -D svelte-check-native';
	const COMMAND = 'svelte-check & svelte-check-native';
	// Lines a finished tool prints per millisecond, so a few hundred
	// diagnostics scroll by like a terminal instead of appearing at once.
	const LINES_PER_MS = 0.4;
	const SPINNER = ['|', '/', '-', '\\'];
	const AUTO_RUN_S = 5;
	const SCENARIOS: { id: Scenario; label: string; title: string; chart: string }[] = [
		{ id: 'cold', label: 'cold', title: 'real cold run', chart: 'cold run' },
		{ id: 'warm', label: 'warm', title: 'real warm run, nothing changed', chart: 'warm run, nothing changed' },
		{ id: 'edit', label: '1 file edit', title: 'real run after editing 1 file', chart: 'after editing 1 file' }
	];
	// The race can only replay a scenario every lane was recorded in.
	const recorded = (s: Scenario) => race.lanes.every((l) => l.ms[s] !== undefined);

	type Phase = 'idle' | 'typing' | 'running' | 'done';
	let phase = $state<Phase>('idle');
	let typed = $state('');
	let elapsed = $state(0);
	let copied = $state(false);
	let countdown = $state(AUTO_RUN_S);
	let counting = $state(true);
	let scenario = $state<Scenario>('cold');
	let autoRun: ReturnType<typeof setInterval> | undefined;

	onMount(() => {
		// Count down only while the page is on screen, so nobody misses the start.
		autoRun = setInterval(() => {
			if (document.hidden) return;
			if (--countdown <= 0) run();
		}, 1000);
		return () => clearInterval(autoRun);
	});

	const current = $derived(SCENARIOS.find((s) => s.id === scenario)!);
	const ms = (lane: Lane) => lane.ms[scenario] ?? 0;
	const slowest = $derived(Math.max(...race.lanes.map(ms)));
	const fastest = $derived(Math.min(...race.lanes.map(ms)));
	const ratio = $derived(slowest / fastest);

	function stopCountdown() {
		clearInterval(autoRun);
		counting = false;
	}

	function pick(s: Scenario) {
		if (busy) return;
		stopCountdown();
		cancelAnimationFrame(frame);
		scenario = s;
		phase = 'idle';
		elapsed = 0;
	}

	let frame = 0;
	let timer: ReturnType<typeof setTimeout> | undefined;

	function reducedMotion() {
		return matchMedia('(prefers-reduced-motion: reduce)').matches;
	}

	function run() {
		stopCountdown();
		cancelAnimationFrame(frame);
		clearTimeout(timer);
		elapsed = 0;
		typed = '';
		phase = 'typing';
		if (reducedMotion()) {
			typed = COMMAND;
			start();
			return;
		}
		let i = 0;
		const type = () => {
			typed = COMMAND.slice(0, ++i);
			timer = i < COMMAND.length ? setTimeout(type, 28) : setTimeout(start, 220);
		};
		type();
	}

	function start() {
		phase = 'running';
		const t0 = performance.now();
		const end = slowest + Math.max(...race.lanes.map((l) => l.diagnostics.length)) / LINES_PER_MS;
		const tick = (now: number) => {
			elapsed = now - t0;
			if (elapsed >= end) {
				elapsed = end;
				phase = 'done';
				return;
			}
			frame = requestAnimationFrame(tick);
		};
		frame = requestAnimationFrame(tick);
	}

	function laneTime(lane: Lane) {
		return Math.min(elapsed, ms(lane));
	}
	function laneDone(lane: Lane) {
		return phase === 'done' || (phase === 'running' && elapsed >= ms(lane));
	}
	function shown(lane: Lane) {
		if (phase === 'done') return lane.diagnostics.length;
		if (!laneDone(lane)) return 0;
		return Math.min(lane.diagnostics.length, Math.floor((elapsed - ms(lane)) * LINES_PER_MS));
	}
	function printed(lane: Lane) {
		return laneDone(lane) && shown(lane) === lane.diagnostics.length;
	}

	function seconds(t: number) {
		return (t / 1000).toFixed(2).padStart(5, '0') + 's';
	}
	function chartSeconds(s: number) {
		return (s < 1 ? s.toFixed(2) : s.toFixed(1)) + 's';
	}
	function bar(value: number, max: number, cells: number) {
		const full = Math.max(value > 0 ? 1 : 0, Math.round((value / max) * cells));
		return '█'.repeat(full) + '·'.repeat(cells - full);
	}
	function found(lane: Lane) {
		const s = lane.summary;
		const plural = (n: number, w: string) => `${n} ${w}${n === 1 ? '' : 's'}`;
		return `${lane.tool} found ${plural(s.errors, 'error')} and ${plural(s.warnings, 'warning')} in ${plural(s.filesWithProblems, 'file')}`;
	}

	async function copy() {
		await navigator.clipboard.writeText(INSTALL);
		copied = true;
		setTimeout(() => (copied = false), 1200);
	}

	// Keep each pane scrolled to its newest line, like a terminal.
	let panes: HTMLElement[] = $state([]);
	$effect(() => {
		for (const [i, lane] of race.lanes.entries()) {
			shown(lane);
			const pane = panes[i];
			if (pane) pane.scrollTop = pane.scrollHeight;
		}
	});

	function onkeydown(e: KeyboardEvent) {
		if (e.target instanceof HTMLElement && e.target.closest('a, button')) return;
		if (e.key === 'Enter' && !busy && recorded(scenario)) run();
	}

	const fmt = new Intl.NumberFormat('en');
	const busy = $derived(phase === 'typing' || phase === 'running');
	const short = source.sha.slice(0, 7);
</script>

<svelte:head>
	<title>svelte-check-native: svelte-check in Rust on TypeScript 7</title>
	<meta
		name="description"
		content="A drop-in svelte-check replacement written in Rust and powered by TypeScript 7's native compiler. Same flags, same output, same errors and warnings, many times faster."
	/>
</svelte:head>

<svelte:window {onkeydown} />

<main>
	<header>
		<div class="title">
			<h1>svelte-check-native</h1>
			{#if data.version}<span class="dim">v{data.version}</span>{/if}
		</div>
		<p>
			<span class="dim">svelte-check, rewritten in Rust on TypeScript 7's native compiler.</span>
			Same flags, same output, same errors and warnings.
		</p>
		<nav>
			<a href={NPM_URL}>[ npm ]</a>
			<a href={REPO_URL}>[ github ]</a>
			<span class="dim">
				{#if data.stars !== null}{fmt.format(data.stars)} stars{/if}
			</span>
		</nav>
	</header>

	<section class="box race" aria-labelledby="race-title">
		<h2 class="legend" id="race-title">
			{current.title} <span class="dim">on</span>
			<a class="hl" href="{source.repo}/tree/{source.sha}/{source.path}" target="_blank" rel="noopener"
				>{source.name}</a
			>
			<span class="dim">{source.detail} @</span>
			<a class="sha" href="{source.repo}/commit/{source.sha}" target="_blank" rel="noopener">{short}</a>
		</h2>

		<div class="pick" role="radiogroup" aria-label="scenario">
			{#each SCENARIOS as s (s.id)}
				<button
					role="radio"
					aria-checked={scenario === s.id}
					class:on={scenario === s.id}
					disabled={busy}
					onclick={() => pick(s.id)}
				>
					<span aria-hidden="true">{scenario === s.id ? '(•)' : '( )'}</span>
					{s.label}
				</button>
			{/each}
		</div>

		<div class="prompt">
			<span class="ps1">~/app $</span>
			<span class="cmd"
				>{phase === 'idle' ? '' : typed}{#if phase === 'idle' || phase === 'typing'}<span
						class="cursor">█</span
					>{/if}</span
			>
			<button class="run" onclick={run} disabled={busy || !recorded(scenario)}>
				{busy ? 'RUNNING' : counting ? `RUN (${countdown}s)` : 'RUN'}
			</button>
		</div>

		<div class="lanes">
			{#each race.lanes as lane, i (lane.tool)}
				{@const done = laneDone(lane)}
				<div class="box lane" class:native={lane.tool === 'svelte-check-native'}>
					<h3 class="legend">{lane.tool} <span class="dim">{lane.version}</span></h3>
					<div class="status">
						<span class="time">{seconds(phase === 'idle' || phase === 'typing' ? 0 : laneTime(lane))}</span>
						<span class="bar" aria-hidden="true"
							>{bar(phase === 'idle' || phase === 'typing' ? 0 : laneTime(lane), slowest, 24)}</span
						>
						<span class="state">
							{#if !recorded(scenario)}
								<span class="dim">not recorded for this app yet</span>
							{:else if phase === 'idle' || phase === 'typing'}
								<span class="dim">waiting</span>
							{:else if !done}
								{SPINNER[Math.floor(elapsed / 90) % 4]} checking
							{:else}
								done
							{/if}
						</span>
					</div>
					<ol class="out" bind:this={panes[i]}>
						{#each lane.diagnostics.slice(0, shown(lane)) as d, n (n)}
							<li class={d.level === 'ERROR' ? 'err' : 'warn'}>
								<span class="lvl">{d.level === 'ERROR' ? 'Error' : 'Warn'}</span>
								<span class="loc">{d.file}:{d.line}:{d.col}</span>
								<span class="msg">{d.message}</span>
							</li>
						{/each}
					</ol>
					<p class="found" class:on={printed(lane)}>
						{printed(lane) ? found(lane) : ' '}
					</p>
				</div>
			{/each}
		</div>

		<p class="verdict" aria-live="polite">
			{#if phase === 'done'}
				svelte-check-native finished <strong>{ratio.toFixed(1)}x faster</strong>
				<span class="dim">({seconds(fastest)} vs {seconds(slowest)})</span>
			{:else if phase === 'running' && elapsed >= fastest}
				svelte-check-native done in <strong>{seconds(fastest)}</strong>
				<span class="dim">· svelte-check still checking…</span>
			{:else if phase === 'idle' && recorded(scenario)}
				<span class="dim">press Enter to run now</span>
			{:else}
				&nbsp;
			{/if}
		</p>
	</section>

	<footer>
		{#each benchmarks as b (b.label)}
			{@const max = Math.max(...b.rows.map((r) => r.seconds[scenario]))}
			<section class="box chart">
				<h2 class="legend">{current.chart} <span class="dim">· {b.label}</span></h2>
				<div class="scroll">
				<table>
					<tbody>
						{#each [...b.rows].sort((x, y) => x.seconds[scenario] - y.seconds[scenario]) as r (r.tool)}
							<tr class:native={r.tool === 'svelte-check-native'}>
								<th scope="row">{r.tool}</th>
								<td class="bar" aria-hidden="true">{bar(r.seconds[scenario], max, 30)}</td>
								<td class="num">{chartSeconds(r.seconds[scenario])}</td>
							</tr>
						{/each}
					</tbody>
				</table>
				</div>
			</section>
		{/each}
		<div class="install">
			<code><span class="ps1">$</span> {INSTALL}</code>
			<button onclick={copy}>{copied ? 'copied' : 'copy'}</button>
		</div>
	</footer>
</main>

<style>
	:global(:root) {
		--bg: #0c0d0c;
		--panel: #111311;
		--fg: #d9d6cb;
		--dim: #77746b;
		--line: #3a3c37;
		--accent: #ff8a3d;
		--err: #ff6b5e;
		--warn: #e5b84f;
		--font: ui-monospace, 'SF Mono', 'JetBrains Mono', 'Cascadia Mono', Menlo, Consolas, monospace;
		color-scheme: dark;
	}
	:global(html, body) {
		margin: 0;
		background: var(--bg);
		color: var(--fg);
		font: 14px/1.45 var(--font);
		-webkit-font-smoothing: antialiased;
	}
	:global(*) {
		box-sizing: border-box;
	}

	main {
		height: 100dvh;
		max-width: 132ch;
		margin: 0 auto;
		padding: 1.5lh 2ch 1lh;
		display: grid;
		grid-template-rows: auto 1fr auto;
		gap: 1.2lh;
	}

	h1,
	h2,
	h3,
	p {
		margin: 0;
		font-size: inherit;
		font-weight: inherit;
	}
	.dim {
		color: var(--dim);
	}
	a {
		color: var(--fg);
		text-decoration: none;
	}
	a:hover,
	a:focus-visible {
		color: var(--accent);
	}
	:focus-visible {
		outline: 1px dashed var(--accent);
		outline-offset: 2px;
	}

	header {
		display: grid;
		gap: 0.3lh;
	}
	.title {
		display: flex;
		gap: 1ch;
		align-items: baseline;
	}
	h1 {
		color: var(--accent);
		font-weight: 700;
	}
	nav {
		display: flex;
		flex-wrap: wrap;
		gap: 0 2ch;
	}

	/* A frame drawn in one line, with its title sitting on the border. */
	.box {
		position: relative;
		border: 1px solid var(--line);
		padding: 1lh 2ch 0.8lh;
		min-width: 0;
	}
	.legend .hl {
		color: var(--accent);
		font-weight: 700;
		text-decoration: underline dotted;
		text-underline-offset: 3px;
	}
	.legend .sha {
		color: var(--fg);
	}
	.legend {
		position: absolute;
		top: -0.75lh;
		left: 1.5ch;
		padding: 0 1ch;
		background: var(--bg);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
		max-width: calc(100% - 3ch);
	}

	.race {
		display: grid;
		grid-template-rows: auto auto 1fr auto;
		gap: 1.2lh;
		min-height: 0;
	}

	.pick {
		display: flex;
		flex-wrap: wrap;
		gap: 0 2ch;
		margin-bottom: -0.6lh;
	}
	.pick button {
		border: none;
		padding: 0;
		color: var(--dim);
	}
	.pick button.on {
		color: var(--accent);
	}
	.pick button:hover:not(:disabled) {
		color: var(--fg);
	}
	.pick button:disabled {
		cursor: default;
	}

	.prompt {
		display: flex;
		align-items: center;
		gap: 1ch;
		border: 1px solid var(--line);
		background: var(--panel);
		padding: 0.1lh 0.3ch 0.1lh 1ch;
	}
	.ps1 {
		color: var(--accent);
	}
	.cmd {
		flex: 1;
		min-width: 0;
		white-space: nowrap;
		overflow: hidden;
	}
	.cursor {
		animation: blink 1s steps(1) infinite;
	}
	@keyframes blink {
		50% {
			opacity: 0;
		}
	}
	button {
		font: inherit;
		color: var(--fg);
		background: none;
		border: 1px solid var(--line);
		padding: 0 1ch;
		cursor: pointer;
	}
	button:hover:not(:disabled) {
		border-color: var(--accent);
		color: var(--accent);
	}
	.run {
		background: var(--fg);
		color: var(--bg);
		border-color: var(--fg);
		padding: 0 1.5ch;
		letter-spacing: 0.1em;
		min-width: 12ch;
	}
	.run:hover:not(:disabled) {
		background: var(--accent);
		border-color: var(--accent);
		color: var(--bg);
	}
	.run:disabled {
		opacity: 0.35;
		cursor: default;
	}

	.lanes {
		display: grid;
		grid-template-columns: 1fr 1fr;
		gap: 2ch;
		min-height: 0;
	}
	.lane {
		display: grid;
		grid-template-rows: auto 1fr auto;
		gap: 0.6lh;
		min-height: 0;
	}
	.lane.native .legend {
		color: var(--accent);
	}
	.status {
		display: flex;
		gap: 1.5ch;
		white-space: nowrap;
		overflow: hidden;
	}
	.time {
		font-variant-numeric: tabular-nums;
	}
	.bar {
		color: var(--dim);
		overflow: hidden;
	}
	.native .bar,
	tr.native .bar {
		color: var(--accent);
	}
	.out {
		list-style: none;
		margin: 0;
		padding: 0;
		overflow: auto;
		min-height: 3lh;
		font-size: 12px;
		scrollbar-width: thin;
		scrollbar-color: var(--line) transparent;
	}
	.out li {
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}
	.lvl {
		display: inline-block;
		width: 6ch;
	}
	.err .lvl {
		color: var(--err);
	}
	.warn .lvl {
		color: var(--warn);
	}
	.loc {
		color: var(--fg);
	}
	.msg {
		color: var(--dim);
	}
	.found {
		border-top: 1px dashed var(--line);
		padding-top: 0.4lh;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}
	.verdict strong {
		color: var(--accent);
		font-weight: 700;
	}

	footer {
		display: grid;
		gap: 1.2lh;
	}
	table {
		border-collapse: collapse;
		white-space: nowrap;
	}
	th {
		text-align: left;
		font-weight: inherit;
		padding-right: 2ch;
	}
	td.num {
		padding-left: 1ch;
		text-align: right;
		font-variant-numeric: tabular-nums;
	}
	tr.native th,
	tr.native .num {
		color: var(--accent);
	}
	.scroll {
		overflow-x: auto;
		scrollbar-width: none;
	}
	.install {
		display: flex;
		gap: 2ch;
		align-items: center;
		flex-wrap: wrap;
	}

	@media (max-width: 760px) {
		:global(html, body) {
			font-size: 12px;
		}
		main {
			padding: 1lh 1.5ch 0.8lh;
			gap: 1lh;
		}
		.box {
			padding: 0.9lh 1.5ch 0.6lh;
		}
		.lanes {
			grid-template-columns: 1fr;
			grid-template-rows: 1fr 1fr;
			gap: 1.2lh;
		}
		.out {
			font-size: 11px;
		}
		.loc + .msg {
			display: none;
		}
		td.bar {
			font-size: 10px;
		}
	}

	@media (prefers-reduced-motion: reduce) {
		.cursor {
			animation: none;
		}
	}
</style>
