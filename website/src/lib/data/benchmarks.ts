// Cold-check timings shown in the chart. Each entry is a real recorded
// run; see docs/benchmarks.md in the repo for method and versions.
import type { Scenario } from './race.ts';

export interface Benchmark {
	label: string;
	rows: { tool: string; seconds: Record<Scenario, number> }[];
}

export const benchmarks: Benchmark[] = [
	{
		label: 'SvelteKit monorepo app, 1,206 .svelte files',
		rows: [
			{ tool: 'svelte-check', seconds: { cold: 25.7, warm: 27.7, edit: 27.0 } },
			{ tool: 'svelte-check --tsgo', seconds: { cold: 12.0, warm: 11.7, edit: 11.7 } },
			{ tool: 'svelte-check-native', seconds: { cold: 2.1, warm: 0.07, edit: 1.8 } }
		]
	}
];
