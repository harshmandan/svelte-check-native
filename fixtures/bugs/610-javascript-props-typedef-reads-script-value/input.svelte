<script>
    const defaultValue = {
        url: ''
    };

    let { value = $bindable(defaultValue), onsave } = $props();
    onsave(value.url, value.nope);
</script>

<p>{value.url}</p>
