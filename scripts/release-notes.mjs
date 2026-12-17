// Print the GitHub release text for the version in Cargo.toml: the
// hand-written .github/release-notes/v<version>.md, then where the
// packages were built (commit, workflow run) and the checksum of each
// tarball in dist-packs/. Run by .github/workflows/release.yml.
//
//   node scripts/release-notes.mjs            # print the text
//   node scripts/release-notes.mjs --check    # fail if the version isn't ready to release
//   node scripts/release-notes.mjs --tag      # print the tag, v<version>
//
// `--rehearsal` accepts a version with no notes file yet.

import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { TARGETS } from './targets.mjs';
import { parseWorkspaceVersion } from './workspace-version.mjs';

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), '..');
const read = (...parts) => readFileSync(join(repoRoot, ...parts), 'utf8');
const rehearsal = process.argv.includes('--rehearsal');

function fail(message) {
  console.error(`[release-notes] ${message}`);
  process.exit(1);
}

const version = parseWorkspaceVersion();
const tag = `v${version}`;
const notesPath = `.github/release-notes/${tag}.md`;
const packageNames = [
  'svelte-check-native',
  ...TARGETS.map((t) => `svelte-check-native-${t.npmPlatform}`),
];
const hasNotes = existsSync(join(repoRoot, notesPath));

if (process.argv.includes('--tag')) {
  console.log(tag);
} else if (process.argv.includes('--check')) {
  const npmVersion = JSON.parse(read('package.json')).version;
  if (npmVersion !== version) {
    fail(`package.json is at ${npmVersion}, Cargo.toml at ${version}`);
  }
  if (!read('CHANGELOG.md').includes(`\n## [${version}]`)) {
    fail(`CHANGELOG.md has no entry for ${version}`);
  }
  if (!hasNotes && !rehearsal) fail(`${notesPath} is missing`);
  // Publishing skips live packages so a failed job can resume. A new run
  // must not: its release would claim a build it didn't publish.
  const live = rehearsal ? [] : packageNames.filter(isLive);
  if (live.length) {
    fail(
      `already on npm at ${version}: ${live.join(', ')}. Bump the version, or, if a ` +
        `publish stopped halfway, use "Re-run failed jobs" on that run.`,
    );
  }
  console.log(`[release-notes] ${version} is ready${hasNotes ? '' : ` (no ${notesPath} yet)`}`);
} else {
  if (!hasNotes && !rehearsal) fail(`${notesPath} is missing`);
  const notes = hasNotes ? read(notesPath).trim() : `_No ${notesPath} yet._`;
  console.log(`${notes}\n\n${provenance()}`);
}

function isLive(name) {
  const result = spawnSync('npm', ['view', `${name}@${version}`, 'version'], { encoding: 'utf8' });
  return result.status === 0 && result.stdout.trim() === version;
}

function provenance() {
  const env = (name) => process.env[name] ?? fail(`${name} is not set; this runs in GitHub Actions`);
  const sha = env('GITHUB_SHA');
  const repo = `${env('GITHUB_SERVER_URL')}/${env('GITHUB_REPOSITORY')}`;
  const run = `${repo}/actions/runs/${env('GITHUB_RUN_ID')}`;

  const rows = packageNames.map((name) => {
    const tarball = readFileSync(join(repoRoot, 'dist-packs', `${name}-${version}.tgz`));
    const sha256 = createHash('sha256').update(tarball).digest('hex');
    return `| [${name}](https://www.npmjs.com/package/${name}/v/${version}) | \`${sha256}\` |`;
  });

  return `## Build

Built and published by GitHub Actions.

- Commit: [\`${sha}\`](${repo}/commit/${sha})
- Workflow run: [${env('GITHUB_RUN_ID')}](${run})

Each npm package has a provenance statement naming this commit and run. Check it with \`npm audit signatures\`.

| Package | SHA-256 of the npm tarball |
| --- | --- |
${rows.join('\n')}`;
}
