//! `state_referenced_locally` on the object of a member write
//! (`obj.x = …`, `obj[k] = …`, `obj.x++`). The object is one reference
//! to the compiler, so a reassigned `$state` read there at the top
//! level warns once per write, not once per way the walker reached it.

use std::path::Path;

fn positions(source: &str) -> Vec<(u32, u32)> {
    let mut v: Vec<(u32, u32)> = svn_lint::lint_file(
        source,
        Path::new("t.svelte"),
        Some(true),
        svn_lint::CompatFeatures::MODERN,
    )
    .into_iter()
    .filter(|w| w.code == svn_lint::Code::state_referenced_locally)
    .map(|w| (w.start_line, w.start_column))
    .collect();
    v.sort();
    v
}

#[test]
fn each_member_write_warns_once() {
    let src = "\
<script>
  let obj = $state({ a: { b: false }, c: 1 });
  obj.a.b = true;
  obj.c = 2;
  obj['c'] = 3;
  obj.c++;
  obj.a['b'] = false;
  const reset = () => { obj = { a: { b: false }, c: 1 }; };
</script>

<button onclick={reset}>{obj.c}</button>
";
    // The compiler's positions for this source.
    assert_eq!(positions(src), vec![(3, 2), (4, 2), (5, 2), (6, 2), (7, 2)]);
}

#[test]
fn member_write_inside_an_if_warns_once() {
    let src = "\
<script>
  let { flag } = $props();
  let config = $state({ t: { enabled: false } });
  if (flag) {
    config.t.enabled = true;
  }
  const reset = () => { config = { t: { enabled: false } }; };
</script>

<button onclick={reset}>{config.t.enabled}</button>
";
    assert_eq!(positions(src), vec![(4, 6), (5, 4)]);
}
