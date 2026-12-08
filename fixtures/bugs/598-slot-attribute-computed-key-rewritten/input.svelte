<script lang="ts">
    export let items: { id: string }[];
    export let map: Record<string, number>;
</script>

{#each items as item, i}<slot v={map[item.id]} w={map[i + 1]} x={map?.[item.id]} />{/each}
