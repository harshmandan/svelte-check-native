// The run the race replays. Produced by `node scripts/record.mjs`; swap
// the import to replay a different app.
import race from './immich.json';

// The app the race was recorded on, shown and linked above the race.
export const source = {
	name: 'immich',
	repo: 'https://github.com/immich-app/immich',
	path: 'web',
	sha: '40c93c25ade0e4d1b5c92200ab66cad5d203e859',
	detail: 'web app, 414 .svelte files'
};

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
