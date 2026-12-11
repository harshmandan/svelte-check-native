<script lang="ts">
	let x: number = 1;
	let y: number = 2;
	const n: number = 'x';
</script>

<p>{n}</p>
<input bind:value={x as unknown as string} />
<input bind:value={y satisfies number as unknown} />
<input bind:value={x as number} />
<input bind:value={(y as number)} />
