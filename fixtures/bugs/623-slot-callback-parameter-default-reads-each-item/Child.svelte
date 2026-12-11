<script lang="ts">
  export let items: string[] = []
</script>

{#each items as item}
  <slot {item} format={(prefix = item) => prefix + "!"} pick={({ p = item }) => p + "?"} />
{/each}
