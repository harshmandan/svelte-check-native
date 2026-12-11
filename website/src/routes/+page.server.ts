// Prerendered: the counts are read once, when the site is built.
const REPO = 'harshmandan/svelte-check-native';
const PKG = 'svelte-check-native';

async function json(url: string): Promise<any> {
	try {
		const res = await fetch(url, { headers: { accept: 'application/json' } });
		return res.ok ? await res.json() : null;
	} catch {
		return null;
	}
}

export async function load() {
	const [repo, downloads, latest] = await Promise.all([
		json(`https://api.github.com/repos/${REPO}`),
		json(`https://api.npmjs.org/downloads/point/last-week/${PKG}`),
		json(`https://registry.npmjs.org/${PKG}/latest`)
	]);
	return {
		version: typeof latest?.version === 'string' ? latest.version : null,
		stars: typeof repo?.stargazers_count === 'number' ? repo.stargazers_count : null,
		weekly: typeof downloads?.downloads === 'number' ? downloads.downloads : null
	};
}
