<script lang="ts">
    function fade(_n: Element, _p: { duration: number }) { return {}; }
    function act(_n: Element, _p: number) {}
    let v = $state(0);
</script>

<div
    // @ts-expect-error
    transition:fade={{ duration: 'x' }}
>hi</div>
<div
    // @ts-expect-error
    use:act={'s'}
>hi</div>
<div
    // @ts-expect-error
    animate:fade={{ duration: 'x' }}
>hi</div>
<input
    // @ts-expect-error
    bind:value={v}
/>
<div
    // @ts-expect-error
    in:fade={{ duration: 1 }}
>ok</div>
