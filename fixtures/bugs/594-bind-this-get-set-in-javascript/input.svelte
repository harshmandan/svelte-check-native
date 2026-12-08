<script>
    /** @type {HTMLDivElement | null} */
    let box = $state(null);
    /** @type {number} */
    let count = $state(0);
</script>

<div bind:this={() => box, (el) => (box = el)}>{count}</div>
<div bind:this={() => box, (/** @type {number} */ n) => (count = n)}></div>
