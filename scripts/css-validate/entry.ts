// svelte-check's `css` diagnostics: what svelte-language-server's CSS
// plugin reports for a component (CSSPlugin.getDiagnostics), run on the
// plugin's own code. The style tag is found by the language server's
// HTML parse (extractStyleTag), the stylesheet read by CSSDocument and
// checked by the services svelte-check creates (createLanguageServices),
// and each range mapped back into the component as the plugin maps it.
//
// stdin: a JSON array of { text, defaultStyleLanguage }.
// stdout (after a marker line): for each, an array of
// { severity, code, message, source, range } with 0-based UTF-16
// line/character positions in the component.

import { extractStyleTag, TagInformation } from '../../language-tools/packages/language-server/src/lib/documents/utils';
import { ReadableDocument } from '../../language-tools/packages/language-server/src/lib/documents/DocumentBase';
import { mapObjWithRangeToOriginal } from '../../language-tools/packages/language-server/src/lib/documents/DocumentMapper';
import { CSSDocument } from '../../language-tools/packages/language-server/src/plugins/css/CSSDocument';
import {
    createLanguageServices,
    getLanguage,
    getLanguageService
} from '../../language-tools/packages/language-server/src/plugins/css/service';

// What CSSDocument reads of the component's document.
class Component extends ReadableDocument {
    languageId = 'svelte';
    constructor(private readonly text: string) {
        super();
    }
    getText() {
        return this.text;
    }
    getURL() {
        return 'file:///component.svelte';
    }
    getFilePath() {
        return null;
    }
}

// Document.addDefaultLanguage: a `<style>` naming no language takes the
// one svelte-preprocess (v4) declares in `defaultLanguages.style`.
function addDefaultLanguage(tagInfo: TagInformation | null, defaultLang: string | null) {
    if (tagInfo && defaultLang && !tagInfo.attributes.lang && !tagInfo.attributes.type) {
        tagInfo.attributes.lang = defaultLang;
    }
    return tagInfo;
}

// CSSPlugin.ts, which does not export them.
function shouldExcludeValidation(kind?: string) {
    switch (kind) {
        case 'postcss':
        case 'sass':
        case 'stylus':
        case 'styl':
            return true;
        default:
            return false;
    }
}
function extractLanguage(document: { languageId: string }): string {
    const lang = document.languageId;
    return lang.replace(/^text\//, '');
}

// svelte-check.ts: no settings besides the file system provider, which
// validation does not read.
const services = createLanguageServices();
for (const kind of ['css', 'scss', 'less'] as const) {
    services[kind].configure(undefined);
}

function diagnostics(text: string, defaultStyleLanguage: string | null) {
    const parent = new Component(text);
    const styleInfo = addDefaultLanguage(extractStyleTag(text), defaultStyleLanguage);
    // Without a style tag CSSDocument reads an empty stylesheet.
    const cssDocument = new CSSDocument(parent as any, services, styleInfo ?? undefined);
    const kind = extractLanguage(cssDocument);
    if (shouldExcludeValidation(kind)) {
        return [];
    }
    return getLanguageService(services, kind)
        .doValidation(cssDocument, cssDocument.stylesheet)
        .map((diagnostic) => ({ ...diagnostic, source: getLanguage(kind) }))
        .map((diagnostic) => mapObjWithRangeToOriginal(cssDocument, diagnostic))
        .map(({ severity, code, message, source, range }) => ({
            severity,
            code,
            message,
            source,
            range
        }));
}

let stdin = '';
process.stdin.setEncoding('utf8');
for await (const chunk of process.stdin) stdin += chunk;

const answers = (JSON.parse(stdin) as { text: string; defaultStyleLanguage: string | null }[]).map(
    ({ text, defaultStyleLanguage }) => {
        try {
            return diagnostics(text, defaultStyleLanguage);
        } catch {
            return null;
        }
    }
);
process.stdout.write('\n\u0001svn-css-validate:' + JSON.stringify(answers) + '\n');
