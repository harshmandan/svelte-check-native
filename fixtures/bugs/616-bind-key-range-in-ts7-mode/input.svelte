<script lang="ts">
	let count = $state(0);
</script>

<input bind:checked={count} type="checkbox" />
<details bind:open={count}>text</details>
