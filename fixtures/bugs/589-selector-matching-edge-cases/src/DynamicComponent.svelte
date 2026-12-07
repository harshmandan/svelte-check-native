<script>
  import X from './Other.svelte';
  let C = X;
</script>

{#snippet foo()}<span>hi</span>{/snippet}
<section><svelte:component this={C} /></section>
<div>{@render foo()}</div>

<style>
  section span { color: red; }
</style>
