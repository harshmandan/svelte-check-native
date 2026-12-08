<script lang="ts">
    let count = $state(0) as number;
    let other = $state(0)!;
    console.log(count, other);
</script>

<p>{count}{other}</p>
