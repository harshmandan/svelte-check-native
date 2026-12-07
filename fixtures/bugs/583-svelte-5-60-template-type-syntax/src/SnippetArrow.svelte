<script lang="ts">
</script>

{#snippet s<T extends () => void>(a: T)}{a.missing}{/snippet}
{@render s(() => {})}
