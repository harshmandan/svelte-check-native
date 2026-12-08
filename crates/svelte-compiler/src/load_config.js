// The Svelte config the language server uses for a directory: a port of
// `@sveltejs/load-config` and of the language server's `ConfigLoader`
// (`loadConfigForDirectory`), shared by the scripts that load configs.
//
// Expects `process.argv[1]` to be JSON with `explicit` (`--config` and
// the directory it applies below, or null), and the importer to define
// `encode(value, depth)`, which summarises `compilerOptions`.
const fs = await import('node:fs');
const path = await import('node:path');
const { pathToFileURL } = await import('node:url');
const { createRequire } = await import('node:module');

const input = JSON.parse(process.argv[1]);
const explicit = input.explicit;
const nodeRequire = createRequire(path.join(process.cwd(), 'svelte-config-loader.cjs'));
const dynamicImport = (url) => import(url);

const VITE_CONFIG_EXTENSIONS = ['js', 'mjs', 'ts', 'cjs', 'mts', 'cts'];
const SVELTE_CONFIG_EXTENSIONS =
    process.features && 'typescript' in process.features && process.features.typescript
        ? ['js', 'cjs', 'mjs', 'ts', 'mts']
        : ['js', 'cjs', 'mjs'];

const normalize = (p) => p.replace(/\\/g, '/');
function inExplicitScope(p) {
    if (!explicit) return false;
    const root = normalize(explicit.rootDirectory);
    const n = normalize(p);
    return n === root || n.startsWith(root + '/');
}
function findConfigInDirectory(dir, basename, extensions) {
    for (const extension of extensions) {
        const configPath = path.join(dir, `${basename}.${extension}`);
        if (fs.existsSync(configPath)) return configPath;
    }
}
const isViteConfigPath = (p) => /[/\\]vite\.config\.(js|mjs|ts|cjs|mts|cts)$/.test(p);
const isLoadedConfig = (r) => !!r && 'config' in r;

// @sveltejs/load-config
const lcCache = new Map();
function lcLoadConfig(dirOrFile) {
    const resolved = path.resolve(dirOrFile);
    const cached = lcCache.get(resolved);
    if (cached) return cached;
    const loading = isFile(resolved) ? loadConfigFromFile(resolved) : loadConfigFromDirectory(resolved);
    lcCache.set(resolved, loading);
    return loading;
}
function isFile(p) {
    try { return fs.statSync(p).isFile(); } catch { return false; }
}
async function loadConfigFromFile(configFilePath) {
    const root = path.dirname(configFilePath);
    if (/^svelte\.config\./.test(path.basename(configFilePath))) {
        return (await loadSvelteConfig(configFilePath)) ?? undefined;
    }
    const viteResult = await loadSvelteConfigFromVite(root, configFilePath);
    if (viteResult !== undefined) return viteResult;
    return loadSvelteConfig(configFilePath);
}
async function loadConfigFromDirectory(dir) {
    const viteConfigPath = findConfigInDirectory(dir, 'vite.config', VITE_CONFIG_EXTENSIONS);
    let viteError;
    if (viteConfigPath) {
        const result = await loadSvelteConfigFromVite(dir, viteConfigPath);
        if (isLoadedConfig(result)) return result;
        if (result?.error) viteError = result;
    }
    const svelteConfigPath = findConfigInDirectory(dir, 'svelte.config', SVELTE_CONFIG_EXTENSIONS);
    if (!svelteConfigPath) return viteError;
    return (await loadSvelteConfig(svelteConfigPath)) ?? viteError;
}
async function loadSvelteConfigFromVite(root, configFilePath) {
    const vite = await tryImportVite(root);
    if (!vite) return undefined;
    const cwd = process.cwd();
    let changeBack = () => {};
    try {
        process.chdir(root);
        changeBack = () => process.chdir(cwd);
    } catch {}
    try {
        const resolved = await vite.resolveConfig(
            { root, configFile: configFilePath, logLevel: 'error' },
            'build'
        );
        // The files the vite config was bundled from, which a cached
        // answer depends on (Vite loads its bundle from a temporary file).
        const configFileDependencies = resolved.configFileDependencies ?? [];
        const kitOptions = resolved.plugins.find((p) => p.name === 'vite-plugin-sveltekit-setup')
            ?.api?.options;
        if (kitOptions) {
            return { config: kitOptions, configFilePath, configSource: 'vite', configFileDependencies };
        }
        const options = resolved.plugins.find((p) => p.name === 'vite-plugin-svelte:config')?.api
            ?.options;
        if (options) return { config: options, configFilePath, configSource: 'vite', configFileDependencies };
    } catch (error) {
        return { error, configFilePath, configSource: 'vite' };
    } finally {
        changeBack();
    }
}
async function loadSvelteConfig(configFilePath) {
    try {
        const config = (await dynamicImport(pathToFileURL(configFilePath).href))?.default;
        if (!config) {
            throw new Error(
                'Missing exports in the config. Make sure to include "export default config" or "module.exports = config"'
            );
        }
        return { config, configFilePath, configSource: 'svelte' };
    } catch (error) {
        return { error, configFilePath, configSource: 'svelte' };
    }
}
async function tryImportVite(fromPath) {
    for (const packageName of ['vite', 'vite-plus']) {
        const vite = await tryImportPackage(packageName, fromPath);
        if (vite) return vite;
    }
}
async function tryImportPackage(packageName, fromPath) {
    try {
        const importPath = getPackageImportPath(packageName, fromPath);
        if (importPath) return await dynamicImport(pathToFileURL(importPath).href);
    } catch {}
    try {
        const main = nodeRequire.resolve(packageName, { paths: [fromPath] });
        const prev = process.env.VITE_CJS_IGNORE_WARNING;
        process.env.VITE_CJS_IGNORE_WARNING = 'true';
        const result = await dynamicImport(pathToFileURL(main).href);
        process.env.VITE_CJS_IGNORE_WARNING = prev;
        return result;
    } catch {
        return undefined;
    }
}
function getPackageImportPath(packageName, fromPath) {
    const pkgPath = nodeRequire.resolve(`${packageName}/package.json`, { paths: [fromPath] });
    const pkg = JSON.parse(fs.readFileSync(pkgPath, 'utf8'));
    const entry = resolvePackageImportExport(pkg.exports?.['.']);
    if (entry) return path.join(path.dirname(pkgPath), entry);
    const fallback = pkg.module ?? pkg.main;
    return fallback ? path.join(path.dirname(pkgPath), fallback) : undefined;
}
function resolvePackageImportExport(entry) {
    if (typeof entry === 'string') return entry;
    if (!entry || typeof entry !== 'object') return undefined;
    if (typeof entry.import === 'string') return entry.import;
    if (entry.import && typeof entry.import === 'object' && typeof entry.import.default === 'string') {
        return entry.import.default;
    }
    if (typeof entry.default === 'string') return entry.default;
    return undefined;
}

// The language server's ConfigLoader
const configs = new Map();
function searchConfigPathUpwards(p) {
    if (inExplicitScope(p)) return explicit.configPath;
    let currentDir = p;
    let nextDir = path.dirname(p);
    while (currentDir !== nextDir) {
        const configPath =
            findConfigInDirectory(currentDir, 'vite.config', VITE_CONFIG_EXTENSIONS) ??
            findConfigInDirectory(currentDir, 'svelte.config', SVELTE_CONFIG_EXTENSIONS);
        if (configPath) return configPath;
        currentDir = nextDir;
        nextDir = path.dirname(currentDir);
    }
}
function loadAndCacheConfig(configPath, directory) {
    let loading = configs.get(configPath);
    if (!loading) {
        loading = loadConfig(configPath, directory);
        configs.set(configPath, loading);
    }
    return loading;
}
async function loadConfig(configPath, directory) {
    const configDirectory = path.dirname(configPath);
    const isExplicitConfig =
        !!explicit && configPath === explicit.configPath && inExplicitScope(directory);
    const result = await lcLoadConfig(isExplicitConfig ? configPath : configDirectory);
    if (result && 'config' in result) {
        const compilerOptions = result.config.compilerOptions;
        const loaded = {
            file: result.configFilePath,
            options: encode(compilerOptions === undefined ? {} : compilerOptions, 0),
            preprocess: !!result.config.preprocess,
            // Whether any of them has a step for scripts: without one,
            // nothing takes the TypeScript out before the compiler.
            scriptPreprocessor: [result.config.preprocess]
                .flat(Infinity)
                .some((p) => p && typeof p.script === 'function'),
            configFileDependencies: result.configFileDependencies ?? []
        };
        // The config itself, for the preprocessors; never serialized.
        Object.defineProperty(loaded, 'config', { value: result.config, enumerable: false });
        return loaded;
    }
    const configSource = result?.configSource ?? (isViteConfigPath(configPath) ? 'vite' : 'svelte');
    const loadFailed = result?.error !== undefined;
    const error =
        result?.error ??
        new Error(
            configSource === 'vite'
                ? 'No Svelte configuration found in vite config. Is @sveltejs/vite-plugin-svelte configured?'
                : 'No Svelte configuration found'
        );
    if (!loadFailed && configSource === 'vite' && !isExplicitConfig) {
        const parentDirectory = path.dirname(configDirectory);
        const above = parentDirectory !== configDirectory && searchConfigPathUpwards(parentDirectory);
        if (above) return loadAndCacheConfig(above, directory);
        return { file: configPath, fallback: true };
    }
    return { file: result?.configFilePath ?? configPath, source: configSource, error: '' + error };
}
async function loadConfigForDirectory(directory) {
    const configPath = searchConfigPathUpwards(directory);
    if (!configPath) return { fallback: true };
    try {
        return await loadAndCacheConfig(configPath, directory);
    } catch (error) {
        return { file: configPath, error: '' + error };
    }
}
