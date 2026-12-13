<script lang="ts">
  let {
    label,
    count,
  }: {
    label: string;
    count: { value: number; description: string; exclusive: boolean; locked?: boolean }[];
  } = $props();

  // a comment between the props and what moves to module scope

  type Entry = { value: string; source: MissingType };

  import { missing } from "./missing";

  const entries: Entry[] = [];
</script>

{label}{count.length}{entries.length}{missing}
