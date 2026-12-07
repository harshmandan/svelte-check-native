# Experimental TypeScript 7 mode

svelte-check's TypeScript 7 mode lets TypeScript 7.1 read Svelte files itself, through a content mapper, instead of type-checking generated files. Our Rust emitter is the content mapper. Like svelte-check's, the mode is experimental and still being ported.

It turns on by itself when TypeScript 7.1 or higher (the release candidate included) is installed as `typescript`:

```sh
npm install -D svelte-check-native typescript@rc
```

With TypeScript 5 or 6 as `typescript` and TypeScript 7.1 as `@typescript/native`, select it with `--experimental-ts7`.

The tsconfig that includes your Svelte files needs a `contentMappers` entry, at the top level next to `compilerOptions`:

```json
{
  "compilerOptions": {},
  "contentMappers": [{ "package": "@sveltejs/ts-content-mapper", "extensions": [".svelte"] }]
}
```

The checker uses its own mapper in place of that package, so you don't need to install it (svelte-check itself needs it installed). The mode supports Svelte 5 only.
