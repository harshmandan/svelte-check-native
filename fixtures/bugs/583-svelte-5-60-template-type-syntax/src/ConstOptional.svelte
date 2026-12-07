<script lang="ts">
	let rows: { a?: string }[][] = [];
</script>

{#each rows as row}{@const first: { a?: string } = row[0]}{first.b}{/each}
