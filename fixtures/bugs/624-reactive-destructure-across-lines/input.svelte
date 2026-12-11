<script lang="ts">
  let page = { params: { a: "x", b: "y" } };
  let vis: { meta?: { name: string } }[] = [];

  $: ({
    params: { a, b },
  } = page);
  $: n1 = vis[0].meta.name;

  $:
    ({ params: { a: c } } =
      page);
  $: n2 = vis[0].meta.name;

  let d = "";
  $: ({
    params: { a: d, b: e },
  } = page);
  $: n3 = vis[0].meta.name;
</script>

<p>{a}{b}{c}{d}{e}{n1}{n2}{n3}</p>
