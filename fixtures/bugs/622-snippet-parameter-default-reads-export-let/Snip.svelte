<script>
  export let fallback = "none"
</script>

{#snippet row(label = fallback)}
  <span>{label}</span>
{/snippet}

{@render row()}
