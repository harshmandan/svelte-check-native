//! A check in svelte-check's TypeScript 7 mode: TypeScript 7.1+ reads
//! `.svelte` files through our content mapper (see `svn_typecheck::ts7`),
//! and reports positions in the original files itself. This turns its
//! runs into svelte-check's report: the setup failures, which files are
//! checked and counted, and the Svelte compiler's diagnostics.
//!
//! Spec: `notes/TS7_MODE_SPEC.md` (svelte-language-server's
//! `svelte-check-ts7/`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rayon::prelude::*;

use super::{
    ColorMode, CompilerWarningOverride, DiagnosticSources, NativeFileDiagnostics, ProjectRun,
    merge_native_diagnostics, native_diagnostics_for_parsed, render_runs, run_failed,
};
use crate::{content_mapper, output, svelte_config};

/// The options a TypeScript 7 check runs with.
pub(crate) struct Ts7Check<'a> {
    pub workspace: &'a Path,
    pub tsconfig: &'a Path,
    pub output_format: &'a str,
    pub threshold: &'a str,
    pub fail_on_warnings: bool,
    pub sources: DiagnosticSources,
    pub compiler_overrides: &'a HashMap<String, CompilerWarningOverride>,
    pub color: ColorMode,
    pub config_resolver: &'a svelte_config::ConfigResolver,
    pub include_suggestions: bool,
}

/// svelte-check's error name for the TypeScript 7 mode's failures.
const TS7_ERROR: &str = "SvelteCheckTs7Error";

pub(crate) fn run(check: &Ts7Check<'_>) -> ExitCode {
    let compiler = match svn_typecheck::discover(check.workspace) {
        Ok(compiler) => compiler,
        Err(err) => return run_failed(&svn_typecheck::CheckError::from(err)),
    };
    let mapper_exe = match std::env::current_exe().and_then(dunce::canonicalize) {
        Ok(exe) => exe,
        Err(err) => return run_failed(&svn_typecheck::CheckError::from(err)),
    };
    let runs = match svn_typecheck::ts7::check(&svn_typecheck::ts7::Ts7Inputs {
        workspace: check.workspace,
        tsconfig: check.tsconfig,
        compiler: &compiler,
        mapper_exe: &mapper_exe,
        shims_env: content_mapper::SHIMS_ENV,
        include_suggestions: check.include_suggestions,
    }) {
        Ok(runs) => runs,
        Err(err) => return run_failed(&err),
    };

    // The program's files, across the projects, first occurrence first.
    let mut program_files: Vec<PathBuf> = Vec::new();
    let mut in_program: HashSet<PathBuf> = HashSet::new();
    for run in &runs {
        for file in &run.output.program_files {
            if in_program.insert(file.clone()) {
                program_files.push(file.clone());
            }
        }
    }

    if !program_files.iter().any(|f| is_svelte(f)) && !runs.iter().any(|r| r.has_content_mappers) {
        output::print_failure(
            check.output_format,
            TS7_ERROR,
            &missing_content_mapper(&runs),
        );
        return ExitCode::from(1);
    }

    let mut diagnostics: Vec<svn_typecheck::CheckDiagnostic> = Vec::new();
    // Each failure with the project directory and the file it names.
    let mut failures: Vec<(PathBuf, Option<PathBuf>, &svn_typecheck::RawDiagnostic)> = Vec::new();
    for run in &runs {
        let project_dir = run.tsconfig.parent().unwrap_or(check.workspace);
        for raw in &run.output.diagnostics {
            let file = if raw.file.as_os_str().is_empty() {
                run.tsconfig.clone()
            } else {
                check.workspace.join(&raw.file)
            };
            if is_mapper_failure(raw.code) {
                let named = (!raw.file.as_os_str().is_empty()).then(|| file.clone());
                failures.push((project_dir.to_path_buf(), named, raw));
                continue;
            }
            if !check.sources.js || !should_check_file(&file) {
                continue;
            }
            diagnostics.push(to_check_diagnostic(file, raw));
        }
    }
    if !failures.is_empty() {
        output::print_failure(
            check.output_format,
            TS7_ERROR,
            &mapper_failure_message(&failures),
        );
        return ExitCode::from(1);
    }

    if check.sources.svelte {
        let svelte_files: Vec<&PathBuf> = program_files
            .iter()
            .filter(|f| is_svelte(f) && should_check_file(f))
            .collect();
        let compat = svn_lint::detect_for_workspace(check.workspace);
        let per_file: Vec<NativeFileDiagnostics> = svelte_files
            .par_iter()
            .filter_map(|file| svelte_diagnostics(file, check.config_resolver, compat))
            .collect();
        let mut seen = HashSet::new();
        let mut broken = HashSet::new();
        merge_native_diagnostics(
            per_file,
            check.compiler_overrides,
            &mut diagnostics,
            &mut seen,
            &mut broken,
        );
    }

    render_runs(
        check.workspace,
        vec![ProjectRun {
            diagnostics,
            entries: program_files.clone(),
            file_order: program_files,
        }],
        check.output_format,
        check.color,
        check.threshold,
        check.fail_on_warnings,
    )
}

fn is_svelte(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "svelte")
}

/// svelte-check's `shouldCheckFile` (`svelte-check-ts7/files.ts`): the
/// program's files it reports on. Not svelte2tsx's shims or Svelte's
/// element typings, not a `.svelte` file inside `node_modules` (except
/// under `src/node_modules`), not JavaScript inside `node_modules`.
fn should_check_file(path: &Path) -> bool {
    let text = path.to_string_lossy().replace('\\', "/");
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let shim = matches!(
        file_name,
        "svelte-shims.d.ts"
            | "svelte-shims-v4.d.ts"
            | "svelte-jsx.d.ts"
            | "svelte-jsx-v4.d.ts"
            | "svelte-native-jsx.d.ts"
            | "svelte-native-jsx-v4.d.ts"
    ) && (text.contains("/.svelte2tsx-language-server-files/")
        || text.contains("/svelte2tsx/")
        || text.contains("/.cache/svelte-check-native/"))
        || text.ends_with("/node_modules/svelte/svelte-html.d.ts");
    if shim {
        return false;
    }
    if is_svelte(path) && text.contains("/node_modules/") && !text.contains("/src/node_modules/") {
        return false;
    }
    let in_node_modules_js = text.contains("/node_modules/")
        && ["js", "cjs", "mjs"]
            .iter()
            .any(|ext| path.extension().is_some_and(|e| e == *ext));
    !in_node_modules_js
}

fn to_check_diagnostic(
    file: PathBuf,
    raw: &svn_typecheck::RawDiagnostic,
) -> svn_typecheck::CheckDiagnostic {
    let source = if is_svelte(&file) {
        let is_ts = std::fs::read_to_string(&file)
            .map(|text| svn_parser::is_ts_svelte(&text))
            .unwrap_or(false);
        if is_ts {
            svn_typecheck::DiagnosticSource::Ts
        } else {
            svn_typecheck::DiagnosticSource::Js
        }
    } else {
        svn_typecheck::DiagnosticSource::Ts
    };
    let end_column = raw.column + raw.span_length.unwrap_or(0);
    svn_typecheck::CheckDiagnostic {
        source_path: file,
        line: raw.line,
        column: raw.column,
        end_line: raw.line,
        end_column,
        severity: raw.severity,
        code: svn_typecheck::DiagnosticCode::Numeric(raw.code),
        message: raw.message.clone(),
        source,
        code_description_url: None,
        position_unknown: raw.line == 0,
    }
}

/// The Svelte compiler's diagnostics for one component: a fatal parse
/// error, or the warnings (no TypeScript preprocessing in this mode).
fn svelte_diagnostics(
    file: &Path,
    config_resolver: &svelte_config::ConfigResolver,
    compat: svn_lint::CompatFeatures,
) -> Option<NativeFileDiagnostics> {
    let source = std::fs::read_to_string(file).ok()?;
    let (doc, section_errors) = svn_parser::parse_sections(&source);
    let (fragment, template_errors) =
        svn_parser::parse_all_template_runs(&source, &doc.template.text_runs);
    let script_alloc = oxc_allocator::Allocator::default();
    let scripts = svn_parser::ScriptParses::new(&script_alloc, &doc);
    Some(native_diagnostics_for_parsed(
        file,
        &source,
        &doc,
        &fragment,
        &scripts,
        &section_errors,
        &template_errors,
        config_resolver,
        compat,
        Vec::new(),
        false,
        0,
    ))
}

/// A content mapper failure (`isContentMapperFailure`): TypeScript's
/// codes 18065–18124, except "in virtual code" (18074) and its
/// aggregate (18080).
fn is_mapper_failure(code: u32) -> bool {
    (18065..=18124).contains(&code) && code != 18074 && code != 18080
}

/// One line of svelte-check's `listDiagnostics`: the location relative
/// to the tsconfig directory, then `error TS<code>: <message>`.
fn format_failure(
    project_dir: &Path,
    file: Option<&Path>,
    raw: &svn_typecheck::RawDiagnostic,
) -> String {
    let message = raw.message.replace('\n', "\n  ");
    let Some(file) = file else {
        return format!("  error TS{}: {message}", raw.code);
    };
    let shown = file.strip_prefix(project_dir).unwrap_or(file);
    format!(
        "  {}:{}:{} - error TS{}: {message}",
        shown.display(),
        raw.line,
        raw.column,
        raw.code
    )
}

/// svelte-check's message for a mapper TypeScript could not use
/// (`throwIfContentMapperFailed`).
fn mapper_failure_message(
    failures: &[(PathBuf, Option<PathBuf>, &svn_typecheck::RawDiagnostic)],
) -> String {
    let mut seen = HashSet::new();
    let mut lines: Vec<String> = Vec::new();
    let mut codes: HashSet<u32> = HashSet::new();
    for (dir, file, raw) in failures {
        let line = format_failure(dir, file.as_deref(), raw);
        if seen.insert(line.clone()) {
            codes.insert(raw.code);
            lines.push(line);
        }
    }
    let total = lines.len();
    if total > 20 {
        lines.truncate(20);
        lines.push(format!("  ... and {} more", total - 20));
    }
    let mut message = format!(
        "TypeScript could not use the Svelte content mapper, so its results for Svelte files would be incomplete:\n{}",
        lines.join("\n")
    );
    if codes.contains(&18075) {
        message.push_str(
            "\nInstall the content mapper next to your tsconfig: npm install --save-dev @sveltejs/ts-content-mapper",
        );
    }
    if codes.contains(&18099) {
        message.push_str(
            "\nThe content mapper runs as a separate process, started with the command of its package.json.",
        );
    }
    if codes.contains(&18069) || codes.contains(&18070) {
        message.push_str(
            "\nThis is likely a bug in the content mapper. If it's @sveltejs/ts-content-mapper, please report it at https://github.com/sveltejs/language-tools/issues, ideally with the file.",
        );
    }
    message
}

/// svelte-check's message when no project maps `.svelte` files
/// (`missingContentMapperError`).
fn missing_content_mapper(runs: &[svn_typecheck::ts7::ProjectRun]) -> String {
    let root = runs
        .first()
        .map(|r| r.tsconfig.display().to_string())
        .unwrap_or_default();
    let (projects, has) = if runs.len() > 1 {
        let refs: Vec<String> = runs[1..]
            .iter()
            .map(|r| r.tsconfig.display().to_string())
            .collect();
        (
            format!(
                "{root} and the tsconfigs it references ({})",
                refs.join(", ")
            ),
            "none of them has",
        )
    } else {
        (root, "it doesn't have")
    };
    format!(
        "No Svelte file is part of the TypeScript program of {projects}, and {has} a \"contentMappers\" entry, so TypeScript 7 doesn't check Svelte files. Either\n\
         - add this to the tsconfig that includes your Svelte files (top level, next to \"compilerOptions\"):\n    \
         \"contentMappers\": [{{ \"package\": \"@sveltejs/ts-content-mapper\" }}]\n  \
         and install the content mapper: npm install --save-dev @sveltejs/ts-content-mapper\n\
         - or, if this tsconfig isn't meant for Svelte files, point --tsconfig (or --workspace) at the tsconfig that includes your Svelte files\n\
         (svelte-check checks with TypeScript 7 because of --experimental-ts7, or because `typescript` is TypeScript 7.1 or newer. Its default mode needs TypeScript 5 or 6 as `typescript`.)"
    )
}
