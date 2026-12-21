<script lang="ts">
  import { createLiveState } from '#lib/live-state.svelte';
  import Missing from '#lib/Missing.svelte';

  const live = createLiveState(1);
</script>

<Missing />
<p>{live.value}</p>
