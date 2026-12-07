// Runs the style preprocessors of each component's Svelte config, the
// way svelte-check's language server preprocesses a component before
// compiling it (`svelte.preprocess`), for the CSS the compiler then
// reads. Appended to `load_config.js`, which finds the config of a
// directory as the language server does (`vite.config` plugin options,
// else `svelte.config`).
//
//   node --input-type=module -e <load_config.js + this> <{ explicit }>
//
// stdin: a JSON array of { filename, source, directory }, where
// `directory` is where the component's config is looked up from.
// stdout (after a marker line): a JSON array with, for each, null when
// the component comes out unchanged, { code, mappings } (the whole
// preprocessed component and its source map's mappings), { error }
// with what the language server reads of the error a preprocessor
// threw, or { notRun: true } when it could not be asked.

// `load_config.js` summarises compiler options with this; nothing here
// reads the summary.
function encode() {
    return null;
}

const svelteByPackage = new Map();
async function svelteFor(filename) {
    const compilerPath = createRequire(filename).resolve('svelte/compiler');
    let loading = svelteByPackage.get(compilerPath);
    if (!loading) {
        loading = import(pathToFileURL(compilerPath).href).then(
            (m) => m.preprocess ?? m.default?.preprocess
        );
        svelteByPackage.set(compilerPath, loading);
    }
    return loading;
}

function stylePreprocessors(config) {
    return [config?.preprocess]
        .flat()
        .filter((p) => p && typeof p.style === 'function')
        .map((p) => ({ name: p.name, style: p.style }));
}

let stdin = '';
process.stdin.setEncoding('utf8');
for await (const chunk of process.stdin) stdin += chunk;

const answers = [];
for (const { filename, source, directory } of JSON.parse(stdin)) {
    let loaded;
    try {
        loaded = await loadConfigForDirectory(directory);
    } catch {
        answers.push({ notRun: true });
        continue;
    }
    // A config that failed to load gets an error of its own, which this
    // does not report.
    if (loaded?.error !== undefined) {
        answers.push({ notRun: true });
        continue;
    }
    // No config (the fallback preprocessor touches no styles), or none of
    // its preprocessors handles styles.
    const styles = stylePreprocessors(loaded?.config);
    if (styles.length === 0) {
        answers.push(null);
        continue;
    }
    let preprocess;
    try {
        preprocess = await svelteFor(filename);
    } catch {}
    if (typeof preprocess !== 'function') {
        answers.push({ notRun: true });
        continue;
    }
    try {
        const result = await preprocess(source, styles, { filename });
        answers.push(
            result.code === source
                ? null
                : { code: result.code, mappings: result.map?.mappings ?? '' }
        );
    } catch (e) {
        // What the language server reads of the error.
        const field = (name, type) => (typeof e?.[name] === type ? e[name] : null);
        answers.push({
            error: {
                message: field('message', 'string'),
                formatted: field('formatted', 'string'),
                line: field('line', 'number'),
                column: field('column', 'number'),
                file: field('file', 'string'),
                cannotFindModules:
                    e instanceof Error && e.message.startsWith('Cannot find any of modules'),
            },
        });
    }
}
// A config or preprocessor may print too, and leave handles open (Vite,
// watchers): the answer is the line with the marker, and the process
// exits once it is written.
process.stdout.write('\n\u0001svn-style-preprocess:' + JSON.stringify(answers) + '\n', () =>
    process.exit(0)
);
