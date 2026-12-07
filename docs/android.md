# Android (Termux)

`svelte-check-native`'s `linux-arm64` binary is static, so it installs
and runs on Android too. TypeScript 7 doesn't publish an Android
build, so npm skips its native compiler there. Its `linux-arm64` build
runs fine on Android; install it explicitly:

```sh
npm i -D --force @typescript/typescript-linux-arm64@<your typescript version>
```

Or point `TSGO_BIN` at any Linux arm64 `tsc`/`tsgo` binary.
