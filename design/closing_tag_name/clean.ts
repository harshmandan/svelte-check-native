// `<Known>text</Known>` and `<ui.Known>text</ui.Known>`: the name is
// written again where the closing tag stood. A resolvable name adds no
// diagnostic.
declare class Known {
    constructor(options: { target: any; props: {} });
}
declare const ui: { Known: typeof Known };

async () => {
    {
        const __svn_C_0 = __svn_ensure_component(Known);
        new __svn_C_0({ target: __svn_any(), props: {} });
        Known;
    }
    {
        const __svn_C_1 = __svn_ensure_component(ui.Known);
        new __svn_C_1({ target: __svn_any(), props: {} });
        ui.Known;
    }
};
