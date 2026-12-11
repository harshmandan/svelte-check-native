<script lang="ts">
  import Child from "./Child.svelte"
</script>

<Child items={["a"]} let:join let:first>
  <span>{join(1, 2)}{join("x")}{first("y")}</span>
  <input type="checkbox" checked={first(true)} />
</Child>
