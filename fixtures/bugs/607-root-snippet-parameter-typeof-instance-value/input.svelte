<script lang="ts" module>
    export type Endpoint = { name: string };
</script>

<script lang="ts">
    let { start }: { start: Endpoint } = $props();

    function parts(endpoint: Endpoint) {
        return { label: endpoint.name, length: endpoint.name.length };
    }
</script>

{#snippet side(endpoint: Endpoint, p: ReturnType<typeof parts>)}
    <p>{endpoint.name}: {p.label} {p.nope}</p>
{/snippet}

{@render side(start, parts(start))}
