<script lang="ts">
    export let item: { a: boolean; b: string } = { a: true, b: '' };
</script>

<slot {item} />
