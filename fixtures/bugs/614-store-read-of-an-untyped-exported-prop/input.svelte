<script lang="ts">
    export let user;
    export let typed: import('svelte/store').Readable<{ id: number }>;

    function describe() {
        return $user?._id === 1 ? $typed.id : $typed.nope;
    }
</script>

<p>{describe()}</p>
