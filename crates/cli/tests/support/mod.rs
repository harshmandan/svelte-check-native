//! Shared by the suites that check the generated-source mode.

use std::path::{Path, PathBuf};

/// The repository's TypeScript 7 compiler, for `TSGO_BIN`.
///
/// svelte-check keeps the generated-source mode for TypeScript 7.0 and
/// checks through content mappers from 7.1, which is what the repository
/// installs. A pinned compiler skips that switch, so these suites keep
/// checking generated files.
pub fn generated_source_compiler() -> PathBuf {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    svn_typecheck::discover(&repo)
        .expect("could not locate native TypeScript; install dependencies or set TSGO_BIN")
        .path
}
