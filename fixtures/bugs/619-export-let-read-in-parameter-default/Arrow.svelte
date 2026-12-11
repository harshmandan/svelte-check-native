<script lang="ts">
  export let flag: boolean = true
  const save = async (x = flag) => { return x }
</script>

<button on:click={() => save()}>go</button>
