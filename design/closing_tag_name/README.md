# `closing_tag_name/`

Locks the statement the overlay writes where a component's closing tag
stood.

svelte2tsx moves a component's name into `ensureComponent(Name)` at the
opening tag and writes the name once more at the closing tag
(`htmlxtojsx_v2/nodes/InlineComponent.ts`: "Ensure the end tag is
mapped, too. `</Component>` -> `Component}`"). The second mention is a
bare expression statement, mapped to the name inside `</Name>`. A name
that does not resolve therefore draws its error twice: TS2304 for an
identifier, TS2339 for a missing member of a dotted name. A self-closed
tag has no closing tag and draws one.

```sh
tsc -p design/closing_tag_name/tsconfig.clean.json    # no diagnostics
tsc -p design/closing_tag_name/tsconfig.broken.json   # 3 x TS2304, 2 x TS2339
```

`broken.ts` marks each expected diagnostic. `noUnusedLocals` is on to
show that the bare statement draws nothing of its own.
