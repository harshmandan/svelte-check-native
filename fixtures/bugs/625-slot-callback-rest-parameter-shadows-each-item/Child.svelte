<script lang="ts">
  export let items: string[] = []
</script>

{#each items as item}
  <slot {item} join={(...item: number[]) => item.length} first={(...[item]: boolean[]) => item} />
{/each}
