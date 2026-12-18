<script lang="ts">
	import { onMount } from 'svelte';
	import race, { raceLanes, source, type Lane, type Scenario } from '#lib/data/race.ts';

	let { data } = $props();

	const REPO_URL = 'https://github.com/harshmandan/svelte-check-native';
	const NPM_URL = 'https://www.npmjs.com/package/svelte-check-native';
	// TypeScript 5 or 6 as `typescript`, TypeScript 7 beside it: what
	// `svelte-check --tsgo` needs.
	const INSTALL = 'npm i -D svelte-check-native typescript@~6 @typescript/native@npm:typescript@7';
	const MAPPER_ENTRY = '"contentMappers": [{ "package": "@sveltejs/ts-content-mapper" }]';
	// Lines a finished tool prints per millisecond, so a few hundred
	// diagnostics scroll by like a terminal instead of appearing at once.
	const LINES_PER_MS = 0.4;
	const SPINNER = ['|', '/', '-', '\\'];
	const AUTO_RUN_S = 7;
	const SCENARIOS: { id: Scenario; action: string; chart: string }[] = [
		{ id: 'cold', action: 'run cold', chart: 'cold' },
		{ id: 'warm', action: 'run warm', chart: 'warm' },
		{ id: 'edit', action: 'run dirty', chart: 'dirty' }
	];
	// The race can only replay a scenario every lane was recorded in.
	const recorded = (s: Scenario) => raceLanes.every((l) => l.ms[s] !== undefined);

	type Phase = 'idle' | 'running' | 'done';
	let phase = $state<Phase>('idle');
	let elapsed = $state(0);
	let copied = $state(false);
	let scenario = $state<Scenario>('cold');
	// The terminal stays folded away until the first run, then stays open.
	let open = $state(false);
	let countdown = $state(AUTO_RUN_S);
	let counting = $state(false);
	let autoRun: ReturnType<typeof setInterval> | undefined;

	let runButtons: HTMLButtonElement[] = $state([]);
	// What the arrow keys last landed on; the counting-down button reads as
	// selected until something else is.
	let focused = $state<EventTarget | null>(null);
	const armed = $derived(counting && (focused === null || focused === runButtons[0]));

	onMount(() => {
		if (!recorded('cold')) return;
		runButtons[0]?.focus({ focusVisible: true } as FocusOptions);
		counting = true;
		// Count down only while the page is on screen, so nobody misses the start.
		autoRun = setInterval(() => {
			if (document.hidden) return;
			if (--countdown <= 0) runScenario('cold');
		}, 1000);
		return () => clearInterval(autoRun);
	});

	const ms = (lane: Lane) => lane.ms[scenario] ?? 0;
	const slowest = $derived(Math.max(...raceLanes.map(ms)));
	const fastest = $derived(Math.min(...raceLanes.map(ms)));
	const ratio = $derived(slowest / fastest);
	// One decimal while it matters; whole numbers once the gap is 10x or more.
	const ratioText = $derived(ratio >= 10 ? ratio.toFixed(0) : ratio.toFixed(1));

	function runScenario(s: Scenario) {
		clearInterval(autoRun);
		counting = false;
		if (busy) return;
		scenario = s;
		open = true;
		cancelAnimationFrame(frame);
		phase = 'idle';
		elapsed = 0;
		if (recorded(s)) run();
	}



	let frame = 0;

	function run() {
		cancelAnimationFrame(frame);
		elapsed = 0;
		start();
	}

	function start() {
		phase = 'running';
		const t0 = performance.now();
		const end = slowest + Math.max(...raceLanes.map((l) => l.diagnostics.length)) / LINES_PER_MS;
		const tick = (now: number) => {
			elapsed = now - t0;
			if (elapsed >= end) {
				elapsed = end;
				phase = 'done';
				// The clicked button was disabled while running, which drops focus;
				// give it back so arrow keys carry on from there.
				if (document.activeElement === document.body) {
					const at = SCENARIOS.findIndex((s) => s.id === scenario);
					setTimeout(() => runButtons[at]?.focus({ focusVisible: true } as FocusOptions));
				}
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
		for (const [i, lane] of raceLanes.entries()) {
			shown(lane);
			const pane = panes[i];
			if (pane) pane.scrollTop = pane.scrollHeight;
		}
	});

	// Arrow keys move focus between links and buttons by where they sit on
	// screen: left/right within a row, up/down to the nearest item in the
	// next row, like moving through a terminal UI.
	function focusable() {
		return [...document.querySelectorAll<HTMLElement>('a[href], button:not(:disabled)')].filter(
			(el) => el.getClientRects().length > 0
		);
	}

	function onkeydown(e: KeyboardEvent) {
		const dir = { ArrowRight: 'right', ArrowLeft: 'left', ArrowDown: 'down', ArrowUp: 'up' }[e.key];
		if (!dir || e.altKey || e.ctrlKey || e.metaKey) return;
		const items = focusable();
		if (!items.length) return;
		e.preventDefault();
		const from = document.activeElement as HTMLElement;
		if (!items.includes(from)) {
			items[0].focus();
			return;
		}
		const c = from.getBoundingClientRect();
		const cx = c.left + c.width / 2;
		const rects = items.filter((el) => el !== from).map((el) => ({ el, r: el.getBoundingClientRect() }));
		const sameRow = (r: DOMRect) => r.bottom > c.top + 2 && r.top < c.bottom - 2;
		let pick: HTMLElement | undefined;
		if (dir === 'left' || dir === 'right') {
			const sign = dir === 'right' ? 1 : -1;
			pick = rects
				.filter(({ r }) => sameRow(r) && sign * (r.left + r.width / 2 - cx) > 0)
				.sort((a, b) => sign * (a.r.left - b.r.left))[0]?.el;
		} else {
			const below = dir === 'down';
			const ahead = rects.filter(({ r }) => (below ? r.top >= c.bottom - 2 : r.bottom <= c.top + 2));
			if (ahead.length) {
				// The nearest row first, then the item closest in that row.
				const edge = below ? Math.min(...ahead.map(({ r }) => r.top)) : Math.max(...ahead.map(({ r }) => r.bottom));
				const row = ahead.filter(({ r }) => (below ? r.top - edge : edge - r.bottom) < r.height);
				pick = row.sort(
					(a, b) => Math.abs(a.r.left + a.r.width / 2 - cx) - Math.abs(b.r.left + b.r.width / 2 - cx)
				)[0]?.el;
			}
		}
		pick?.focus();
	}

	const busy = $derived(phase === 'running');
	const short = source.sha.slice(0, 7);
	// One scale for every bar in the chart, so cells compare across columns.
	const chartMax = Math.max(...race.lanes.flatMap((l) => SCENARIOS.map((sc) => l.ms[sc.id] ?? 0)));
</script>

<svelte:head>
	<title>svelte-check-native: svelte-check in Rust on TypeScript 7</title>
	<meta
		name="description"
		content="A drop-in svelte-check replacement written in Rust and powered by TypeScript 7's native compiler. Same flags, same output, same errors and warnings, many times faster."
	/>
</svelte:head>

<svelte:window {onkeydown} onfocusin={(e) => (focused = e.target)} />

<main class:open>
	<header>
		<div class="top">
			<div class="title">
				<h1>svelte-check-native</h1>
				{#if data.version}<span class="dim">v{data.version}</span>{/if}
			</div>
			<nav>
				<button class="link" popovertarget="install">[ npm ]</button>
				<a href={REPO_URL} target="_blank" rel="noopener">[ star on github ]</a>
			</nav>
		</div>
		<p>
			<span class="dim">svelte-check, rewritten in Rust on TypeScript 7's native compiler.</span>
			Same flags, same output, same errors and warnings.
		</p>
	</header>

	<section class="box try" class:open aria-labelledby="try-title">
		<h2 class="legend" id="try-title">
			run comparison <span class="dim">on</span>
			<a class="hl" href="{source.repo}/tree/{source.sha}/{source.path}" target="_blank" rel="noopener"
				>{source.name}</a
			>
			<span class="dim">({short})</span>
		</h2>

		<div class="controls">
			{#each SCENARIOS as sc, i (sc.id)}
				<button
					bind:this={runButtons[i]}
					class="act"
					class:on={open && scenario === sc.id}
					class:armed={armed && sc.id === 'cold'}
					onclick={() => runScenario(sc.id)}
					class:unrec={!recorded(sc.id)}
					disabled={busy}
				>
					[ {busy && scenario === sc.id
						? 'running…'
						: counting && sc.id === 'cold'
							? `${sc.action} (${countdown}s)`
							: sc.action} ]
				</button>
			{/each}
		</div>

		{#if open && !recorded(scenario)}
			<p class="dim">
				No {SCENARIOS.find((sc) => sc.id === scenario)?.action.replace('run ', '')} run is recorded for this app
				yet.
			</p>
		{:else if open}
			<div class="term">
				<div class="lanes">
					{#each raceLanes as lane, i (lane.tool)}
						{@const done = laneDone(lane)}
						<div class="box lane" class:native={lane.tool === 'svelte-check-native'}>
							<h3 class="legend">{lane.tool} <span class="dim">{lane.version}</span></h3>
							<p class="legend right status">
								<span class="time">{seconds(laneTime(lane))}</span>
								<span class="bar" aria-hidden="true">{bar(laneTime(lane), slowest, 12)}</span>
								<span class="state">
									{#if !done}
										{SPINNER[Math.floor(elapsed / 90) % 4]} checking
									{:else}
										done
									{/if}
								</span>
							</p>
							<ol class="out" bind:this={panes[i]}>
								{#each lane.diagnostics.slice(0, shown(lane)) as d, n (n)}
									<li class={d.level === 'ERROR' ? 'err' : 'warn'}>
										<span class="lvl">{d.level === 'ERROR' ? 'Error' : 'Warn'}</span>
										<span class="loc" title={d.message}>{d.file}:{d.line}:{d.col}</span>
									</li>
								{/each}
							</ol>
							<p class="found">
								{#if printed(lane)}
									<span class="time">{seconds(ms(lane))}</span>
									<span>{found(lane)}</span>
								{:else}
									&nbsp;
								{/if}
							</p>
						</div>
					{/each}
				</div>

				<p class="verdict" aria-live="polite">
					{#if phase === 'done'}
						{@const chars = [...`${ratioText}x faster`]}
						svelte-check-native finished
						<strong aria-label="{ratioText}x faster"
							>{#each chars as ch, n (n)}<span
									class="wave"
									aria-hidden="true"
									style:animation-delay="{-(chars.length - n) * 90}ms">{ch}</span
								>{/each}</strong
						>
						<span class="dim">({seconds(fastest)} vs {seconds(slowest)})</span>
					{:else if phase === 'running' && elapsed >= fastest}
						svelte-check-native done in <strong>{seconds(fastest)}</strong>
						<span class="dim">· svelte-check still checking…</span>
					{:else}
						&nbsp;
					{/if}
				</p>
			</div>
		{/if}
	</section>

	<footer>
		<section class="box chart">
			<h2 class="legend">{source.name} <span class="dim">{source.detail}, best of {race.runs} runs</span></h2>
			<table>
				<colgroup>
					<col class="label" />
					{#each SCENARIOS as sc (sc.id)}<col />{/each}
				</colgroup>
				<thead>
					<tr>
						<th></th>
						{#each SCENARIOS as sc (sc.id)}
							<th scope="col" class="dim">{sc.chart}</th>
						{/each}
					</tr>
				</thead>
				<tbody>
					{#each [...race.lanes].sort((x, y) => (x.ms.cold ?? 0) - (y.ms.cold ?? 0)) as l (l.tool)}
						<tr class:native={l.tool === 'svelte-check-native'}>
							<th scope="row">{l.tool}</th>
							{#each SCENARIOS as sc (sc.id)}
								<td>
									{#if l.ms[sc.id] !== undefined}
										<span class="cell">
											<span class="meter" aria-hidden="true"
												><i style:width="{(l.ms[sc.id]! / chartMax) * 100}%"></i></span
											>
											<span class="num">{chartSeconds(l.ms[sc.id]! / 1000)}</span>
										</span>
									{/if}
								</td>
							{/each}
						</tr>
					{/each}
				</tbody>
			</table>
		</section>
	</footer>
</main>

<div id="install" popover class="box install">
	<h2 class="legend">install</h2>
	<div class="row">
		<code><span class="ps1">$</span> {INSTALL}</code>
		<button onclick={copy}>{copied ? 'copied' : 'copy'}</button>
	</div>
	<p class="dim">
		That installs TypeScript 7.1, which reads Svelte files through a content mapper. Add this to
		your tsconfig, next to <code>compilerOptions</code>:
	</p>
	<div class="row">
		<code>{MAPPER_ENTRY}</code>
	</div>
	<p class="dim">
		Svelte 5 only. For Svelte 4, install <code>@typescript/native@npm:typescript@~7.0</code>.
	</p>
	<a href={NPM_URL} target="_blank" rel="noopener">npmjs.com/package/svelte-check-native →</a>
</div>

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
		max-width: 150ch;
		margin: 0 auto;
		padding: 1.5lh 2ch 1lh;
		display: grid;
		grid-template-rows: auto auto auto;
		align-content: start;
		gap: 2.4lh;
	}
	main.open {
		grid-template-rows: auto 1fr auto;
		align-content: stretch;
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
	/* The focused item is the selected one, as in a terminal menu, however it got focus. */
	a:focus,
	button:focus,
	.act.armed {
		outline: none;
		background: var(--accent);
		color: var(--bg) !important;
	}

	header {
		display: grid;
		gap: 0.8rem;
	}
	header p {
		font-size: 16px;
		line-height: 1.5;
		max-width: 70ch;
	}
	.top {
		display: flex;
		flex-wrap: wrap;
		justify-content: space-between;
		align-items: baseline;
		gap: 0.3lh 2ch;
	}
	.title {
		display: flex;
		gap: 1ch;
		align-items: baseline;
	}
	h1 {
		color: var(--accent);
		font-weight: 700;
		font-size: 28px;
		line-height: 1.2;
		letter-spacing: -0.01em;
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

	.try {
		display: grid;
		gap: 1.2lh;
		min-height: 0;
	}
	.try.open {
		grid-template-rows: auto 1fr;
	}
	.controls {
		display: flex;
		flex-wrap: wrap;
		gap: 0.3lh 3ch;
	}
	.act {
		border: none;
		padding: 0;
	}
	.act.on {
		color: var(--accent);
	}
	.act.unrec:not(:focus) {
		color: var(--dim);
	}
	.act:disabled {
		color: var(--dim);
		cursor: default;
		opacity: 0.6;
	}
	.act.on:disabled {
		color: var(--accent);
		opacity: 1;
	}
	.term {
		display: grid;
		grid-template-rows: 1fr auto;
		gap: 1.2lh;
		min-height: 0;
	}

	.ps1 {
		color: var(--accent);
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
	.lanes {
		display: grid;
		grid-template-columns: repeat(2, minmax(0, 1fr));
		gap: 2ch;
		min-height: 0;
	}
	.lane {
		display: grid;
		grid-template-rows: 1fr auto;
		gap: 0.6lh;
		min-height: 0;
	}
	.lane.native .legend {
		color: var(--accent);
	}
	/* The progress block keeps its width; the tool name gets the rest. */
	.lane > .legend:first-of-type {
		max-width: calc(100% - 30ch);
	}
	/* Mid-width lanes are too narrow for name, version and progress at once. */
	@media (max-width: 1100px) {
		.lane > .legend:first-of-type .dim {
			display: none;
		}
	}
	.legend.right {
		left: auto;
		right: 1.5ch;
		max-width: none;
		overflow: visible;
	}
	.found {
		display: flex;
		gap: 1.5ch;
		min-width: 0;
		overflow: hidden;
		white-space: nowrap;
		border-top: 1px dashed var(--line);
		padding-top: 0.4lh;
	}
	.found .time {
		color: var(--accent);
	}
	.verdict {
		margin-top: -0.6lh;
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
	.native .bar {
		color: var(--accent);
	}
	.out {
		list-style: none;
		margin: 0;
		padding: 0;
		min-width: 0;
		overflow-x: hidden;
		overflow-y: auto;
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
		color: var(--dim);
	}
	.found > :last-child {
		overflow: hidden;
		text-overflow: ellipsis;
	}
	.verdict strong {
		color: var(--accent);
		font-weight: 700;
	}
	/* Each character steps between bright and dark orange, a little behind
	   the one to its left, so the color sweeps left to right. */
	.wave {
		white-space: pre;
		animation: wave 1.4s steps(5, jump-none) infinite;
	}
	@keyframes wave {
		0%,
		100% {
			color: #ffb36b;
		}
		50% {
			color: #b8480c;
		}
	}
	@media (prefers-reduced-motion: reduce) {
		.wave {
			animation: none;
		}
	}

	footer {
		display: grid;
		gap: 1.6lh;
	}
	table {
		width: 100%;
		border-collapse: collapse;
		table-layout: fixed;
		white-space: nowrap;
	}
	col.label {
		width: 22ch;
	}
	th {
		text-align: left;
		font-weight: inherit;
		overflow: hidden;
		text-overflow: ellipsis;
	}
	thead th {
		padding-bottom: 0.4lh;
	}
	td {
		padding: 0.1lh 0 0.1lh 3ch;
	}
	.cell {
		display: flex;
		align-items: center;
		gap: 1ch;
	}
	/* A bar drawn as character cells over a dotted track, stretched to the column. */
	.meter {
		position: relative;
		flex: 1;
		height: 1em;
		background: radial-gradient(circle, var(--line) 1px, transparent 1.5px) 0 50% / 1ch 100% repeat-x;
	}
	.meter i {
		position: absolute;
		inset: 0 auto 0 0;
		min-width: 1ch;
		color: var(--dim);
		background: repeating-linear-gradient(90deg, currentColor 0 calc(1ch - 2px), transparent calc(1ch - 2px) 1ch);
	}
	tr.native .meter i {
		color: var(--accent);
	}
	.num {
		width: 6ch;
		text-align: right;
		font-variant-numeric: tabular-nums;
	}
	tr.native th,
	tr.native .num {
		color: var(--accent);
	}
	.link {
		border: none;
		padding: 0;
	}
	.link:hover {
		color: var(--accent);
	}
	.install {
		/* Under the header links, at the page's right edge. */
		position: fixed;
		inset: 3.2lh max(2ch, calc((100vw - 150ch) / 2 + 2ch)) auto auto;
		margin: 0;
		overflow: visible;
		background: var(--bg);
		color: var(--fg);
		gap: 0.8lh;
	}
	.install:popover-open {
		display: grid;
	}
	.install {
		max-width: min(96ch, calc(100vw - 4ch));
	}
	.install p {
		margin: 0;
	}
	.install .row {
		display: flex;
		gap: 2ch;
		align-items: center;
		flex-wrap: wrap;
	}

	@media (max-width: 760px) {
		:global(html, body) {
			font-size: 12px;
		}
		/* A phone cannot fit both lanes on one screen; let the page scroll
		   and give each lane a fixed height instead. */
		main,
		main.open {
			height: auto;
			min-height: 100dvh;
			padding: 1lh 1.5ch 0.8lh;
			gap: 1.6lh;
		}
		.box {
			padding: 0.9lh 1.5ch 0.6lh;
		}
		.lanes {
			grid-template-columns: minmax(0, 1fr);
			grid-template-rows: none;
			gap: 1.6lh;
		}
		.lane {
			height: 13lh;
		}
		/* Room on the frame for the name and the time: drop the version and bar. */
		.lane > .legend:first-of-type .dim,
		.legend.right .bar {
			display: none;
		}
		.lane > .legend:first-of-type {
			max-width: calc(100% - 20ch);
		}
		.found {
			display: block;
			white-space: normal;
		}
		.found .time {
			margin-right: 1ch;
		}
		/* Numbers first on a phone; the runs scroll below them. */
		footer {
			order: 1;
		}
		.try {
			order: 2;
		}
		.out {
			font-size: 11px;
		}
		h1 {
			font-size: 22px;
		}
		header p {
			font-size: 14px;
		}
		col.label {
			width: 20ch;
		}
		td {
			padding-left: 1.5ch;
		}
		.meter {
			display: none;
		}
		thead th {
			text-align: right;
		}
		.cell {
			justify-content: flex-end;
		}
	}

</style>
