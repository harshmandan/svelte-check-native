// Publish every npm package — platform packages first, then the wrapper.
//
// Order matters: the main `svelte-check-native` package pins each
// platform package as an exact-version `optionalDependencies` entry, so
// the platforms have to exist on the registry before the wrapper is
// published. Otherwise `npm install svelte-check-native` succeeds but
// the runtime `require.resolve` of the platform-specific binary fails.
//
// Fails fast: if any single `npm publish` call exits non-zero, the
// script aborts. That leaves the registry in a partial state but
// surfaces the problem immediately — better than silently continuing.
//
// Publishes the tarballs `pack-all.mjs` wrote to dist-packs/, so what
// reaches the registry is byte-for-byte what was smoke-tested and what
// the release's checksums describe.
//
//   node scripts/publish-all.mjs              # only in .github/workflows/release.yml
//   node scripts/publish-all.mjs --dry-run    # validate, no registry write
//
// A real publish runs only in GitHub Actions: npm authenticates the job
// through trusted publishing, and adds provenance naming the run and
// commit. A package published from a laptop would have neither.

import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { basename, dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { TARGETS } from './targets.mjs';

const __dirname = dirname(fileURLToPath(import.meta.url));
const repoRoot = join(__dirname, '..');
const dryRun = process.argv.includes('--dry-run');

if (!dryRun && process.env.GITHUB_ACTIONS !== 'true') {
  console.error('releases are published by CI: gh workflow run release.yml -f publish=true');
  process.exit(1);
}

const pkgsRoot = join(repoRoot, 'dist-packs', 'pkgs');
const wrapperDir = join(pkgsRoot, 'svelte-check-native');
const platformDirs = TARGETS.map((t) =>
  join(pkgsRoot, `svelte-check-native-${t.npmPlatform}`),
);

// Sanity: all six packages must be pinned to the same version. If the
// main package's optionalDependencies disagree with any platform
// package's own version, the wrapper will install but fail at runtime.
// Catch it locally before the registry sees a mismatched set.
const wrapperPkg = JSON.parse(readFileSync(join(wrapperDir, 'package.json'), 'utf8'));
const targetVersion = wrapperPkg.version;
if (!targetVersion) {
  console.error(`wrapper package.json missing "version" at ${wrapperDir}`);
  process.exit(1);
}
for (const dir of platformDirs) {
  const pkg = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
  if (pkg.version !== targetVersion) {
    console.error(
      `version mismatch: wrapper=${targetVersion}, ${pkg.name}=${pkg.version} (${dir})`,
    );
    process.exit(1);
  }
  const pinned = wrapperPkg.optionalDependencies?.[pkg.name];
  if (pinned !== targetVersion) {
    console.error(
      `wrapper's optionalDependencies.${pkg.name} = ${pinned}, expected ${targetVersion}`,
    );
    process.exit(1);
  }
}

const tarballFor = (dir) =>
  join(repoRoot, 'dist-packs', `${basename(dir)}-${targetVersion}.tgz`);

// Check all six up front, so a missing one can't leave a half-published set.
for (const dir of [...platformDirs, wrapperDir]) {
  if (!existsSync(tarballFor(dir))) {
    console.error(`missing ${tarballFor(dir)}; run 'npm run pack:all' first`);
    process.exit(1);
  }
}

function alreadyPublished(dir) {
  // A partial run leaves earlier packages live on the registry; npm
  // refuses to publish over an existing version, so a plain re-run
  // would die on the first already-published package and never reach
  // the stragglers. Skip any package whose target version is already
  // live — this makes the script resumable after a mid-run failure.
  const pkg = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
  const result = spawnSync('npm', ['view', `${pkg.name}@${pkg.version}`, 'version'], {
    encoding: 'utf8',
  });
  return result.status === 0 && result.stdout.trim() === pkg.version;
}

function publish(dir) {
  const name = basename(dir);
  // npm refuses a live version even in a dry run.
  if (alreadyPublished(dir)) {
    console.log(`\n--- ${name} already live at the target version; skipping`);
    return;
  }
  const header = dryRun ? `--- (dry-run) ${name}` : `--- publishing ${name}`;
  console.log(`\n${header}`);
  const args = ['publish', tarballFor(dir), '--access', 'public'];
  if (dryRun) args.push('--dry-run');
  const result = spawnSync('npm', args, { cwd: repoRoot, stdio: 'inherit' });
  if (result.status !== 0) {
    console.error(`\nnpm publish failed in ${dir} with exit code ${result.status}.`);
    if (!dryRun) {
      console.error(
        'Any earlier platform packages that already published are now live; ' +
          'the wrapper package has NOT been published. Re-run the failed job after ' +
          'resolving the failure to finish the release.',
      );
    }
    process.exit(result.status ?? 1);
  }
}

// Platforms first, wrapper last — enforced order.
for (const dir of platformDirs) {
  publish(dir);
}
publish(wrapperDir);

console.log(
  `\n${dryRun ? '(dry-run)' : 'done'} — ${platformDirs.length + 1} packages at ${targetVersion}`,
);
