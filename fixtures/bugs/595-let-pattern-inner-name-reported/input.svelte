<script lang="ts">
    import Inner from './Inner.svelte';
</script>

<Inner let:item={{ a, missing }}>
    {a}{missing}
</Inner>
