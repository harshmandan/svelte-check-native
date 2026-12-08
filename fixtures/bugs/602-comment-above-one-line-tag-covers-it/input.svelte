<script lang="ts">
    import Child from './Child.svelte';
    let flag = true;
</script>

{/* @ts-expect-error a boolean has no such property */ null}
<div title="a" dir={flag.nope}></div>

{/* @ts-expect-error nothing wrong on the next line */ null}
<div title="a"></div>

{/* @ts-expect-error the error is on the tag's second line */ null}
<div
    title={flag.nope}
></div>

{/* @ts-expect-error count is a number */ null}
<Child count="x" />

{/* @ts-expect-error unknown component */ null}
<Missing count={1} />
