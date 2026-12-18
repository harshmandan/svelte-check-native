<script lang="ts">
    let { name }: { name: string } = $props();
    export function parse(x: string): number;
    export function parse(x: number): string;
    export function parse(x: string | number): string | number {
        return typeof x === 'string' ? x.length : String(x);
    }
</script>

<p>{name}</p>
