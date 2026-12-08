<script lang="ts" strictEvents>
    import { createEventDispatcher } from 'svelte';
    const dispatch = createEventDispatcher();
    const maybe: typeof dispatch | undefined = dispatch;
    function a() {
        return dispatch('asserted') as boolean;
    }
    function b() {
        dispatch?.('optional');
        maybe?.('alias');
    }
    class Holder {
        fire() {
            dispatch('method');
        }
    }
    const pick = true ? dispatch('ternary') : null;
    a();
    b();
    new Holder().fire();
    void pick;
</script>

<button on:click={() => dispatch('template')}>x</button>
