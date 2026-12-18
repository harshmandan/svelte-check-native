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
use crate::{content_mapper, output, svelte_config, ts7_svelte_config};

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
    /// `--config`, resolved.
    pub explicit_config: Option<&'a Path>,
    pub include_suggestions: bool,
    /// `--timings`: print how long each phase took.
    pub timings: bool,
    /// The directory of the TypeScript 7.1 package that checks.
    pub typescript_package: &'a Path,
}

/// What a finished run stores for the next one with nothing changed.
#[derive(serde::Serialize, serde::Deserialize)]
struct StoredRun {
    diagnostics: Vec<svn_typecheck::CheckDiagnostic>,
    program_files: Vec<PathBuf>,
}

/// `--timings`: how long each phase took.
fn print_phases(phases: &[(&str, std::time::Duration)], started: std::time::Instant) {
    eprintln!();
    eprintln!("Phase                             Duration");
    eprintln!("──────────────────────────────────────────");
    for (name, took) in phases {
        eprintln!("{name:<33}{took:>9.2?}");
    }
    eprintln!("──────────────────────────────────────────");
    eprintln!("{:<33}{:>9.2?}", "total (before output)", started.elapsed());
}

/// svelte-check's error name for the TypeScript 7 mode's failures.
const TS7_ERROR: &str = "SvelteCheckTs7Error";

pub(crate) fn run(check: &Ts7Check<'_>) -> ExitCode {
    // Where the run's time goes, phase by phase, for `--timings`.
    let started = std::time::Instant::now();
    let phases = std::cell::RefCell::new(Vec::<(&str, std::time::Duration)>::new());
    let last = std::cell::Cell::new(started);
    let phase = |name: &'static str| {
        let now = std::time::Instant::now();
        phases.borrow_mut().push((name, now - last.get()));
        last.set(now);
    };
    // Rebuilding virtual text has to emit what the mapper emitted.
    svn_emit::set_content_mapper_mode(true);
    let compiler = match svn_typecheck::discover(check.workspace) {
        Ok(compiler) => compiler,
        Err(err) => return run_failed(&svn_typecheck::CheckError::from(err)),
    };
    // A run nothing has changed for since the last one is answered from
    // that one's stored results.
    let notes_before = svn_core::notes::mark();
    let replay_file = svn_typecheck::cache::CacheLayout::for_workspace(check.workspace)
        .root
        .join("ts7")
        .join("run.json");
    let replay_key = (!crate::run_cache::disabled()).then(|| {
        let mut overrides: Vec<String> = check
            .compiler_overrides
            .iter()
            .map(|(code, severity)| format!("{code}={severity:?}"))
            .collect();
        overrides.sort();
        crate::run_cache::key(&[
            "typescript-7.1-mode",
            &check.workspace.to_string_lossy(),
            &check.tsconfig.to_string_lossy(),
            &format!("{:?}", check.sources),
            &overrides.join(","),
            &format!("{} {:?}", check.include_suggestions, check.explicit_config),
            &format!("{}", svn_typecheck::incremental()),
            &compiler.path.to_string_lossy(),
        ])
    });
    let replay_run = replay_key
        .as_deref()
        .map(|key| svn_typecheck::ts7_replay::Run {
            cache_file: &replay_file,
            key,
            workspace: check.workspace,
            compiler: &compiler,
        });
    if let Some(run) = &replay_run
        && let Some(stored) = svn_typecheck::ts7_replay::load(run)
        && let Ok(stored) = serde_json::from_value::<StoredRun>(stored)
    {
        phase("nothing changed (replayed)");
        if check.timings {
            print_phases(&phases.borrow(), started);
        }
        return render_runs(
            check.workspace,
            vec![ProjectRun {
                diagnostics: stored.diagnostics,
                entries: stored.program_files.clone(),
                file_order: stored.program_files,
            }],
            check.output_format,
            check.color,
            check.threshold,
            check.fail_on_warnings,
        );
    }

    let mapper_exe = match std::env::current_exe().and_then(dunce::canonicalize) {
        Ok(exe) => exe,
        Err(err) => return run_failed(&svn_typecheck::CheckError::from(err)),
    };
    let svelte_major = svn_typecheck::workspace_svelte_major(check.workspace)
        .map(|major| major.to_string())
        .unwrap_or_default();
    // The virtual code depends on one thing in a project's Svelte
    // config, whether accessors are on, and the config is code: Node
    // loads each project's before TypeScript starts, as svelte-check's
    // mapper does when TypeScript opens the project. The answers are
    // The same Node process preprocesses the components' styles once
    // the type check has said which components there are, so the
    // configs are loaded once.
    let project_tsconfigs = svn_typecheck::ts7::projects(check.tsconfig);
    let config_directories: Vec<PathBuf> = {
        let mut directories = Vec::new();
        for tsconfig in &project_tsconfigs {
            if let Some(dir) = tsconfig.parent()
                && !directories.iter().any(|known| known == dir)
            {
                directories.push(dir.to_path_buf());
            }
        }
        directories
    };
    let loading = crate::style_preprocess::start_two_requests(
        check.workspace,
        explicit_config_scope(check)
            .map(|(config, root)| (config.to_path_buf(), root.to_path_buf())),
        config_directories
            .iter()
            .enumerate()
            .map(|(idx, dir)| config_probe(idx, dir))
            .collect(),
    );
    // What the loaded configs say, per directory, and what of it the
    // mapper's code depends on.
    let facts_of = |node: &crate::style_preprocess::TwoRequests| {
        config_directories
            .iter()
            .enumerate()
            .map(|(idx, _)| {
                node.early
                    .iter()
                    .find(|answer| answer.idx == idx)
                    .and_then(|answer| answer.facts.clone())
            })
            .collect::<Vec<Option<svn_svelte_compiler::ConfigFacts>>>()
    };
    let options_of = |facts: &[Option<svn_svelte_compiler::ConfigFacts>]| {
        config_directories
            .iter()
            .zip(facts)
            .filter_map(|(dir, facts)| {
                Some((
                    dir,
                    crate::ts7_svelte_config::mapper_options(facts.as_ref()?),
                ))
            })
            .collect::<HashMap<&PathBuf, crate::ts7_svelte_config::MapperOptions>>()
    };
    // What svelte-check sets for the compiler and the content mappers it
    // starts (`compilerEnv`, `ts7/index.ts`): the TypeScript a mapper
    // parses with (unless the caller chose one), no recovery from a
    // template the parser rejects, and `--config`. Ours reads none of
    // them; another mapper named in the tsconfig does.
    let mapper_typescript = std::env::var_os("SVELTE_CONTENT_MAPPER_TYPESCRIPT")
        .filter(|chosen| !chosen.is_empty())
        .unwrap_or_else(|| check.typescript_package.as_os_str().to_owned());
    // The type check, with the mapper told `mapper_configs`, until
    // `stop` is set.
    let typescript = |mapper_configs: String, stop: Option<&std::sync::atomic::AtomicBool>| {
        let mapper_env = [
            (
                content_mapper::ROOT_ENV,
                check.workspace.as_os_str().to_owned(),
            ),
            (
                content_mapper::SVELTE_MAJOR_ENV,
                svelte_major.clone().into(),
            ),
            (content_mapper::CONFIGS_ENV, mapper_configs.into()),
            (
                "SVELTE_CONTENT_MAPPER_TYPESCRIPT",
                mapper_typescript.clone(),
            ),
            (
                "SVELTE_TS_CONTENT_MAPPER_EMIT_ON_TEMPLATE_ERROR",
                "false".into(),
            ),
            (
                // Empty reads as unset there: an inherited value must not
                // apply without the flag.
                "SVELTE_TS_CONTENT_MAPPER_CONFIG",
                check
                    .explicit_config
                    .map(|config| config.as_os_str().to_owned())
                    .unwrap_or_default(),
            ),
        ];
        svn_typecheck::ts7::check(&svn_typecheck::ts7::Ts7Inputs {
            workspace: check.workspace,
            tsconfig: check.tsconfig,
            compiler: &compiler,
            mapper_exe: &mapper_exe,
            shims_env: content_mapper::SHIMS_ENV,
            mapper_env: &mapper_env,
            include_suggestions: check.include_suggestions,
            stop,
        })
    };
    // Set to end a type check that started on a wrong assumption.
    let stop = std::sync::atomic::AtomicBool::new(false);
    let (node, config_facts, checked) = match crate::early_typecheck::guard(&project_tsconfigs) {
        // TypeScript reads files that loading a config may write, and the
        // mapper needs the configs' answers: the configs come first.
        None => {
            let node = loading.wait();
            let config_facts = facts_of(&node);
            let mapper_configs =
                serde_json::to_string(&options_of(&config_facts)).unwrap_or_default();
            phase("svelte configs (Node)");
            let checked = typescript(mapper_configs, None);
            (node, config_facts, checked)
        }
        // This SvelteKit leaves its generated files alone when nothing
        // changed, and few configs set what the mapper depends on:
        // TypeScript starts beside the config load on both assumptions.
        // When one turns out wrong that run is stopped, and TypeScript
        // starts again.
        Some(guard) => std::thread::scope(|scope| {
            let first = scope.spawn(|| typescript("{}".to_owned(), Some(&stop)));
            let node = loading.wait();
            let config_facts = facts_of(&node);
            let options = options_of(&config_facts);
            let as_assumed = options
                .values()
                .all(|options| *options == crate::ts7_svelte_config::MapperOptions::default())
                && !guard.generated_files_changed();
            if !as_assumed {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            phase("svelte configs (Node)");
            let first = match first.join() {
                Ok(first) => first,
                Err(panic) => std::panic::resume_unwind(panic),
            };
            let kept = match first {
                Ok(output)
                    if as_assumed
                        && !guard.written_since_start(
                            output
                                .projects
                                .iter()
                                .flat_map(|run| &run.output.program_files)
                                .filter(|file| {
                                    !file.components().any(|part| {
                                        part.as_os_str() == std::ffi::OsStr::new("node_modules")
                                    })
                                }),
                        ) =>
                {
                    Some(Ok(output))
                }
                Err(err) if as_assumed => Some(Err(err)),
                _ => None,
            };
            let checked = kept.unwrap_or_else(|| {
                phase("TypeScript (started early, discarded)");
                typescript(serde_json::to_string(&options).unwrap_or_default(), None)
            });
            (node, config_facts, checked)
        }),
    };
    let mut node = Some(node);
    let output = match checked {
        Ok(output) => output,
        Err(svn_typecheck::CheckError::Ts7(message)) => {
            output::print_failure(check.output_format, TS7_ERROR, &message);
            return ExitCode::from(1);
        }
        Err(err) => return run_failed(&err),
    };
    phase("TypeScript (with content mapper)");
    let runs = output.projects;
    // The programs' files as the compiler read them, before the config
    // load below can make SvelteKit write its generated types again.
    let replay_snapshot = replay_run.as_ref().map(|_| {
        let files: Vec<PathBuf> = runs
            .iter()
            .flat_map(|run| run.output.program_files.iter().cloned())
            .collect();
        svn_typecheck::ts7_replay::snapshot(&files)
    });
    // What else the run reads: the files Node loaded for the configs.
    let mut consulted: Vec<PathBuf> = Vec::new();
    let shim_prefix = content_mapper::shim_prefix(&output.shims);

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
            &missing_content_mapper(&runs, check.tsconfig.parent().unwrap_or(check.workspace)),
        );
        return ExitCode::from(1);
    }

    let mut diagnostics: Vec<svn_typecheck::CheckDiagnostic> = Vec::new();
    // Problems in virtual code without a place in the original file.
    let mut virtual_code: HashMap<PathBuf, Vec<&svn_typecheck::RawDiagnostic>> = HashMap::new();
    // Where in `diagnostics` each file's first such problem came up.
    let mut virtual_code_at: HashMap<PathBuf, usize> = HashMap::new();
    // Each failure with the project directory and the file it names.
    let mut failures: Vec<(PathBuf, Option<PathBuf>, &svn_typecheck::RawDiagnostic)> = Vec::new();
    // Problems in the tsconfigs and program-wide ones: svelte-check
    // reports them apart from the files' problems.
    let mut project_problems: Vec<svn_typecheck::CheckDiagnostic> = Vec::new();
    // What the content mapper reported for a component it could not
    // convert.
    let mut mapper_problems: Vec<svn_typecheck::CheckDiagnostic> = Vec::new();
    // The tsconfigs checked: a problem in one is a project's, also when
    // the file is part of a program (imported as a JSON module).
    let config_paths: HashSet<PathBuf> = runs.iter().map(|r| r.tsconfig.clone()).collect();
    for run in &runs {
        let project_dir = run.tsconfig.parent().unwrap_or(check.workspace);
        for found in &run.output.mapper_diagnostics {
            let file = lexical_normalize(&project_dir.join(&found.file));
            if !check.sources.js || !in_program.contains(&file) || !should_check_file(&file) {
                continue;
            }
            // The parser gives one position: a range of one character.
            let mut diagnostic = to_check_diagnostic(
                file,
                &svn_typecheck::RawDiagnostic {
                    file: PathBuf::new(),
                    line: found.line,
                    column: found.column,
                    severity: svn_typecheck::Severity::Error,
                    code: 0,
                    message: found.message.clone(),
                    span_length: Some(1),
                    chain: Vec::new(),
                },
            );
            diagnostic.code = svn_typecheck::DiagnosticCode::ConversionFailed;
            mapper_problems.push(diagnostic);
        }
        for (index, raw) in run.output.diagnostics.iter().enumerate() {
            // Where the compiler's excerpt says the problem ends, which
            // may be lines below its start.
            let excerpt_end = run.output.excerpt_ends.get(index).copied().flatten();
            let to_check_diagnostic = |file: PathBuf, raw: &svn_typecheck::RawDiagnostic| {
                let mut diagnostic = to_check_diagnostic(file, raw);
                if let Some((line, column)) = excerpt_end {
                    diagnostic.end_line = line;
                    diagnostic.end_column = column;
                }
                diagnostic
            };
            // A problem without a file belongs to the project that
            // reported it, not to the tsconfig the run was given
            // (`checkCli`).
            let named = !raw.file.as_os_str().is_empty();
            let file = if named {
                // The compiler ran in the project's directory.
                lexical_normalize(&project_dir.join(&raw.file))
            } else {
                run.tsconfig.clone()
            };
            // Infrastructure problems surface whatever is asked for.
            if is_mapper_failure(raw.code) {
                failures.push((project_dir.to_path_buf(), named.then(|| file.clone()), raw));
                continue;
            }
            if !should_check_file(&file) {
                continue;
            }
            if named && in_program.contains(&file) {
                if !check.sources.js && !config_paths.contains(&file) {
                    continue;
                }
                if raw.chain.iter().any(|line| line.contains(IN_VIRTUAL_CODE)) {
                    virtual_code_at
                        .entry(file.clone())
                        .or_insert(diagnostics.len());
                    virtual_code.entry(file).or_default().push(raw);
                    continue;
                }
                let mut diagnostic = to_check_diagnostic(file, raw);
                add_project_reference_hint(&mut diagnostic);
                if matches!(raw.code, VIRTUAL_CODE_PROBLEMS) && is_svelte(&diagnostic.source_path) {
                    at_unknown_virtual_position(&mut diagnostic);
                }
                diagnostics.push(diagnostic);
            } else {
                let mut diagnostic = to_check_diagnostic(file, raw);
                add_project_reference_hint(&mut diagnostic);
                if !named {
                    diagnostic.position_unknown = true;
                }
                project_problems.push(diagnostic);
            }
        }
    }
    // Reported where the compiler reported the first of them: it lists
    // a file's problems in virtual code ahead of its declaration
    // problems, and svelte-check keeps the compiler's order. Placed
    // from the last such place back, so the earlier places stay valid.
    let mut places: Vec<(usize, PathBuf)> = virtual_code_at
        .into_iter()
        .map(|(file, at)| (at, file))
        .collect();
    places.sort_unstable_by(|a, b| b.cmp(a));
    for (at, file) in places {
        if let Some(raws) = virtual_code.get(&file) {
            let found = unmapped_diagnostics(&file, raws, &shim_prefix);
            diagnostics.splice(at..at, found);
        }
    }
    if check.sources.js {
        let check_js = svn_core::tsconfig::load(check.tsconfig)
            .ok()
            .and_then(|config| config.compiler_options.check_js)
            .unwrap_or(false);
        for file in program_files
            .iter()
            .filter(|f| is_svelte(f) && should_check_file(f))
        {
            apply_template_directives(file, check_js, &mut diagnostics);
        }
    }
    // svelte-check's TypeScript 7 post-processing of `.svelte` files
    // (`middleware/diagnostics.ts` `transformDiagnostics`).
    let mut file_rules: HashMap<PathBuf, Option<SvelteFileRules>> = HashMap::new();
    diagnostics.retain(|d| {
        if !is_svelte(&d.source_path) {
            return true;
        }
        let rules = file_rules
            .entry(d.source_path.clone())
            .or_insert_with(|| SvelteFileRules::read(&d.source_path));
        rules.as_ref().is_none_or(|rules| rules.keeps(d))
    });
    // The messages it rewrites for the ones it keeps.
    let svelte5_plus =
        svn_typecheck::workspace_svelte_major(check.workspace).is_some_and(|major| major >= 5);
    for d in &mut diagnostics {
        let svn_typecheck::DiagnosticCode::Numeric(code) = d.code else {
            continue;
        };
        let Some(Some(rules)) = file_rules.get(&d.source_path) else {
            continue;
        };
        if let Some(message) = rules.non_bindable_message(d, code) {
            d.message = message;
        }
        svn_typecheck::adjust_message_if_necessary(code, &mut d.message, svelte5_plus);
        d.message = without_component_export_suffix(&d.message);
    }
    // The same TypeScript diagnostic is reported once per file
    // (`dedupeLspDiagnostics`: range, severity, code, source, message).
    let mut seen_ts = HashSet::new();
    diagnostics.retain(|d| {
        seen_ts.insert((
            d.source_path.clone(),
            (d.line, d.column, d.end_line, d.end_column),
            format!("{:?}|{:?}|{:?}|{}", d.severity, d.code, d.source, d.message),
        ))
    });
    // Once each per file, across the projects (`dedupeLspDiagnostics`).
    let mut seen_project = HashSet::new();
    for problem in project_problems {
        if seen_project.insert((
            problem.source_path.clone(),
            (
                problem.line,
                problem.column,
                problem.end_line,
                problem.end_column,
            ),
            format!("{:?}|{}", problem.code, problem.message),
        )) {
            diagnostics.push(problem);
        }
    }
    if !failures.is_empty() {
        output::print_failure(
            check.output_format,
            TS7_ERROR,
            &mapper_failure_message(
                &failures,
                check.tsconfig.parent().unwrap_or(check.workspace),
            ),
        );
        return ExitCode::from(1);
    }

    phase("TypeScript results");
    if check.sources.svelte {
        let svelte_files: Vec<&PathBuf> = program_files
            .iter()
            .filter(|f| is_svelte(f) && should_check_file(f))
            .collect();
        let compat = svn_lint::detect_for_workspace(check.workspace);
        phase("svelte version");
        // Node is asked once, for both things it has to load the
        // project's config for: each project's Svelte config, and what
        // the config's style preprocessors make of each component with a
        // `<style>`. A component is asked about from every project that
        // has it; which project's config it compiles with is known only
        // once the configs are in.
        // The configs' answers come first, as they were asked first.
        let mut asked: Vec<crate::style_preprocess::Item> = config_directories
            .iter()
            .enumerate()
            .map(|(idx, dir)| config_probe(idx, dir))
            .collect();
        // Each styled component's text, and where it was asked about
        // from: `(path, directory)` to the index of its answer.
        let mut styled_sources: HashMap<PathBuf, std::sync::Arc<str>> = HashMap::new();
        let mut styled_at: HashMap<(PathBuf, PathBuf), usize> = HashMap::new();
        let programs: Vec<HashSet<&PathBuf>> = runs
            .iter()
            .map(|run| run.output.program_files.iter().collect())
            .collect();
        for file in &svelte_files {
            let Ok(source) = std::fs::read_to_string(file) else {
                continue;
            };
            if !source.contains("<style") {
                continue;
            }
            let source: std::sync::Arc<str> = source.into();
            for (run, program) in runs.iter().zip(&programs) {
                let dir = config_directory(check, run);
                if !program.contains(file)
                    || styled_at.contains_key(&((*file).clone(), dir.clone()))
                {
                    continue;
                }
                styled_at.insert(((*file).clone(), dir.clone()), asked.len());
                asked.push(crate::style_preprocess::Item {
                    idx: asked.len(),
                    path: (*file).clone(),
                    source: source.clone(),
                    config_directory: dir,
                });
            }
            styled_sources.insert((*file).clone(), source);
        }
        let (mut node_answers, node_inputs) = match node.take() {
            Some(node) => {
                let mut answers = node.early.clone();
                let (styled, inputs) = node.finish(asked.split_off(config_directories.len()));
                answers.extend(styled);
                (answers, inputs)
            }
            None => Default::default(),
        };
        consulted.extend(node_inputs);
        node_answers.sort_by_key(|answer| answer.idx);
        phase("style preprocessing (Node)");
        let projects = project_svelte_configs(
            check,
            &runs,
            &svelte_files,
            &config_directories,
            &config_facts,
        );
        let config_resolver = projects
            .as_ref()
            .map_or(check.config_resolver, |(resolver, _, _, _)| resolver);
        let config_errors = projects.as_ref().map(|(_, errors, _, _)| errors);
        let config_error = |file: &Path| config_errors.and_then(|errors| errors.get(file));
        // The compiler warns about a deprecated or removed compile option
        // once per process: on the first component compiled with it.
        let mut warned = HashSet::new();
        let option_warnings: Vec<Vec<(svn_lint::Code, String)>> = svelte_files
            .iter()
            .map(|file| {
                if config_error(file).is_some_and(|e| e.compiles_with.is_none()) {
                    return Vec::new();
                }
                config_resolver
                    .for_path(file)
                    .compile_options
                    .as_ref()
                    .map(|options| {
                        options
                            .warnings
                            .iter()
                            .filter(|(code, _)| warned.insert(*code))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default()
            })
            .collect();
        phase("compile options");
        let mut per_file: Vec<NativeFileDiagnostics> = svelte_files
            .par_iter()
            .enumerate()
            .filter_map(|(index, file)| {
                if let Some(error) = config_error(file) {
                    return error
                        .compiles_with
                        .is_none()
                        .then(|| NativeFileDiagnostics {
                            path: file.to_path_buf(),
                            diags: Vec::new(),
                            broken: false,
                            warnings: Vec::new(),
                            needs_real_transpile: false,
                            bidi: svn_lint::BidiTrace::default(),
                            unread: false,
                        });
                }
                svelte_diagnostics(
                    file,
                    config_resolver,
                    compat,
                    0,
                    option_warnings[index].clone(),
                )
            })
            .collect();
        // The compiler's bidirectional-character regex is shared and
        // global: where one component's searches leave it, the next
        // component's start. svelte-check compiles the components one
        // after the other in program order; one whose warnings depend on
        // where it starts is linted again from there.
        phase("svelte lint");
        let mut last_index = 0u32;
        for pf in per_file.iter_mut().filter(|pf| !pf.unread) {
            let (after, warned) = pf.bidi.run(last_index);
            if last_index != 0
                && warned != pf.bidi.run(0).1
                && let Some(relinted) = svelte_diagnostics(
                    &pf.path,
                    config_resolver,
                    compat,
                    last_index,
                    svelte_files
                        .iter()
                        .position(|f| **f == pf.path)
                        .map(|i| option_warnings[i].clone())
                        .unwrap_or_default(),
                )
            {
                *pf = relinted;
            }
            last_index = after;
        }
        // The project's style preprocessors, run as svelte-check runs
        // them: what the compiler reads of a component's styles.
        if let Some((_, _, directories, _)) = &projects {
            let mut sources: HashMap<usize, (PathBuf, std::sync::Arc<str>)> = HashMap::new();
            // A component the compiler would reject is preprocessed
            // first all the same: a preprocessor's error replaces the
            // compile's.
            let answers: Vec<crate::style_preprocess::Answer> = per_file
                .iter()
                .enumerate()
                .filter_map(|(idx, pf)| {
                    let directory = directories.get(&pf.path)?.clone();
                    let source = styled_sources.get(&pf.path)?.clone();
                    let at = *styled_at.get(&(pf.path.clone(), directory))?;
                    let answer = node_answers.get(at)?;
                    sources.insert(idx, (pf.path.clone(), source));
                    Some(crate::style_preprocess::Answer {
                        idx,
                        facts: answer.facts.clone(),
                        preprocess: answer.preprocess.clone(),
                    })
                })
                .collect();
            phase("lint order");
            let option_warnings_of = |path: &Path| {
                svelte_files
                    .iter()
                    .position(|f| f.as_path() == path)
                    .map(|i| option_warnings[i].clone())
                    .unwrap_or_default()
            };
            // The project's config was loaded with Node already, errors
            // and all.
            let relinted = crate::style_preprocess::relint(
                answers,
                |idx| sources[&idx].clone(),
                |path| config_resolver.for_path(path).preprocess_configured,
                false,
                |_, path, source, from| {
                    svelte_diagnostics_of(
                        path,
                        source,
                        from.pre.as_ref(),
                        from.styles_as_written,
                        config_resolver,
                        compat,
                        0,
                        option_warnings_of(path),
                    )
                },
            );
            for (idx, result, _) in relinted {
                per_file[idx] = result;
            }
        }
        phase("style preprocessing");
        compiler_errors_for_unread_components(check, config_resolver, &mut per_file);
        // A config that failed to load: its error in place of what the
        // compiler says.
        for pf in &mut per_file {
            if let Some(error) = config_error(&pf.path) {
                pf.diags.splice(
                    0..0,
                    error
                        .messages
                        .iter()
                        .map(|message| config_load_error(&pf.path, message)),
                );
            }
        }
        let mut seen = HashSet::new();
        let mut broken = HashSet::new();
        let first_svelte = diagnostics.len();
        merge_native_diagnostics(
            per_file,
            check.compiler_overrides,
            &mut diagnostics,
            &mut seen,
            &mut broken,
        );
        // Identical Svelte diagnostics of a file once
        // (`dedupeLspDiagnostics`): a warning the compiler repeats at
        // one place is reported a single time.
        let mut identical = HashSet::new();
        let mut index = 0;
        diagnostics.retain(|d| {
            index += 1;
            index <= first_svelte
                || identical.insert((
                    d.source_path.clone(),
                    (d.line, d.column, d.end_line, d.end_column),
                    format!("{:?}|{:?}", d.severity, d.code),
                    d.message.clone(),
                ))
        });
        // The nearest Svelte config's `warningFilter` is a compile
        // option: the compiler drops the warnings it rejects, and never
        // shows it an error it throws.
        diagnostics.retain(|d| {
            let svn_typecheck::DiagnosticCode::Slug(code) = &d.code else {
                return true;
            };
            if !matches!(d.source, svn_typecheck::DiagnosticSource::Svelte)
                || !svn_lint::is_warning_code(code)
            {
                return true;
            }
            let plan = &config_resolver.for_path(&d.source_path).warning_filter_plan;
            !plan.should_drop(code, Some(&d.source_path))
        });
        // A component in projects with different Svelte configs is
        // compiled with each of them, and what the compiler says is
        // reported once (`collectSvelteFileDiagnostics`).
        let others = projects
            .as_ref()
            .map_or(&[][..], |(_, _, _, others)| others.as_slice());
        for other in others {
            let resolver = check
                .config_resolver
                .with_file_configs(HashMap::from([(other.file.clone(), other.config.clone())]));
            let Some(mut linted) =
                svelte_diagnostics(&other.file, &resolver, compat, 0, Vec::new())
            else {
                continue;
            };
            let styled = styled_sources.get(&other.file).zip(
                styled_at
                    .get(&(other.file.clone(), other.directory.clone()))
                    .and_then(|at| node_answers.get(*at)),
            );
            if let Some((source, answer)) = styled {
                let relinted = crate::style_preprocess::relint(
                    vec![crate::style_preprocess::Answer {
                        idx: 0,
                        facts: answer.facts.clone(),
                        preprocess: answer.preprocess.clone(),
                    }],
                    |_| (other.file.clone(), source.clone()),
                    |path| resolver.for_path(path).preprocess_configured,
                    false,
                    |_, path, source, from| {
                        svelte_diagnostics_of(
                            path,
                            source,
                            from.pre.as_ref(),
                            from.styles_as_written,
                            &resolver,
                            compat,
                            0,
                            Vec::new(),
                        )
                    },
                );
                if let Some((_, result, _)) = relinted.into_iter().next() {
                    linted = result;
                }
            }
            let mut per_file = vec![linted];
            compiler_errors_for_unread_components(check, &resolver, &mut per_file);
            let mut found = Vec::new();
            merge_native_diagnostics(
                per_file,
                check.compiler_overrides,
                &mut found,
                &mut HashSet::new(),
                &mut HashSet::new(),
            );
            let plan = &other.config.warning_filter_plan;
            for d in found {
                let filtered = matches!(&d.code, svn_typecheck::DiagnosticCode::Slug(code)
                    if matches!(d.source, svn_typecheck::DiagnosticSource::Svelte)
                        && svn_lint::is_warning_code(code)
                        && plan.should_drop(code, Some(&d.source_path)));
                let identical = diagnostics[first_svelte..].iter().any(|have| {
                    have.source_path == d.source_path
                        && (have.line, have.column, have.end_line, have.end_column)
                            == (d.line, d.column, d.end_line, d.end_column)
                        && format!("{:?}|{:?}", have.severity, have.code)
                            == format!("{:?}|{:?}", d.severity, d.code)
                        && have.message == d.message
                });
                if !filtered && !identical {
                    diagnostics.push(d);
                }
            }
        }
    }

    phase("svelte diagnostics (rest)");
    // The mapper passes on what svelte2tsx throws. For a component the
    // compiler's parser rejects that is the compiler's own error, which
    // the project's compiler is asked for: its place and its wording.
    let rejected: Vec<(PathBuf, String)> = {
        let mut seen = HashSet::new();
        mapper_problems
            .iter()
            .filter(|p| seen.insert(p.source_path.clone()))
            .filter_map(|p| {
                Some((
                    p.source_path.clone(),
                    std::fs::read_to_string(&p.source_path).ok()?,
                ))
            })
            .collect()
    };
    if let Ok(answers) = svn_svelte_compiler::rejections(check.workspace, &rejected, false) {
        for (path, answer) in answers {
            let Some(error) = answer.parse_error else {
                continue;
            };
            for problem in mapper_problems.iter_mut().filter(|p| p.source_path == path) {
                // The compiler's lines are 1-based, its columns 0-based.
                problem.line = error.start.line;
                problem.column = error.start.column.saturating_add(1);
                problem.end_line = problem.line;
                problem.end_column = problem.column + 1;
                problem.message = error.message.clone();
            }
        }
    }
    // The mapper's error for a component it could not convert is
    // reported as TypeScript's, unless the Svelte compiler reports the
    // same error at the same place (`isDuplicateSvelteError`): its
    // message alone, or followed by more lines.
    for problem in mapper_problems {
        let message = problem.message.trim_end();
        let duplicate = diagnostics.iter().any(|d| {
            matches!(d.source, svn_typecheck::DiagnosticSource::Svelte)
                && matches!(d.severity, svn_typecheck::Severity::Error)
                && d.source_path == problem.source_path
                && (d.line, d.column) == (problem.line, problem.column)
                && (d.message.trim_end() == message
                    || d.message.starts_with(&format!("{message}\n")))
        });
        if !duplicate {
            diagnostics.push(problem);
        }
    }

    phase("rejected components");
    // The CSS plugin's diagnostics, after the compiler's of each file
    // (the plugin host asks the Svelte plugin first).
    if check.sources.css {
        let items = program_files
            .iter()
            .filter(|f| is_svelte(f) && should_check_file(f))
            .enumerate()
            .filter_map(|(idx, path)| {
                let source = std::fs::read_to_string(path).ok()?;
                crate::css_validate::wanted(&source).then(|| crate::css_validate::Item {
                    idx,
                    path: path.clone(),
                    source: source.into(),
                })
            })
            .collect();
        let answers = crate::css_validate::start(check.workspace, items).join();
        answers.note_if_not_run();
        for (_, mut found) in answers.per_item {
            diagnostics.append(&mut found);
        }
    }

    phase("css diagnostics");
    // Stored for the next run, unless this one said something that may
    // not hold then.
    if let (Some(run), Some(snapshot)) = (&replay_run, replay_snapshot)
        && svn_core::notes::said_since(notes_before).is_empty()
        && !svn_core::notes::said_something_once()
        && let Ok(results) = serde_json::to_value(StoredRun {
            diagnostics: diagnostics.clone(),
            program_files: program_files.clone(),
        })
    {
        let tsconfigs: Vec<PathBuf> = runs.iter().map(|run| run.tsconfig.clone()).collect();
        svn_typecheck::ts7_replay::save(run, &tsconfigs, snapshot, &consulted, results);
        phase("storing the run");
    }
    if check.timings {
        print_phases(&phases.borrow(), started);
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

/// TypeScript's "errors in the virtual code of a content-mapped file".
const VIRTUAL_CODE_PROBLEMS: u32 = 18080;

/// svelte-check's hint on the two errors a referenced project that
/// isn't built causes (`addCliProjectReferenceHint`): the compiler runs
/// without `--build`, so it reads such a project from its declaration
/// files.
fn add_project_reference_hint(diagnostic: &mut svn_typecheck::CheckDiagnostic) {
    let hint = match diagnostic.code {
        svn_typecheck::DiagnosticCode::Numeric(6305) => {
            "Hint: svelte-check matches `tsc` and requires referenced projects' declaration files (`.d.ts`) to be built first (e.g. via your workspace build). If you do not want a build step, point package exports directly to source files and remove the `references` entry from tsconfig.json."
        }
        svn_typecheck::DiagnosticCode::Numeric(6310) => {
            "Hint: TypeScript requires referenced projects to allow emit (e.g. `composite: true` and `emitDeclarationOnly: true` instead of `noEmit: true`), and their `.d.ts` files must be built before running svelte-check."
        }
        _ => return,
    };
    if !diagnostic.message.contains(hint) {
        diagnostic.message.push('\n');
        diagnostic.message.push_str(hint);
    }
}

/// A problem in a component's generated code that has no place in the
/// component (`withUnknownVirtualPosition`): reported at its start,
/// saying so.
fn at_unknown_virtual_position(diagnostic: &mut svn_typecheck::CheckDiagnostic) {
    diagnostic.line = 1;
    diagnostic.column = 1;
    diagnostic.end_line = 1;
    diagnostic.end_column = 1;
    diagnostic.position_unknown = true;
    diagnostic
        .message
        .push_str("\n(in code generated for this Svelte file, without a corresponding location)");
}

/// `path` with `.` and `..` folded without touching the filesystem, so
/// a diagnostic's file (relative to the workspace, as the compiler
/// prints it) equals the program's own path for the file.
pub(crate) fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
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

/// A message with each `<Name>__SvelteComponent_` as `<Name>`: the
/// virtual code's name for a component's default export, which users
/// know by the component's own name (`replaceGeneratedNames`).
fn without_component_export_suffix(message: &str) -> String {
    const SUFFIX: &str = "__SvelteComponent_";
    if !message.contains(SUFFIX) {
        return message.to_string();
    }
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(at) = rest.find(SUFFIX) {
        let (before, after) = (&rest[..at], &rest[at + SUFFIX.len()..]);
        out.push_str(before);
        // Only as the end of an identifier that has a name before it.
        let named = before.ends_with(|c: char| word(c) || c == '$');
        let ends = !after.starts_with(word);
        if !(named && ends) {
            out.push_str(SUFFIX);
        }
        rest = after;
    }
    out.push_str(rest);
    out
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
        svn_typecheck::DiagnosticSource::Unlabeled
    };
    // Without a position, svelte-check reports an empty range at the
    // start of the file.
    let (line, column) = if raw.line == 0 {
        (1, 1)
    } else {
        (raw.line, raw.column)
    };
    let end_column = column + raw.span_length.unwrap_or(0);
    svn_typecheck::CheckDiagnostic {
        source_path: file,
        line,
        column,
        end_line: line,
        end_column,
        severity: raw.severity,
        code: svn_typecheck::DiagnosticCode::Numeric(raw.code),
        message: flattened_message(raw),
        source,
        code_description_url: None,
        position_unknown: raw.line == 0,
    }
}

/// What svelte-check's TypeScript 7 mode drops from a component's
/// TypeScript diagnostics (`transformDiagnostics`): all of them under a
/// CoffeeScript script; under a pug template, everything inside it and
/// the "unused" hints; the `$` label of `$:`; deprecations of generated
/// names.
struct SvelteFileRules {
    text: String,
    coffee: bool,
    pug_template: Option<(usize, usize)>,
    /// svelte2tsx fails on the component (the mapper's fallback).
    parse_failed: bool,
}

impl SvelteFileRules {
    fn read(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let coffee = top_level_tags(&text, "script")
            .any(|(open, _)| matches!(lang_attribute(open), Some("coffee" | "coffeescript")));
        let pug_template = svn_typecheck::pug_template_content(&text)
            .map(|(from, to)| (from as usize, to as usize));
        let parse_failed = content_mapper::virtual_code(path, &text, "", Default::default())
            .0
            .is_some_and(|code| code.parse_failure.is_some());
        Some(Self {
            text,
            coffee,
            pug_template,
            parse_failed,
        })
    }

    /// `bind:x` on a component prop that is not `$bindable()`: the
    /// failing assignment in the virtual code is mapped to the
    /// directive, where TypeScript says `Type '"x"' is not assignable
    /// to type …`. svelte-check says what is wrong instead
    /// (`withNonBindableMessage`).
    fn non_bindable_message(
        &self,
        d: &svn_typecheck::CheckDiagnostic,
        code: u32,
    ) -> Option<String> {
        if code != 2322 {
            return None;
        }
        let start = byte_at(&self.text, d.line, d.column);
        let end = byte_at(&self.text, d.end_line, d.end_column);
        let name = self.text.get(start..end)?.strip_prefix("bind:")?;
        let name = &name[..name
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
            .unwrap_or(name.len())];
        if name.is_empty()
            || !d
                .message
                .starts_with(&format!("Type '\"{name}\"' is not assignable to type "))
        {
            return None;
        }
        Some(format!(
            "Cannot use 'bind:' with this property. It is declared as non-bindable inside the component.\n\
             To mark a property as bindable: 'let {{ {name} = $bindable() }} = $props()'"
        ))
    }

    fn keeps(&self, d: &svn_typecheck::CheckDiagnostic) -> bool {
        let svn_typecheck::DiagnosticCode::Numeric(code) = d.code else {
            return true;
        };
        if self.coffee {
            return false;
        }
        // svelte2tsx failed and the mapper returned the script alone,
        // ignored: TypeScript's "unused" hints there are suggestions,
        // which the ignore doesn't cover, and wrong (the template's uses
        // are gone).
        if self.parse_failed && matches!(code, 6133 | 6138 | 6192 | 6196 | 6198 | 6199 | 6205) {
            return false;
        }
        let start = byte_at(&self.text, d.line, d.column);
        let end = byte_at(&self.text, d.end_line, d.end_column);
        if let Some((from, to)) = self.pug_template
            && (matches!(code, 6133 | 6192) || (from <= start && end <= to))
        {
            return false;
        }
        if code == 7028
            && self.text.get(start..end) == Some("$")
            && self.text[end..].trim_start().starts_with(':')
        {
            return false;
        }
        // Deprecations of generated names (`'$$_…'`, `'$$_….$on'`).
        !(code == 6387 && d.message.contains("'$$_"))
    }
}

/// A template comment `<!-- @ts-expect-error -->` / `<!-- @ts-ignore -->`
/// that ends its line is, for svelte2tsx's content mapper, the same
/// TypeScript directive in the virtual code, whose template keeps the
/// original line structure (`Comment.ts`). TypeScript's rule then holds
/// for the template's lines: a problem is suppressed when the nearest
/// line above it that is neither blank nor only comments holds the
/// directive, and an `@ts-expect-error` that suppressed nothing is
/// reported on its comment (2578). Our emit spreads one template line
/// over several, so the rule is applied to the mapped positions here.
/// Suggestions are never suppressed; nothing applies where TypeScript
/// doesn't check the file.
fn apply_template_directives(
    file: &Path,
    check_js: bool,
    diagnostics: &mut Vec<svn_typecheck::CheckDiagnostic>,
) {
    let Ok(source) = std::fs::read_to_string(file) else {
        return;
    };
    if !source.contains("@ts-") {
        return;
    }
    let ts = svn_parser::is_ts_svelte(&source);
    if !(ts || check_js || source.contains("@ts-check")) || source.contains("@ts-nocheck") {
        return;
    }
    let directives = template_directives(&source);
    if directives.is_empty() {
        return;
    }
    let lines: Vec<&str> = source.split('\n').collect();
    let only_comments = |line: &str| {
        let mut rest = line.trim();
        while let Some(stripped) = rest.strip_prefix("<!--") {
            let Some(end) = stripped.find("-->") else {
                return false;
            };
            rest = stripped[end + 3..].trim_start();
        }
        rest.is_empty()
    };
    let mut used = vec![false; directives.len()];
    diagnostics.retain(|d| {
        if d.source_path != file
            || d.position_unknown
            || matches!(d.severity, svn_typecheck::Severity::Hint)
        {
            return true;
        }
        let mut line = d.line.saturating_sub(1);
        while line >= 1 {
            if let Some(i) = directives.iter().position(|dir| dir.line == line) {
                used[i] = true;
                return false;
            }
            if !lines
                .get(line as usize - 1)
                .is_some_and(|text| only_comments(text))
            {
                break;
            }
            line -= 1;
        }
        true
    });
    for (directive, used) in directives.iter().zip(used) {
        if used || !directive.expect_error {
            continue;
        }
        let (line, column) = line_utf16_column(&source, directive.range.0);
        let (end_line, end_column) = line_utf16_column(&source, directive.range.1);
        diagnostics.push(svn_typecheck::CheckDiagnostic {
            source_path: file.to_path_buf(),
            line,
            column,
            end_line,
            end_column,
            severity: svn_typecheck::Severity::Error,
            code: svn_typecheck::DiagnosticCode::Numeric(2578),
            message: "Unused '@ts-expect-error' directive.".to_string(),
            source: if ts {
                svn_typecheck::DiagnosticSource::Ts
            } else {
                svn_typecheck::DiagnosticSource::Js
            },
            code_description_url: None,
            position_unknown: false,
        });
    }
}

struct TemplateDirective {
    /// 1-based line of the comment.
    line: u32,
    expect_error: bool,
    /// Byte range of the whole comment.
    range: (usize, usize),
}

/// The template's directive comments: outside the top-level `<script>`
/// and `<style>` tags, ending their line.
fn template_directives(source: &str) -> Vec<TemplateDirective> {
    let skipped: Vec<(usize, usize)> = top_level_tags(source, "script")
        .chain(top_level_tags(source, "style"))
        .map(|(_, range)| range)
        .collect();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = source[from..].find("<!--").map(|i| i + from) {
        let Some(end) = source[at + 4..].find("-->").map(|i| at + 4 + i + 3) else {
            break;
        };
        from = end;
        if skipped.iter().any(|&(s, e)| at >= s && at < e) {
            continue;
        }
        let rest = &source[end..];
        let line_rest = &rest[..rest.find('\n').unwrap_or(rest.len())];
        if !line_rest.trim().is_empty() {
            continue;
        }
        let data = source[at + 4..end - 3].trim_start();
        let directive = match data.strip_prefix("@ts-expect-error") {
            Some(after) => Some((true, after)),
            None => data.strip_prefix("@ts-ignore").map(|after| (false, after)),
        };
        let Some((expect_error, after)) = directive else {
            continue;
        };
        if after
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
        {
            continue;
        }
        out.push(TemplateDirective {
            line: source[..at].matches('\n').count() as u32 + 1,
            expect_error,
            range: (at, end),
        });
    }
    out
}

/// `<tag …>` start tags at the top level of a component, each with the
/// tag's whole range (through its end tag).
fn top_level_tags<'t>(text: &'t str, tag: &str) -> impl Iterator<Item = (&'t str, (usize, usize))> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut from = 0;
    std::iter::from_fn(move || {
        loop {
            let start = text[from..].find(&open)? + from;
            let after = text[start + open.len()..].chars().next()?;
            from = start + open.len();
            if !(after.is_whitespace() || after == '>') {
                continue;
            }
            let open_end = text[start..].find('>')? + start + 1;
            let end = text[open_end..]
                .find(&close)
                .map_or(text.len(), |i| open_end + i + close.len());
            from = end;
            return Some((&text[start..open_end], (start, end)));
        }
    })
}

/// The `lang` attribute's value in a start tag.
fn lang_attribute(open_tag: &str) -> Option<&str> {
    let at = open_tag.find("lang=")? + "lang=".len();
    let rest = &open_tag[at..];
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        rest[1..].split(quote).next()
    } else {
        rest.split(|c: char| c.is_whitespace() || c == '>').next()
    }
}

/// The byte of 1-based `line` / UTF-16 `column` in `text` (its end
/// when past it).
fn byte_at(text: &str, line: u32, column: u32) -> usize {
    utf16_offset(text, line, column).unwrap_or(text.len())
}

/// The marker TypeScript chains under a problem in virtual code with
/// no corresponding place in the original file (TS18074).
const IN_VIRTUAL_CODE: &str = "This location is in virtual code produced by the content mapper";

/// The message with its chain, as svelte-check flattens it: each level
/// on its own line, indented two spaces per level, without TS18074.
fn flattened_message(raw: &svn_typecheck::RawDiagnostic) -> String {
    let mut message = raw.message.clone();
    for line in raw
        .chain
        .iter()
        .filter(|line| !line.contains(IN_VIRTUAL_CODE))
    {
        message.push('\n');
        message.push_str(line);
    }
    message
}

/// Problems in a component's virtual code that map nowhere in it
/// (svelte-check's `postProcessCliSvelteDiagnostics`): a deprecation is
/// dropped, a store misuse is moved to the store's uses, and any other
/// is reported at 1:1 without a code frame, saying it is in generated
/// code. The virtual text is rebuilt with the mapper's own emit to see
/// which hidden store read a problem is on.
fn unmapped_diagnostics(
    file: &Path,
    raws: &[&svn_typecheck::RawDiagnostic],
    shim_prefix: &str,
) -> Vec<svn_typecheck::CheckDiagnostic> {
    let source = std::fs::read_to_string(file).ok();
    let code = source
        .as_deref()
        // The project's settings only change the component's export,
        // after every store read: the text up to there is the same
        // without them.
        .and_then(|source| {
            content_mapper::virtual_code(file, source, shim_prefix, Default::default()).0
        });
    let mut out = Vec::new();
    for raw in raws {
        // A deprecation in generated code is not the user's.
        if matches!(raw.code, 6385 | 6387) {
            continue;
        }
        let offset = code
            .as_ref()
            .and_then(|code| utf16_offset(&code.text, raw.line, raw.column));
        if let (Some(code), Some(offset), Some(source)) = (&code, offset, source.as_deref()) {
            // A hidden store read is checked even though it sits in an
            // ignore region: svelte2tsx exempts it, so that a value that
            // is no store is reported. Any other problem on it (the name
            // is a type, or not assigned yet) has no place to go.
            match store_argument_at(&code.text, offset) {
                Some(store) if matches!(raw.code, 2769 | 2345) => {
                    out.extend(store_misuse(file, source, code, store, raw));
                    continue;
                }
                Some(_) => {}
                // TypeScript's own dropping, which svelte2tsx's span map
                // asks for in these regions, leaves the "only in a
                // TypeScript file" errors of a JavaScript script (TS8xxx)
                // standing: svelte-check reports one found there.
                None if content_mapper::in_ignore_region(&code.text, offset)
                    && !(8000..9000).contains(&raw.code) =>
                {
                    continue;
                }
                None => {}
            }
        }
        let mut diagnostic = to_check_diagnostic(file.to_path_buf(), raw);
        add_project_reference_hint(&mut diagnostic);
        at_unknown_virtual_position(&mut diagnostic);
        out.push(diagnostic);
    }
    out
}

/// The store name `x` when `offset` is on the argument of a hidden
/// `let $x = __svn_store_get(x)`.
fn store_argument_at(text: &str, offset: usize) -> Option<&str> {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_ident(*c))
        .last()
        .map_or(offset, |(i, _)| i);
    let end = offset
        + text[offset..]
            .find(|c: char| !is_ident(c))
            .unwrap_or(text.len() - offset);
    let name = text.get(start..end).filter(|name| !name.is_empty())?;
    let call = format!("let ${name} = __svn_store_get(");
    text[..start].ends_with(&call).then_some(name)
}

/// svelte-check's store misuse relocation (`virtualCodeDiagnostics.ts`):
/// one diagnostic per `$x` reference that maps into the original file,
/// saying `x` isn't a store, followed by the original message.
fn store_misuse(
    file: &Path,
    source: &str,
    code: &content_mapper::VirtualCode,
    store: &str,
    raw: &svn_typecheck::RawDiagnostic,
) -> Vec<svn_typecheck::CheckDiagnostic> {
    let reference = format!("${store}");
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let message = format!(
        "Cannot use '{store}' as a store. '{store}' needs to be an object with a subscribe method on it.\n\n{}",
        flattened_message(raw)
    );
    let mut out = Vec::new();
    for (at, _) in code.text.match_indices(&reference) {
        let before = code.text[..at].chars().next_back();
        let after = code.text[at + reference.len()..].chars().next();
        if before.is_some_and(|c| is_ident(c) || c == '.') || after.is_some_and(is_ident) {
            continue;
        }
        let Some(original) = map_to_original(&code.mappings, at) else {
            continue;
        };
        if source.get(original..original + reference.len()) != Some(reference.as_str()) {
            continue;
        }
        let (line, column) = line_utf16_column(source, original);
        let (end_line, end_column) = line_utf16_column(source, original + reference.len());
        let mut diagnostic = to_check_diagnostic(file.to_path_buf(), raw);
        diagnostic.line = line;
        diagnostic.column = column;
        diagnostic.end_line = end_line;
        diagnostic.end_column = end_column;
        diagnostic.message = message.clone();
        out.push(diagnostic);
    }
    out
}

/// The original byte a virtual byte maps to through the span map: its
/// place in a verbatim span, the start of an atom's original range.
fn map_to_original(mappings: &[[u32; 5]], virtual_offset: usize) -> Option<usize> {
    let at = virtual_offset as u32;
    let span = mappings
        .iter()
        .find(|[start, len, ..]| *start <= at && at < start + len)?;
    let [v_start, _, o_start, _, kind] = *span;
    Some(if kind == 0 {
        (o_start + (at - v_start)) as usize
    } else {
        o_start as usize
    })
}

/// 1-based line and UTF-16 column of byte `offset` in `text`.
fn line_utf16_column(text: &str, offset: usize) -> (u32, u32) {
    let before = &text[..offset.min(text.len())];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let line = before.matches('\n').count() as u32 + 1;
    let column = before[line_start..].encode_utf16().count() as u32 + 1;
    (line, column)
}

/// The byte offset of 1-based `line` / UTF-16 `column` in `text`.
fn utf16_offset(text: &str, line: u32, column: u32) -> Option<usize> {
    let start = if line <= 1 {
        0
    } else {
        text.match_indices('\n')
            .nth(line as usize - 2)
            .map(|(i, _)| i + 1)?
    };
    let mut units = column.saturating_sub(1) as usize;
    let mut offset = start;
    for ch in text[start..].chars() {
        if units == 0 || ch == '\n' {
            break;
        }
        units = units.saturating_sub(ch.len_utf16());
        offset += ch.len_utf8();
    }
    Some(offset)
}

/// For each component our parser cannot read, what the project's own
/// `svelte/compiler` throws compiling it, in place of the lint pass's
/// reading: the language server compiles every component and reports
/// the error a failed compile throws (`createParserErrorDiagnostic`),
/// and nothing else of it. A component the compiler accepts keeps the
/// lint pass's diagnostics.
fn compiler_errors_for_unread_components(
    check: &Ts7Check<'_>,
    config_resolver: &svelte_config::ConfigResolver,
    per_file: &mut [NativeFileDiagnostics],
) {
    let unread: Vec<(PathBuf, String)> = per_file
        .iter()
        .filter(|pf| pf.unread)
        .filter_map(|pf| Some((pf.path.clone(), std::fs::read_to_string(&pf.path).ok()?)))
        .collect();
    if unread.is_empty() {
        return;
    }
    let Ok(mut answers) = svn_svelte_compiler::rejections(check.workspace, &unread, false) else {
        return;
    };
    // An exception's message is the JavaScript engine's own wording;
    // svelte-check runs on Node, so Node is asked again for those.
    let broke =
        |r: &svn_svelte_compiler::Rejection| r.compile_error.as_ref().is_some_and(|e| e.exception);
    if answers.iter().any(|(_, r)| broke(r)) && !svn_svelte_compiler::runtime_is_node() {
        let again: Vec<(PathBuf, String)> = unread
            .iter()
            .filter(|(path, _)| answers.iter().any(|(p, r)| p == path && broke(r)))
            .cloned()
            .collect();
        if let Ok(on_node) = svn_svelte_compiler::rejections(check.workspace, &again, true) {
            for (path, answer) in on_node {
                if let Some(slot) = answers.iter_mut().find(|(p, _)| *p == path) {
                    slot.1 = answer;
                }
            }
        }
    }
    for (path, answer) in answers {
        let Some(error) = answer.compile_error else {
            continue;
        };
        let Some(pf) = per_file.iter_mut().find(|pf| pf.path == path) else {
            continue;
        };
        let Some((_, source)) = unread.iter().find(|(p, _)| *p == path) else {
            continue;
        };
        let preprocess_configured = config_resolver.for_path(&path).preprocess_configured;
        pf.warnings.clear();
        pf.diags = compile_error_diagnostic(&path, source, error, preprocess_configured)
            .into_iter()
            .collect();
        pf.broken = true;
    }
}

/// The Svelte configs a component's projects failed to load.
struct ConfigErrors {
    /// Each config's `Error in …` message.
    messages: Vec<String>,
    /// One of its projects has a config that loaded, which the
    /// component compiles with too.
    compiles_with: Option<std::sync::Arc<svelte_config::ResolvedConfig>>,
}

/// Where a project's Svelte config is looked up from: its tsconfig's
/// directory.
fn config_directory(check: &Ts7Check<'_>, run: &svn_typecheck::ts7::ProjectRun) -> PathBuf {
    let root_directory = check.tsconfig.parent().unwrap_or(check.workspace);
    run.tsconfig
        .parent()
        .unwrap_or(root_directory)
        .to_path_buf()
}

/// Asks only for the Svelte config found from `directory`: there is no
/// component to preprocess.
fn config_probe(idx: usize, directory: &Path) -> crate::style_preprocess::Item {
    crate::style_preprocess::Item {
        idx,
        path: directory.join("config.svelte"),
        source: "".into(),
        config_directory: directory.to_path_buf(),
    }
}

/// `--config` with the directory it applies below: its own. A project
/// whose tsconfig sits in that directory's tree uses it and nothing
/// else; a project outside finds its config as without the flag
/// (`setExplicitConfigScope`).
fn explicit_config_scope<'a>(check: &Ts7Check<'a>) -> Option<(&'a Path, &'a Path)> {
    let config = check.explicit_config?;
    Some((config, config.parent()?))
}

/// The resolver with each component's config, the components whose
/// config failed to load, where each component's config was looked up
/// from, and the further configs of components that are in projects
/// with different ones.
type ProjectConfigs = (
    svelte_config::ConfigResolver,
    HashMap<PathBuf, ConfigErrors>,
    HashMap<PathBuf, PathBuf>,
    Vec<OtherConfig>,
);

/// A config a component is also compiled with: one of its projects has
/// it, after the project whose config it compiles with first.
struct OtherConfig {
    file: PathBuf,
    config: std::sync::Arc<svelte_config::ResolvedConfig>,
    /// The project's directory, where the config was looked up from.
    directory: PathBuf,
}

/// The Svelte config each component compiles with, the one of the
/// first project whose program has it, and the errors of the configs of
/// its projects that failed to load. `None` when Node can't load the
/// configs.
fn project_svelte_configs(
    check: &Ts7Check<'_>,
    runs: &[svn_typecheck::ts7::ProjectRun],
    svelte_files: &[&PathBuf],
    directories: &[PathBuf],
    facts: &[Option<svn_svelte_compiler::ConfigFacts>],
) -> Option<ProjectConfigs> {
    if svelte_files.is_empty() {
        return None;
    }
    let directory = |run: &svn_typecheck::ts7::ProjectRun| config_directory(check, run);
    let configs = ts7_svelte_config::from_facts(facts)?;
    let config_of = |run: &svn_typecheck::ts7::ProjectRun| {
        let dir = directory(run);
        directories
            .iter()
            .position(|d| *d == dir)
            .map(|at| &configs[at])
    };
    let wanted: HashSet<&PathBuf> = svelte_files.iter().copied().collect();
    let mut of_file: HashMap<PathBuf, Vec<(&ts7_svelte_config::ProjectConfig, PathBuf)>> =
        HashMap::new();
    for run in runs {
        let Some(config) = config_of(run) else {
            continue;
        };
        let dir = directory(run);
        for file in run
            .output
            .program_files
            .iter()
            .filter(|f| wanted.contains(f))
        {
            let list = of_file.entry(file.clone()).or_default();
            if !list
                .iter()
                .any(|(c, _)| std::sync::Arc::ptr_eq(&c.resolved, &config.resolved))
            {
                list.push((config, dir.clone()));
            }
        }
    }
    let mut fixed = HashMap::new();
    let mut errors = HashMap::new();
    // Where each component's config was looked up from: the project
    // whose config it compiles with.
    let mut directories = HashMap::new();
    let mut others = Vec::new();
    for (file, list) in of_file {
        others.extend(
            list.iter()
                .filter(|(c, _)| c.load_error.is_none())
                .skip(1)
                .map(|(c, dir)| OtherConfig {
                    file: file.clone(),
                    config: c.resolved.clone(),
                    directory: dir.clone(),
                }),
        );
        let compiles_with = list
            .iter()
            .find(|(c, _)| c.load_error.is_none())
            .map(|(c, dir)| (c.resolved.clone(), dir.clone()));
        let messages: Vec<String> = list
            .iter()
            .filter_map(|(c, _)| c.load_error.clone())
            .collect();
        if let Some((_, dir)) = &compiles_with {
            directories.insert(file.clone(), dir.clone());
        }
        let compiles_with = compiles_with.map(|(resolved, _)| resolved);
        fixed.insert(
            file.clone(),
            compiles_with
                .clone()
                .unwrap_or_else(|| list[0].0.resolved.clone()),
        );
        if !messages.is_empty() {
            errors.insert(
                file,
                ConfigErrors {
                    messages,
                    compiles_with,
                },
            );
        }
    }
    Some((
        check.config_resolver.with_file_configs(fixed),
        errors,
        directories,
        others,
    ))
}

/// What the language server reports on a component whose Svelte config
/// failed to load, over its first five characters.
pub(crate) fn config_load_error(path: &Path, message: &str) -> svn_typecheck::CheckDiagnostic {
    svn_typecheck::CheckDiagnostic {
        source_path: path.to_path_buf(),
        line: 1,
        column: 1,
        end_line: 1,
        end_column: 6,
        severity: svn_typecheck::Severity::Error,
        code: svn_typecheck::DiagnosticCode::Missing,
        message: message.to_string(),
        source: svn_typecheck::DiagnosticSource::Svelte,
        code_description_url: None,
        position_unknown: false,
    }
}

/// The language server's diagnostic for the error a compile threw
/// (`createParserErrorDiagnostic`): none for a message (docs link
/// included) saying something was "expected" when no preprocessor is
/// configured and the component names a language, else the message
/// with a preprocessing hint when the error lies in the script or style.
fn compile_error_diagnostic(
    path: &Path,
    source: &str,
    error: svn_svelte_compiler::CompilerDiagnostic,
    preprocess_configured: bool,
) -> Option<svn_typecheck::CheckDiagnostic> {
    let mut message = error.message;
    if message.contains("expected") {
        let (doc, _) = svn_parser::parse_sections(source);
        let (fragment, _) = svn_parser::parse_all_template_runs(source, &doc.template.text_runs);
        if !preprocess_configured && doc.has_language_attribute(&fragment) {
            return None;
        }
        // The compiler's lines are 1-based, its columns 0-based UTF-16.
        let at = (error.start.line.saturating_sub(1), error.start.column);
        let map = svn_core::PositionMap::new(source);
        let within = |range: svn_core::Range| {
            let (from, to) = map.range_positions(range);
            (from.line, from.character) <= at && at <= (to.line, to.character)
        };
        let in_script = doc.main_script().is_some_and(|s| within(s.content_range));
        let in_style = doc.style.as_ref().is_some_and(|s| within(s.content_range));
        if in_script {
            message.push_str(svn_core::diagnostic::SCRIPT_PREPROCESS_HINT);
        } else if in_style {
            message.push_str(svn_core::diagnostic::STYLE_PREPROCESS_HINT);
        }
    }
    let severity = svn_typecheck::Severity::Error;
    let (code, code_description_url) = if error.exception {
        (svn_typecheck::DiagnosticCode::Missing, None)
    } else {
        let url = crate::compiler_code_docs_url(&error.code, severity);
        (svn_typecheck::DiagnosticCode::Slug(error.code), url)
    };
    Some(svn_typecheck::CheckDiagnostic {
        source_path: path.to_path_buf(),
        line: error.start.line,
        column: error.start.column.saturating_add(1),
        end_line: error.end.line,
        end_column: error.end.column.saturating_add(1),
        severity,
        code,
        message,
        source: svn_typecheck::DiagnosticSource::Svelte,
        code_description_url,
        position_unknown: false,
    })
}

/// The Svelte compiler's diagnostics for one component: a fatal parse
/// error, or the warnings (no TypeScript preprocessing in this mode).
fn svelte_diagnostics(
    file: &Path,
    config_resolver: &svelte_config::ConfigResolver,
    compat: svn_lint::CompatFeatures,
    bidi_last_index: u32,
    compile_option_warnings: Vec<(svn_lint::Code, String)>,
) -> Option<NativeFileDiagnostics> {
    let source = std::fs::read_to_string(file).ok()?;
    svelte_diagnostics_of(
        file,
        &source,
        None,
        false,
        config_resolver,
        compat,
        bidi_last_index,
        compile_option_warnings,
    )
}

/// [`svelte_diagnostics`] of the component `source`, linted as `pre`
/// when its styles were preprocessed (mapping back), or as written
/// (`styles_as_written`: its `<style lang>` is the CSS the compiler
/// reads).
#[allow(clippy::too_many_arguments)]
fn svelte_diagnostics_of(
    file: &Path,
    source: &str,
    pre: Option<&crate::fallback_transpile::Preprocessed>,
    styles_as_written: bool,
    config_resolver: &svelte_config::ConfigResolver,
    compat: svn_lint::CompatFeatures,
    bidi_last_index: u32,
    compile_option_warnings: Vec<(svn_lint::Code, String)>,
) -> Option<NativeFileDiagnostics> {
    let text = pre.map_or(source, |p| p.text.as_str());
    let (doc, section_errors) = svn_parser::parse_sections(text);
    let (fragment, template_errors) =
        svn_parser::parse_all_template_runs(text, &doc.template.text_runs);
    let script_alloc = oxc_allocator::Allocator::default();
    let scripts = svn_parser::ScriptParses::new(&script_alloc, &doc);
    let unread = section_errors
        .iter()
        .chain(&template_errors)
        .any(|e| e.is_fatal());
    let mut diagnostics = native_diagnostics_for_parsed(
        file,
        text,
        &doc,
        &fragment,
        &scripts,
        &section_errors,
        &template_errors,
        config_resolver,
        compat,
        compile_option_warnings,
        false,
        styles_as_written || pre.is_some(),
        bidi_last_index,
        true,
        None,
    );
    // The language server (`createParserErrorDiagnostic`) keeps quiet
    // about an error the compile throws whose message (docs link
    // included) says something was "expected", when no preprocessor is
    // configured and the component names a language: it takes the
    // syntax for another preprocessor's.
    if !config_resolver.for_path(file).preprocess_configured
        && doc.has_language_attribute(&fragment)
    {
        diagnostics
            .warnings
            .retain(|w| !(w.is_error && w.message.contains("expected")));
    }
    diagnostics.unread = unread;
    match pre {
        Some(pre) => crate::map_back(diagnostics, pre, source),
        None => Some(diagnostics),
    }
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
    // The whole message chain, each line of it under the first.
    let message = flattened_message(raw).replace('\n', "\n  ");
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
    cwd: &Path,
) -> String {
    let mut seen = HashSet::new();
    let mut lines: Vec<String> = Vec::new();
    let mut codes: HashSet<u32> = HashSet::new();
    for (_, file, raw) in failures {
        let line = format_failure(cwd, file.as_deref(), raw);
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
fn missing_content_mapper(runs: &[svn_typecheck::ts7::ProjectRun], cwd: &Path) -> String {
    // What TypeScript said of the projects (an `include` it cannot
    // read, say) may be why no Svelte file is in a program.
    let mut seen = HashSet::new();
    let mut problems: Vec<String> = Vec::new();
    for run in runs {
        let project_dir = run.tsconfig.parent().unwrap_or(cwd);
        for raw in &run.output.diagnostics {
            if !matches!(raw.severity, svn_typecheck::Severity::Error) {
                continue;
            }
            let file = (!raw.file.as_os_str().is_empty())
                .then(|| lexical_normalize(&project_dir.join(&raw.file)));
            let line = format_failure(cwd, file.as_deref(), raw);
            if seen.insert(line.clone()) {
                problems.push(line);
            }
        }
    }
    let total = problems.len();
    if total > 20 {
        problems.truncate(20);
        problems.push(format!("  ... and {} more", total - 20));
    }
    let reported = if problems.is_empty() {
        String::new()
    } else {
        format!(
            "\nTypeScript reported these problems:\n{}",
            problems.join("\n")
        )
    };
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
         - or, if this tsconfig isn't meant for Svelte files, point --tsconfig (or --workspace) at the tsconfig that includes your Svelte files\n{reported}"
    )
}

#[cfg(test)]
mod tests {
    use super::without_component_export_suffix;

    #[test]
    fn a_component_is_named_as_the_user_knows_it() {
        assert_eq!(
            without_component_export_suffix(
                "Type 'typeof Button__SvelteComponent_' is not assignable to type '$$Card__SvelteComponent_'."
            ),
            "Type 'typeof Button' is not assignable to type '$$Card'."
        );
    }

    #[test]
    fn the_suffix_stays_where_it_is_not_the_end_of_a_name() {
        for kept in ["'__SvelteComponent_' alone", "Button__SvelteComponent_2"] {
            assert_eq!(without_component_export_suffix(kept), kept);
        }
    }
}
