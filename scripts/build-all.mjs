// Build the release binary for every target listed in targets.mjs. The
// Linux and Windows targets go through cargo-zigbuild (which uses Zig as
// the C linker so we don't need per-platform native toolchains). The
// macOS targets need Apple's SDK, so they use plain cargo and only build
// on a Mac.
//
// Each target's output binary is copied into its corresponding npm
// platform package's bin/ directory under dist-packs/pkgs/, ready for
// `npm pack`. Releases run this once per target in
// .github/workflows/release.yml.
//
// Usage:
//   node scripts/build-all.mjs              # build all targets
//   node scripts/build-all.mjs <triple>     # build just one target
//
// Requires: zig, cargo-zigbuild, and the relevant rustup targets.

import { execSync } from 'node:child_process';
import { copyFileSync, chmodSync, existsSync, mkdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { TARGETS } from './targets.mjs';

const __dirname = dirname(fileURLToPath(import.meta.url));
const repoRoot = join(__dirname, '..');

const requested = process.argv[2];
const list = requested ? TARGETS.filter((t) => t.rustTarget === requested) : TARGETS;
if (requested && list.length === 0) {
  console.error(`unknown target: ${requested}`);
  console.error(`known targets: ${TARGETS.map((t) => t.rustTarget).join(', ')}`);
  process.exit(1);
}

for (const t of list) {
  console.log(`\n=== ${t.rustTarget} → ${t.npmPlatform} ===`);

  const build = t.rustTarget.endsWith('-apple-darwin') ? 'build' : 'zigbuild';
  execSync(`cargo ${build} --locked --release --target ${t.rustTarget} -p svelte-check-native`, {
    cwd: repoRoot,
    stdio: 'inherit',
  });

  const sourceBin = join(repoRoot, 'target', t.rustTarget, 'release', t.binName);
  if (!existsSync(sourceBin)) {
    console.error(`built binary missing at ${sourceBin}`);
    process.exit(1);
  }

  const destDir = join(
    repoRoot,
    'dist-packs',
    'pkgs',
    `svelte-check-native-${t.npmPlatform}`,
    'bin',
  );
  if (!existsSync(destDir)) {
    mkdirSync(destDir, { recursive: true });
  }
  const destBin = join(destDir, t.binName);
  copyFileSync(sourceBin, destBin);
  if (!t.binName.endsWith('.exe')) {
    chmodSync(destBin, 0o755);
  }
  console.log(`copied → ${destBin}`);
}

console.log(`\ndone — built ${list.length} target(s).`);
