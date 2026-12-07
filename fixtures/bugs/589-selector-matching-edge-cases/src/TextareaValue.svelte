<script>
  let v = 'a';
  let c = 'x';
</script>

<textarea>{v}</textarea>
<textarea class="t">a{c}</textarea>

<style>
  textarea[value] { color: red; }
  .t[value="b"] { color: blue; }
</style>
