<script lang="ts">
    import Outer from './Outer.svelte';
    import Slotted from './Slotted.svelte';
</script>

<Outer>
    {#snippet children()}
        <Slotted value={1} let:value={shown}>{shown.toFixed()}</Slotted>
    {/snippet}
</Outer>
