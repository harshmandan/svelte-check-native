// What the language server makes of each component's Svelte config and
// style preprocessing (`svelte.preprocess`, before it compiles). Appended
// to `load_config.js`, which finds the config of a directory as the
// language server does (`vite.config` plugin options, else
// `svelte.config`).
//
//   node --input-type=module -e <load_config.js + this> <{ explicit }>
//
// stdin: { directories: [dir], components: [{ filename, source, directory }] }
// where a component's `directory` is where its config is looked up from.
//
// stdout, each after a marker of its own:
// - a line once every config is loaded and every style preprocessor has
//   (with `more`, followed by the facts of the directories asked so far)
//   run once, before any component is preprocessed. Loading a config runs
//   its code, and a Vite plugin may write files the program imports; the type check waits for this line, as svelte-check loads
//   the config before it type-checks.
// - then one line with the answer:
// - directories: for each, { configured, styles, config, error, files }
//   (`config` is what the loader found: its file, compiler options and
//   whether it preprocesses, or its error): whether
//   the config sets a `preprocess` of its own (the fallback does not
//   count, as getDiagnostics.ts reads `config.preprocess &&
//   !isFallbackConfig`), whether any style preprocessor runs for its
//   components (without one they all come out unchanged), the "Error in
//   svelte.config.js" message when it failed to load, and the files its
//   answer depends on.
// - components: for each, { outcome, files }: outcome is null when the
//   component comes out unchanged, { code, mappings } (the whole
//   preprocessed component and its source map's mappings), { error } with
//   what the language server reads of the error a preprocessor threw, or
//   { notRun: true } when it could not be asked.
//
// `files` lists every file outside node_modules this process loaded, and
// the dependencies the preprocessors reported: what a cached answer has
// to be checked against. null when they can't be known.

// `load_config.js` summarises compiler options with this: JSON for plain
// values, and `{ $: kind }` for what JSON has no form for.
function encode(value, depth) {
    if (value === undefined) return { $: 'undefined' };
    if (value === null || typeof value === 'boolean' || typeof value === 'string') return value;
    if (typeof value === 'number') return Number.isFinite(value) ? value : { $: 'unknown' };
    if (typeof value === 'function') return { $: 'function' };
    if (Array.isArray(value)) return { $: 'array' };
    if (typeof value === 'object' && depth < 8) {
        return { $: 'object', entries: Object.entries(value).map(([k, v]) => [k, encode(v, depth + 1)]) };
    }
    return { $: 'unknown' };
}

// Every module this process loads, config imports included.
const loadedFiles = new Set();
const { registerHooks } = await import('node:module');
const canRecord = typeof registerHooks === 'function';
if (canRecord) {
    registerHooks({
        load(url, context, nextLoad) {
            if (url.startsWith('file:')) loadedFiles.add(url);
            return nextLoad(url, context);
        },
    });
}
// And every file read through `fs`, which a preprocessor may do without
// listing it in its dependencies (a file it failed on, say).
const readFiles = new Set();
{
    const fsc = nodeRequire('node:fs');
    const recorded = (read) =>
        function (file, ...rest) {
            if (typeof file === 'string' || file instanceof URL) {
                try {
                    readFiles.add(path.resolve(file instanceof URL ? file.pathname : file));
                } catch {}
            }
            return read.call(this, file, ...rest);
        };
    fsc.readFileSync = recorded(fsc.readFileSync);
    fsc.readFile = recorded(fsc.readFile);
    fsc.promises.readFile = recorded(fsc.promises.readFile);
    (await import('node:module')).syncBuiltinESMExports();
}
const outsideNodeModules = (f) =>
    !/[\\/]node_modules[\\/]/.test(f) &&
    // Vite loads a bundled config from a temporary file it then deletes.
    !/\.timestamp-\d+(-[0-9a-f]+)?\.m?js$/.test(f);
// Every file loaded or read so far, outside node_modules; null when the
// loads can't be recorded. Thousands of modules are loaded by the time
// this is asked, so it is worked out once for all the answers.
function filesSoFar() {
    if (!canRecord) return null;
    const out = new Set(readFiles);
    for (const url of loadedFiles) {
        try {
            const file = new URL(url).pathname;
            out.add(process.platform === 'win32' ? decodeURIComponent(file.slice(1)) : decodeURIComponent(file));
        } catch {}
    }
    return [...out].filter(outsideNodeModules);
}
// `loaded` with an answer's own dependencies added.
function withDependencies(loaded, dependencies) {
    const out = new Set(loaded);
    for (const file of dependencies) {
        const resolved = path.resolve(file);
        if (outsideNodeModules(resolved)) out.add(resolved);
    }
    return [...out];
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

function stylePreprocessors(preprocess) {
    return [preprocess]
        .flat()
        .filter((p) => p && typeof p.style === 'function')
        .map((p) => ({ name: p.name, style: p.style }));
}

// ConfigLoader.useFallbackPreprocessor: without a usable config the
// language server preprocesses with svelte-preprocess when the project
// has it.
const fallbackByDirectory = new Map();
function fallbackPreprocess(directory) {
    if (fallbackByDirectory.has(directory)) return fallbackByDirectory.get(directory);
    let preprocess = undefined;
    try {
        const main = createRequire(path.join(directory, 'noop.js')).resolve('svelte-preprocess');
        const loaded = createRequire(main)(main);
        const sveltePreprocess = loaded.default ?? loaded.sveltePreprocess ?? loaded;
        preprocess = sveltePreprocess({
            typescript: {
                transpileOnly: true,
                compilerOptions: { sourceMap: true, inlineSourceMap: false },
            },
        });
    } catch {}
    fallbackByDirectory.set(directory, preprocess);
    return preprocess;
}

// What the language server works with for a directory: the config's own
// preprocess, or the fallback's; and the error when the config failed.
const factsByDirectory = new Map();
async function facts(directory) {
    if (factsByDirectory.has(directory)) return factsByDirectory.get(directory);
    let loaded;
    try {
        loaded = await loadConfigForDirectory(directory);
    } catch (e) {
        loaded = { error: '' + e };
    }
    let result;
    if (loaded?.error !== undefined) {
        const file = loaded.source === 'vite' ? 'vite.config' : 'svelte.config.js';
        result = {
            configured: false,
            error: `Error in ${file}\n\n${loaded.error}`,
            preprocess: fallbackPreprocess(directory),
        };
    } else if (loaded?.fallback) {
        result = { configured: false, error: null, preprocess: fallbackPreprocess(directory) };
    } else {
        result = {
            configured: !!loaded?.config?.preprocess,
            error: null,
            preprocess: loaded?.config?.preprocess,
        };
    }
    // What the loader found, for a caller that reads the config's
    // compiler options (the config object itself stays here).
    result.config = loaded ?? null;
    result.dependencies = [
        ...(loaded?.file ? [loaded.file] : []),
        ...(loaded?.configFileDependencies ?? []),
    ];
    factsByDirectory.set(directory, result);
    return result;
}

// The style preprocessors run for a directory's components. A config
// that failed to load has none: its components get that error alone.
function stylesFor(f) {
    return f.error === null ? stylePreprocessors(f.preprocess) : [];
}

// A request is one line of JSON on stdin: `{ directories, components }`.
// With `more: true` a second one follows, which the caller writes once
// it has read the facts of the first one's directories from the line
// that says the configs are loaded.
const lines = (await import('node:readline'))
    .createInterface({ input: process.stdin, crlfDelay: Infinity })
    [Symbol.asyncIterator]();
async function nextRequest() {
    const { value, done } = await lines.next();
    return done ? null : JSON.parse(value);
}

const warmed = new Set();
// Loads the config of every directory a request names. A style
// preprocessor may load more of the project's config the first time it
// runs: `vitePreprocess` resolves the Vite config then, plugins and all,
// unless the Svelte plugin already did. Each one that is about to run is
// run once on an empty plain style first, so that load is over too.
async function loadConfigs(asked) {
    for (const { directory } of [
        ...asked.directories.map((directory) => ({ directory })),
        ...asked.components,
    ]) {
        await facts(directory);
    }
    for (const { filename, directory } of asked.components) {
        for (const { style } of stylesFor(await facts(directory))) {
            if (warmed.has(style)) continue;
            warmed.add(style);
            try {
                await style({ content: '', attributes: {}, markup: '<style></style>', filename });
            } catch {}
        }
    }
}
// Every `.svelte` file below a directory, `node_modules` and dot
// directories left out.
function svelteFilesBelow(directory, found = []) {
    let entries = [];
    try {
        entries = fs.readdirSync(directory, { withFileTypes: true });
    } catch {}
    for (const entry of entries) {
        if (entry.name === 'node_modules' || entry.name.startsWith('.')) continue;
        const full = path.join(directory, entry.name);
        if (entry.isDirectory()) svelteFilesBelow(full, found);
        else if (entry.name.endsWith('.svelte')) found.push(full);
    }
    return found;
}
// The `.svelte` files of the installed packages that ship Svelte
// components (they depend on `svelte`, or have a `svelte` entry), in
// every `node_modules` from a directory upwards: a program can include
// those too.
function svelteFilesOfPackages(directory) {
    const found = [];
    const seen = new Set();
    const packageOf = (dir) => {
        let real;
        try {
            real = fs.realpathSync(dir);
        } catch {
            return;
        }
        if (seen.has(real)) return;
        seen.add(real);
        let manifest;
        try {
            manifest = JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8'));
        } catch {
            return;
        }
        const ships =
            manifest.svelte !== undefined ||
            manifest.peerDependencies?.svelte !== undefined ||
            manifest.dependencies?.svelte !== undefined;
        // Under the path the program reads them from, not the store's.
        if (ships) svelteFilesBelow(dir, found);
    };
    for (let dir = directory; ; dir = path.dirname(dir)) {
        const modules = path.join(dir, 'node_modules');
        let entries = [];
        try {
            entries = fs.readdirSync(modules, { withFileTypes: true });
        } catch {}
        for (const entry of entries) {
            if (entry.name.startsWith('.')) continue;
            const full = path.join(modules, entry.name);
            if (entry.name.startsWith('@')) {
                let scoped = [];
                try {
                    scoped = fs.readdirSync(full);
                } catch {}
                for (const name of scoped) packageOf(path.join(full, name));
            } else {
                packageOf(full);
            }
        }
        if (dir === path.dirname(dir)) break;
    }
    return found;
}
// `compilerOptions.customElement` may be a function of the file name
// (Svelte 5), which svelte-check's content mapper asks for each
// component it converts when `accessors` is not set. The function
// cannot leave this process, so it is asked here for every component
// below the directory and in the installed component packages, and the
// ones it says yes for are listed. The answer depends on which files
// exist, so it is not kept between runs.
function customElementFiles(directory, f) {
    const options = f.config?.config?.compilerOptions;
    if (typeof options?.accessors === 'boolean' || typeof options?.customElement !== 'function') {
        return null;
    }
    return [...svelteFilesBelow(directory), ...svelteFilesOfPackages(directory)].filter((filename) => {
        try {
            return !!options.customElement({ filename });
        } catch {
            return false;
        }
    });
}
async function directoryFacts(asked) {
    const found = [];
    for (const directory of asked) {
        const f = await facts(directory);
        const perFile = customElementFiles(directory, f);
        found.push({
            configured: f.configured,
            styles: stylesFor(f).length > 0,
            config: f.config,
            customElementFiles: perFile ?? [],
            uncacheable: perFile !== null,
            error: f.error,
            dependencies: f.dependencies,
        });
    }
    return found;
}

const request = await nextRequest();
await loadConfigs(request);
const directories = await directoryFacts(request.directories);
process.stdout.write(
    '\n\u0001svn-configs-loaded' +
        (request.more
            ? ':' +
              JSON.stringify(directories.map(({ dependencies, uncacheable, ...known }) => known))
            : '') +
        '\n'
);
if (request.more) {
    const second = (await nextRequest()) ?? { directories: [], components: [] };
    await loadConfigs(second);
    directories.push(...(await directoryFacts(second.directories)));
    request.components = [...request.components, ...second.components];
}

const components = [];
for (const { filename, source, directory } of request.components) {
    const f = await facts(directory);
    const dependencies = [...f.dependencies];
    const styles = stylesFor(f);
    if (styles.length === 0) {
        components.push({ outcome: null, dependencies });
        continue;
    }
    let preprocess;
    try {
        preprocess = await svelteFor(filename);
    } catch {}
    if (typeof preprocess !== 'function') {
        components.push({ outcome: { notRun: true }, dependencies });
        continue;
    }
    try {
        const result = await preprocess(source, styles, { filename });
        dependencies.push(...(result.dependencies ?? []).map((d) => '' + d));
        components.push({
            outcome:
                result.code === source
                    ? null
                    : { code: result.code, mappings: result.map?.mappings ?? '' },
            dependencies,
        });
    } catch (e) {
        // What the language server reads of the error.
        const field = (name, type) => (typeof e?.[name] === type ? e[name] : null);
        components.push({
            outcome: {
                error: {
                    message: field('message', 'string'),
                    formatted: field('formatted', 'string'),
                    line: field('line', 'number'),
                    column: field('column', 'number'),
                    file: field('file', 'string'),
                    cannotFindModules:
                        e instanceof Error && e.message.startsWith('Cannot find any of modules'),
                },
            },
            dependencies,
        });
    }
}
// Every file loaded by the end, for each answer: an import may come in
// through any of them.
const all = filesSoFar();
for (const d of directories) {
    d.files = d.uncacheable ? null : all && withDependencies(all, d.dependencies);
}
for (const c of components) c.files = all && withDependencies(all, c.dependencies);
for (const d of directories) {
    delete d.dependencies;
    delete d.uncacheable;
}
for (const c of components) delete c.dependencies;

// A config or preprocessor may print too, and leave handles open (Vite,
// watchers): the answer is the line with the marker, and the process
// exits once it is written.
process.stdout.write(
    '\n\u0001svn-style-preprocess:' + JSON.stringify({ directories, components }) + '\n',
    () => process.exit(0)
);
