<script lang="ts">
	// Some explanatory comment text that only takes up room in the script block. Some explana
	// Some explanatory comment text that only takes up room in the script block. Some explan
	// Some explanatory comment te
	let {
		data,
		DEFAULT_SHOT_TAGS,
	}: {
		data: EnrichmentLabPageData;
		DEFAULT_SHOT_TAGS: { value: string; exclusive: boolean; description: string; locked?: boolean }[];
	} = $props();

	// ── Preset / flags ────────────────────────────────────────────────────────

	let files = $state<File[]>([]);
	type FileShotTagEntry = { value: string; source: InferSource; userLocked: boolean };
	const fileShotTagState = new SvelteMap<string, FileShotTagEntry>();
</script>
