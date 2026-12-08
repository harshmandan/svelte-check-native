<script lang="ts">
    import Child from './Child.svelte';
    let a: { hello(): string } | undefined = $state();
    let b: { nope(): void } | undefined = $state();
    let c: Child | undefined = $state();
</script>

<Child bind:this={a as Child} />
<Child bind:this={b as Child} />
<Child bind:this={c!} />
<Child bind:this={c satisfies Child | undefined} />
{a?.hello()}{b?.nope()}{c?.hello()}
