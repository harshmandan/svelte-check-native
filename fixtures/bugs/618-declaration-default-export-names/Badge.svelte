<script lang="ts">
  import { createEventDispatcher } from "svelte"
  export let count = 0
  const dispatch = createEventDispatcher<{ bump: number }>()
</script>

<button on:click={() => dispatch("bump", count)}>{count}</button>
