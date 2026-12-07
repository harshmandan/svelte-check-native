// Runs a Svelte config's style preprocessors over components, the way
// svelte-check's language server preprocesses them before compiling
// (`svelte.preprocess`), for the CSS the compiler then reads.
//
//   node preprocess.mjs <svelte config>
//
// Runs in the config's directory. stdin: a JSON array of
// { filename, source }. stdout: a JSON array with, for each, null when
// the component comes out unchanged, { code, mappings } (the whole
// preprocessed component and its source map's mappings), or
// { error } with what the language server reads of the error a
// preprocessor threw. `null` alone when the config or
// `svelte/compiler` cannot be loaded.

import { createRequire } from 'node:module'
import { dirname, join } from 'node:path'
import { pathToFileURL } from 'node:url'

const configPath = process.argv[2]
let preprocess = null
let styles = []
try {
  const require = createRequire(join(dirname(configPath), 'package.json'))
  const svelte = await import(pathToFileURL(require.resolve('svelte/compiler')).href)
  preprocess = svelte.preprocess ?? svelte.default?.preprocess
  const config = (await import(pathToFileURL(configPath).href)).default
  styles = [config?.preprocess]
    .flat()
    .filter((p) => p && typeof p.style === 'function')
    .map((p) => ({ name: p.name, style: p.style }))
} catch {
  preprocess = null
}

let input = ''
process.stdin.setEncoding('utf8')
for await (const chunk of process.stdin) input += chunk

let body = 'null'
if (typeof preprocess === 'function') {
  const out = []
  for (const { filename, source } of JSON.parse(input)) {
    if (styles.length === 0) {
      out.push(null)
      continue
    }
    try {
      const result = await preprocess(source, styles, { filename })
      out.push(
        result.code === source
          ? null
          : { code: result.code, mappings: result.map?.mappings ?? '' },
      )
    } catch (e) {
      // What the language server reads of the error.
      const field = (name, type) => (typeof e?.[name] === type ? e[name] : null)
      out.push({
        error: {
          message: field('message', 'string'),
          formatted: field('formatted', 'string'),
          line: field('line', 'number'),
          column: field('column', 'number'),
          file: field('file', 'string'),
          cannotFindModules:
            e instanceof Error && e.message.startsWith('Cannot find any of modules'),
        },
      })
    }
  }
  body = JSON.stringify(out)
}
// Exit once the answer is written: a preprocessor may leave handles
// open (Vite's config, watchers), and a pipe write may still be pending.
process.stdout.write(body, () => process.exit(0))
