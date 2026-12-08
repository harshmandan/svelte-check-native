<script lang="ts">
    import Child from './Child.svelte';
    const on = () => {};
</script>

<Child on:asserted={on} on:optional={on} on:method={on} on:ternary={on} on:template={on} on:alias={on} on:nope={on} />
