<script>
  let { c } = $props();
</script>

<div data-v={c ? 123456789012345678901 : 0.1}>t</div>

<style>
  div[data-v="123456789012345680000"] { color: red; }
</style>
