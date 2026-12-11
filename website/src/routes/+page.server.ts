// Prerendered: the latest version is read once, when the site is built.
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
	const latest = await json(`https://registry.npmjs.org/${PKG}/latest`);
	return {
		version: typeof latest?.version === 'string' ? latest.version : null
	};
}
