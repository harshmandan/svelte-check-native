import adapter from '@sveltejs/adapter-static';
import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';

export default defineConfig({
	plugins: [
		sveltekit({
			// Static site on GitHub Pages.
			adapter: adapter({ fallback: '404.html' }),
			paths: {
				// CI sets BASE_PATH=/svelte-check-native, since a project site is
				// served from <user>.github.io/svelte-check-native/.
				base: (process.env.BASE_PATH ?? '') as '' | `/${string}`
			}
		})
	]
});
