# LS diagnostic fixture skips (default mode)

One JSON file per fixture whose diagnostics we deliberately don't match
with what upstream `svelte-check --tsgo` reports for it (`../upstream/`).
The runner (`../run.cjs`) reads this directory through `SKIPS_DIR`; a
skipped fixture that starts matching fails the suite as stale, so remove
its file then.

```json
{
  "fixture": "fixtures/invalid-import",
  "reason": "why we differ from svelte-check --tsgo here"
}
```

A skip is for a decided difference only: a TSGO-ENHANCEMENT (the default
svelte-check engine's behaviour, see `crates/enhance`), or the recorded
upstream release predating an upstream fix our pin already has. A
difference from the language server's own expectation files is not a
skip: those files aren't what the suite compares with.
