<script lang="ts">
  import Nested from './input.svelte';

  const outer = Promise.resolve({ name: 'a' });
  const inner = Promise.resolve(1);
</script>

<Nested {outer} {inner} let:foo>{foo.name.toUpperCase()}</Nested>
