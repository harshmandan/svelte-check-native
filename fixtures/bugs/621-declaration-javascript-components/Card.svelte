<script>
  const kinds = /** @type {const} */ (["a", "b"])
  /** @typedef {{ title: string, kind: (typeof kinds)[number] }} CardProps */
  /** @type {CardProps} */
  let { title, kind } = $props()
</script>

<h2 class={kind}>{title}</h2>
