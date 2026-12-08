<script lang="ts">
    export let a = 1;
    export let b = 2;

    $: total =
        a + b;

    $: ({ x, y } =
        { x: a, y: b });

    let later = 0;
    $: later =
        total
        + x + y;

    function handle(step) {
        return step;
    }
</script>

<p>{total}{later}{handle(1)}</p>
