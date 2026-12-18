<script lang="ts">
    import Parser from './Parser.svelte';
    let parser: Parser | undefined = $state();
    // Each overload is its own signature on the component's instance.
    function read() {
        const length: number | undefined = parser?.parse('abc');
        const wrong: number | undefined = parser?.parse(1);
        return [length, wrong];
    }
</script>

<Parser bind:this={parser} name="p" />
{read()}
