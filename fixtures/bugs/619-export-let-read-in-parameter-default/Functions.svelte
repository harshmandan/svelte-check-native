<script>
  export let flag = true
  const save = (x = flag) => x
  function other(y = flag) { return y }
</script>

<button on:click={() => save(other())}>go</button>
