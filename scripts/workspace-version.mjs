// The one version every package ships at: `[workspace.package].version`
// in the root Cargo.toml.

import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const repoRoot = join(dirname(fileURLToPath(import.meta.url)), '..');

export function parseWorkspaceVersion() {
  const cargo = readFileSync(join(repoRoot, 'Cargo.toml'), 'utf8');
  // Look for `version = "X.Y.Z"` within the [workspace.package] block.
  // Simple-enough parse: the workspace block starts with
  // `[workspace.package]` and every top-level key in that block sits
  // before the next `[...]` header.
  const block = cargo.split(/\n\[/).find((s) => s.startsWith('workspace.package]'));
  if (!block) throw new Error('Cargo.toml: no [workspace.package] block found');
  const m = block.match(/^version\s*=\s*"([^"]+)"/m);
  if (!m) throw new Error('Cargo.toml [workspace.package]: no version = "..." line');
  return m[1];
}
