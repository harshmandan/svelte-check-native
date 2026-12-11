// Cold-check timings shown in the chart. Each entry is a real recorded
// run; see docs/benchmarks.md in the repo for method and versions.
export interface Benchmark {
	label: string;
	rows: { tool: string; seconds: number }[];
}

export const benchmarks: Benchmark[] = [
	{
		label: 'SvelteKit monorepo app, 1,206 .svelte files',
		rows: [
			{ tool: 'svelte-check', seconds: 25.7 },
			{ tool: 'svelte-check --tsgo', seconds: 12.0 },
			{ tool: 'svelte-check-native', seconds: 2.1 }
		]
	}
];
