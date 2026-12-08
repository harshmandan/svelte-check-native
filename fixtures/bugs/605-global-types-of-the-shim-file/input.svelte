<script lang="ts">
    // `Expand` and `KeysMatching` are never imported: svelte-check's own
    // shim file declares them as globals, so the names resolve.
    type Flat = Expand<{ a: number } & { b: string }>;
    type Numeric = KeysMatching<{ a: number; b: string }, number>;
    let flat: Flat = { a: 1, b: 'x' };
    let key: Numeric = 'a';
    let wrong: Numeric = 'b';
    type Missing = NotDeclaredAnywhere<number>;
    let m: Missing;
</script>

{flat.a}{key}{wrong}{m}
