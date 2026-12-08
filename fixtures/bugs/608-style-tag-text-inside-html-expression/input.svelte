<script lang="ts">
    let css;
    $: css = 'color: red';
    let other;
    $: other = 'x';
</script>

<svelte:head>
    {@html `<style>:root {${css}}</style>`}
    {@html `<p>${other}</p>`}
</svelte:head>
