//! The files a run was asked about (`svelte-check-native a.svelte b.ts`,
//! `--files-from`), for hooks that pass the changed files.
//!
//! svelte-check has no such option. The program stays the whole project,
//! so imports resolve as in a full check; only what is reported narrows.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

use svn_typecheck::{CheckDiagnostic, DiagnosticCode};

use crate::ts7_check::lexical_normalize;

/// What TypeScript or the Svelte compiler can report on. A hook may
/// pass every changed file; the others have nothing to check.
const CHECKED_EXTENSIONS: [&str; 9] = [
    "svelte", "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs",
];

/// The files and directories asked for.
#[derive(Debug, Default, Clone)]
pub(crate) struct FileSelection {
    /// As given (absolute, `.` and `..` folded) and with links resolved:
    /// the program may know a file by either path.
    files: HashSet<PathBuf>,
    directories: HashSet<PathBuf>,
    /// The given form of each file, in order, with its resolved form.
    named: Vec<(PathBuf, PathBuf)>,
}

impl FileSelection {
    /// The selection the arguments make, or `None` when there are none:
    /// a full check. Relative paths are relative to the current
    /// directory, which is where a hook's file list is relative to.
    pub(crate) fn from_args(
        paths: &[PathBuf],
        files_from: Option<&Path>,
    ) -> Result<Option<Self>, String> {
        if paths.is_empty() && files_from.is_none() {
            return Ok(None);
        }
        let mut given = paths.to_vec();
        if let Some(list) = files_from {
            given.extend(read_list(list)?);
        }
        let cwd = std::env::current_dir()
            .map_err(|err| format!("cannot read the current directory: {err}"))?;
        let mut selection = Self::default();
        for path in given {
            let path = lexical_normalize(&cwd.join(path));
            // A changed-files list names deleted files too.
            let Ok(resolved) = dunce::canonicalize(&path) else {
                eprintln!(
                    "svelte-check-native: skipping {}: no such file",
                    path.display()
                );
                continue;
            };
            if resolved.is_dir() {
                selection.directories.extend([path, resolved]);
            } else if path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| CHECKED_EXTENSIONS.contains(&ext))
            {
                selection.files.extend([path.clone(), resolved.clone()]);
                selection.named.push((path, resolved));
            }
        }
        Ok(Some(selection))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.files.is_empty() && self.directories.is_empty()
    }

    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.files.contains(path)
            || (!self.directories.is_empty()
                && path
                    .ancestors()
                    .any(|above| self.directories.contains(above)))
    }

    /// Whether a run about these files reports `diagnostic`. A problem in
    /// a tsconfig is always reported: TypeScript may have checked nothing
    /// because of it, and the listed files would look clean.
    pub(crate) fn reports(&self, diagnostic: &CheckDiagnostic) -> bool {
        self.contains(&diagnostic.source_path)
            || diagnostic
                .source_path
                .extension()
                .is_some_and(|ext| ext == "json")
    }

    /// Say which listed files the project doesn't include: nothing was
    /// checked for them, which "no errors" would hide.
    pub(crate) fn note_files_outside(
        &self,
        program: &HashSet<PathBuf>,
        judged: impl Fn(&Path) -> bool,
    ) {
        for (path, resolved) in &self.named {
            if judged(path) && !program.contains(path) && !program.contains(resolved) {
                eprintln!(
                    "svelte-check-native: {} is not part of the project; it was not checked",
                    path.display()
                );
            }
        }
    }

    /// Say when syntax errors elsewhere may have kept the listed files
    /// from being checked: TypeScript reports no type errors at all while
    /// any file of the program has a syntax error.
    pub(crate) fn note_hidden_syntax_errors(&self, diagnostics: &[CheckDiagnostic]) {
        let syntax = |d: &CheckDiagnostic| matches!(d.code, DiagnosticCode::Numeric(1000..=1999));
        let typed =
            |d: &CheckDiagnostic| matches!(d.code, DiagnosticCode::Numeric(_)) && !syntax(d);
        if diagnostics.iter().any(typed) {
            return;
        }
        if let Some(hidden) = diagnostics.iter().find(|d| syntax(d) && !self.reports(d)) {
            eprintln!(
                "svelte-check-native: {}:{} may have a syntax error. TypeScript reports no type \
                 errors in any file until it is fixed.",
                hidden.source_path.display(),
                hidden.line
            );
        }
    }

    /// The selection for the script that asks TypeScript's API.
    pub(crate) fn to_json(&self) -> serde_json::Value {
        let text = |paths: &HashSet<PathBuf>| -> Vec<String> {
            paths
                .iter()
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .collect()
        };
        serde_json::json!({
            "files": text(&self.files),
            "directories": text(&self.directories),
        })
    }
}

/// The paths in a list file (`-`: stdin): one per line, or separated by
/// NUL bytes as `git diff -z` writes them.
fn read_list(list: &Path) -> Result<Vec<PathBuf>, String> {
    let mut text = String::new();
    let read = if list == Path::new("-") {
        std::io::stdin().read_to_string(&mut text).map(|_| ())
    } else {
        std::fs::read_to_string(list).map(|content| text = content)
    };
    read.map_err(|err| format!("cannot read --files-from {}: {err}", list.display()))?;
    let separator = if text.contains('\0') { '\0' } else { '\n' };
    Ok(text
        .split(separator)
        .map(|path| path.strip_suffix('\r').unwrap_or(path))
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .collect())
}
