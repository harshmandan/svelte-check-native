<script>
  const sizes = /** @type {const} */ (["s", "m"])
  /** @typedef {{ size: (typeof sizes)[number] }} Opts */
  /** @type {Opts} */
  export let opts = { size: "s" }
</script>

<p>{opts.size}</p>
