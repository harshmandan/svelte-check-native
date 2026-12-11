//! `a11y_consider_explicit_label` on a `<button>` / `<a>` whose content
//! is a dynamic component. The compiler only looks inside
//! `<svelte:element>`; any other `<svelte:…>` child (a
//! `<svelte:component>`, `<svelte:self>`) is assumed to render content,
//! like a component, so the control needs no label.

use std::path::Path;

fn positions(source: &str) -> Vec<(u32, u32)> {
    let mut v: Vec<(u32, u32)> = svn_lint::lint_file(
        source,
        Path::new("t.svelte"),
        Some(true),
        svn_lint::CompatFeatures::MODERN,
    )
    .into_iter()
    .filter(|w| w.code == svn_lint::Code::a11y_consider_explicit_label)
    .map(|w| (w.start_line, w.start_column))
    .collect();
    v.sort();
    v
}

#[test]
fn a_dynamic_component_is_content() {
    let src = "\
<script>
  import Eye from './Eye.svelte';
  let x = true;
</script>

<button onclick={() => {}}>
  <svelte:component this={x ? Eye : Eye} size=\"18px\" />
</button>
<button onclick={() => {}}>
  <svelte:element this=\"span\"></svelte:element>
</button>
<button onclick={() => {}}></button>
";
    // The compiler's positions for this source: the empty
    // `<svelte:element>` and the empty button.
    assert_eq!(positions(src), vec![(9, 0), (12, 0)]);
}
