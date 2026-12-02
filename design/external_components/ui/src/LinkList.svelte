<script lang="ts">
	import { fmt } from './fmt';
	let { keys, href }: { keys: string[]; href: (key: string) => ReturnType<typeof fmt> } = $props();
</script>

{#each keys as key}<a href={href(key)}>{fmt(key)}</a>{/each}
