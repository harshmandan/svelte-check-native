<script lang="ts">
	let items: { id: number; a?: string }[] = [];
</script>

{#each items as item: { id: number; a?: string } (item.id)}{item.id.toUpperCase()}{/each}
