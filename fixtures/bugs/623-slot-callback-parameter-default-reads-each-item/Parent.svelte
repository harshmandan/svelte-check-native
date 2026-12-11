<script lang="ts">
  import Child from "./Child.svelte"
</script>

<Child items={["a"]} let:format let:pick>
  <span>{format(1)}{pick({ p: 2 })}</span>
</Child>
