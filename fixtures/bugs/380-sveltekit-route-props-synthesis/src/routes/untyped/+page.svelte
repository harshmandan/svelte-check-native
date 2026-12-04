<script lang="ts">
  // Nothing SvelteKit-typed in the destructure: the page takes no props.
  let { heading = '' } = $props();
</script>
{heading}
