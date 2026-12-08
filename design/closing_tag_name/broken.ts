// `<Missing>text</Missing>` and `<ui.Nope>text</ui.Nope>`: one error at
// the opening tag's name and one at the closing tag's, as svelte-check
// reports them. A self-closed `<Missing />` has no closing tag and gets
// one.
declare const ui: { Known: any };

async () => {
    {
        const __svn_C_0 = __svn_ensure_component(Missing); // TS2304 (opening tag)
        new __svn_C_0({ target: __svn_any(), props: {} });
        Missing; // TS2304 (closing tag)
    }
    {
        const __svn_C_1 = __svn_ensure_component(ui.Nope); // TS2339 (opening tag)
        new __svn_C_1({ target: __svn_any(), props: {} });
        ui.Nope; // TS2339 (closing tag)
    }
    {
        const __svn_C_2 = __svn_ensure_component(Missing); // TS2304, self-closed
        new __svn_C_2({ target: __svn_any(), props: {} });
    }
};
