<script lang="ts">
  export let outer: Promise<{ name: string }>;
  export let inner: Promise<number>;
</script>

{#await outer}
  {#await inner}
    <p>waiting</p>
  {:then n}
    <p>{n}</p>
  {/await}
{:then s}
  <slot foo={s} />
{/await}
