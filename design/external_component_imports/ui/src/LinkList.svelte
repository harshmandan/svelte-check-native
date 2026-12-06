<script lang="ts">
	import { label } from 'dep';
	import { shout } from '#lib/shout.js';
	let { keys, href }: { keys: string[]; href: (text: ReturnType<typeof label>) => ReturnType<typeof shout> } = $props();
</script>

{#each keys as key}<a href={href(label(key))}>{shout(key)}</a>{/each}
