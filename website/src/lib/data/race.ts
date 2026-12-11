// The run the race replays. Produced by `node scripts/record.mjs`; swap
// the import to replay a different app.
import race from './immich.json';

// Shown above the race; say what the app is and how big.
export const label = 'immich web app, 414 .svelte files';

export interface Diagnostic {
	level: 'ERROR' | 'WARNING';
	file: string;
	line: number;
	col: number;
	message: string;
}

export interface Lane {
	tool: string;
	version: string;
	ms: number;
	diagnostics: Diagnostic[];
	summary: { files: number; errors: number; warnings: number; filesWithProblems: number };
}

export interface Race {
	app: string;
	recordedAt: string;
	runs: number;
	lanes: Lane[];
}

export default race as Race;
