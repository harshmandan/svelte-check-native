//! `svelte-check-native` — CLI entrypoint.
//!
//! Phase 1: minimum useful command surface.
//!
//! Currently supports `--emit-ts` (debug print of generated TypeScript) and
//! accepts the broader flag set required by the bug-fixtures and
//! upstream-sanity test runners. Type-checking diagnostics (the actual
//! purpose of the binary) land once the emit + analyze + typecheck crates
//! are wired together.

#![cfg_attr(test, allow(clippy::expect_used, clippy::unwrap_used))]

mod content_mapper;
mod css_validate;
mod discovery;
mod fallback_transpile;
mod file_selection;
mod output;
mod run_cache;
mod style_preprocess;
mod svelte_config;
mod ts7_check;
mod ts7_svelte_config;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use rayon::prelude::*;

use discovery::{discover_relevant_files, discover_svelte_files, path_is_under_node_modules};
use output::print_diagnostics;

#[derive(Parser, Debug)]
#[command(
    name = "svelte-check-native",
    version,
    about = "CLI-only type checker for Svelte 5+ projects. Powered by TypeScript's native compiler.",
    long_about = "svelte-check-native — type-check Svelte components.\n\n\
                  Both Svelte 4 (export let, $:, <slot>, on:event) and Svelte 5\n\
                  (runes) syntax are supported. A native TypeScript compiler —\n\
                  typescript 7+ (preferred) or @typescript/native-preview (tsgo)\n\
                  — must be installed in the project's node_modules, or pointed\n\
                  at via TSGO_BIN. A tsconfig/jsconfig is required (mirrors\n\
                  `svelte-check --tsgo`); --no-tsconfig and watch mode are not\n\
                  supported."
)]
struct Cli {
    /// Report only on these files (or directories). The whole project is
    /// still loaded, so imports resolve as in a full check. Relative
    /// paths are relative to the current directory. Not in upstream
    /// svelte-check.
    #[arg(value_name = "FILES")]
    files: Vec<PathBuf>,

    /// Like FILES, read from a file (`-`: stdin), one path per line or
    /// NUL-separated. An empty list checks nothing and exits 0.
    #[arg(long = "files-from", value_name = "PATH")]
    files_from: Option<PathBuf>,

    /// Workspace root to scan. Defaults to current working directory.
    /// Accepts `--projectRoot` and `--workspace-root` as upstream-compat
    /// aliases.
    #[arg(long, visible_aliases = ["projectRoot", "workspace-root"])]
    workspace: Option<PathBuf>,

    /// Path to tsconfig.json (or jsconfig.json). When omitted, walks up from
    /// `--workspace` looking for one.
    #[arg(long)]
    tsconfig: Option<PathBuf>,

    /// Path to a `svelte.config` / `vite.config` file, for projects whose
    /// config has a non-standard name or location. Relative paths resolve
    /// against `--workspace`. When given, it overrides the workspace-dir
    /// discovery (and disables nested config lookup), mirroring upstream
    /// svelte-check's `--config` (added in #3031 / #3066). For a
    /// `vite.config`, the Svelte-config surface we consume
    /// (`warningFilter`, `kit.files`, `preprocess`, `compilerOptions`) is
    /// read from the inline `sveltekit()` / `svelte()` plugin options when
    /// statically resolvable (SvelteKit 2.62+, svelte/kit#15944); otherwise
    /// it falls back to the `svelte.config`-style default export.
    /// With TypeScript 7.1+ it applies to the projects in the config
    /// file's own directory tree, which ignore nearer configs; projects
    /// outside that tree find their config as without the flag.
    #[arg(long)]
    config: Option<PathBuf>,

    /// Upstream's tsconfig-less mode. Recognised so it isn't a generic
    /// parse error, but NOT supported: like `svelte-check --tsgo`
    /// (which we mirror), a tsconfig/jsconfig is required — upstream's
    /// own tsgo path rejects `--no-tsconfig` (index.ts:441). Passing it
    /// exits 2 with a clear message rather than a clap error.
    #[arg(long = "no-tsconfig", default_value_t = false)]
    no_tsconfig: bool,

    /// Files/folders to ignore (comma-separated, relative to workspace).
    /// Upstream only honors this with `--no-tsconfig`; since we don't
    /// support that mode, `--ignore` is recognised but rejected with
    /// upstream's coupling message rather than a generic clap error.
    #[arg(long)]
    ignore: Option<String>,

    /// Watch mode. Out of scope (use an external watcher like
    /// watchexec). Recognised so it's a clear rejection, not a clap
    /// parse error.
    #[arg(long, default_value_t = false)]
    watch: bool,

    /// Watch-mode screen-clear toggle. Out of scope along with
    /// `--watch`; recognised only to give a clear rejection.
    #[arg(long = "preserveWatchOutput", default_value_t = false)]
    preserve_watch_output: bool,

    /// Output format. Accepted values match upstream svelte-check.
    /// Default is `human-verbose` interactively, or `machine` when
    /// invoked from an agent CLI (CLAUDECODE/GEMINI_CLI/CODEX_CI=1).
    /// An explicit `--output` always wins.
    #[arg(long)]
    output: Option<String>,

    /// Diagnostic-source filter: comma-separated subset of
    /// `js,svelte,css`.
    #[arg(long = "diagnostic-sources")]
    diagnostic_sources: Option<String>,

    /// Diagnostic threshold: `warning` (show all) or `error` (errors only).
    #[arg(long, default_value = "warning")]
    threshold: String,

    /// Exit non-zero on warnings.
    #[arg(long = "fail-on-warnings", default_value_t = false)]
    fail_on_warnings: bool,

    /// Exit non-zero on errors. Accepted for upstream-compat — errors
    /// always cause a non-zero exit regardless of this flag, so it's
    /// effectively a no-op in our binary. Still recognised so CI
    /// scripts ported from upstream don't reject the flag.
    #[arg(long = "fail-on-errors", default_value_t = false)]
    fail_on_errors: bool,

    /// Exit non-zero on hint-severity diagnostics. Accepted for
    /// upstream-compat. We don't currently emit hint-severity
    /// diagnostics — Svelte 5's compiler doesn't either; the
    /// severity exists in upstream's surface for future use. The
    /// flag is recognised so CI scripts ported from upstream don't
    /// reject it; it has no behavioural effect today.
    #[arg(long = "fail-on-hints", default_value_t = false)]
    fail_on_hints: bool,

    /// Compiler-warning severity overrides (`code:severity,code:severity`).
    #[arg(long = "compiler-warnings")]
    compiler_warnings: Option<String>,

    /// Drop every Svelte compiler warning whose source path contains
    /// a `node_modules/` segment. Mirrors the common upstream pattern
    /// `compilerOptions.warningFilter: (w) => !w.filename?.includes('node_modules')`.
    /// Our default workspace scan already skips `node_modules/`
    /// directories; this flag is belt-and-suspenders for cases where
    /// symlinks (e.g. pnpm workspaces) put node_modules files in
    /// scope anyway.
    #[arg(long = "ignore-node-modules-warnings", default_value_t = false)]
    ignore_node_modules_warnings: bool,

    /// Let TypeScript keep build info between runs, in our cache
    /// directory (`node_modules/.cache/svelte-check-native`).
    #[arg(long, default_value_t = false)]
    incremental: bool,

    /// Check with TypeScript 7. Always on here, so the flag changes
    /// nothing: TypeScript 7.1+ (as `typescript`, `@typescript/native`,
    /// `@typescript/native-preview` or `tsrs`) checks through content
    /// mappers; TypeScript 7.0 checks generated files and still needs
    /// TypeScript 5 or 6 as `typescript`.
    #[arg(long, default_value_t = false)]
    tsgo: bool,

    /// Use tsgo via its experimental in-process API (upstream #3036 /
    /// #3067). No-op for us — our pipeline already drives tsgo directly,
    /// so this produces output identical to the default path. Accepted
    /// (not rejected) because upstream svelte-check's own `test-sanity.js`
    /// — which we reuse byte-for-byte as the `upstream_sanity` parity gate
    /// — exercises this flag and expects the same diagnostics as without
    /// it. Dropping it broke that gate at the 32556dbf pin.
    #[arg(long = "tsgo-experimental-api", default_value_t = false)]
    tsgo_experimental_api: bool,

    /// With `--emit-ts`: print what the content mapper hands TypeScript
    /// 7.1+ for each component, in place of the generated file the
    /// TypeScript 7.0 mode checks.
    #[arg(long = "mapper-code", default_value_t = false, hide = true)]
    content_mapper: bool,

    /// Force ANSI colors.
    #[arg(long, default_value_t = false)]
    color: bool,

    /// Force no ANSI colors.
    #[arg(long = "no-color", default_value_t = false)]
    no_color: bool,

    /// Print generated TypeScript for each Svelte file (debug).
    #[arg(long = "emit-ts", default_value_t = false)]
    emit_ts: bool,

    /// Print phase-by-phase timing breakdown (discovery, parse+emit,
    /// tsgo, compiler bridge) at the end of the run.
    #[arg(long, default_value_t = false)]
    timings: bool,

    /// How to source compile warnings. `native` (default) runs our
    /// in-process Rust lint pass — no subprocess, fast. `bridge`
    /// spawns bun/node workers that import the user's `svelte/compiler`
    /// directly; slower (~+1.5-2s cold), but matches upstream
    /// byte-for-byte including `css_unused_selector` and any
    /// just-released codes our native port hasn't covered yet.
    #[arg(long = "svelte-warnings", default_value = "native")]
    svelte_warnings: String,

    /// Print resolved paths (workspace, tsconfig, tsgo, JS runtime,
    /// svelte/compiler) and exit. Useful for diagnosing "which tsgo
    /// did it pick?" issues.
    #[arg(long = "debug-paths", default_value_t = false)]
    debug_paths: bool,

    /// Print the resolved tsgo binary path + its --version output, then
    /// exit. Helps verify that TypeScript 7 is at the expected version.
    #[arg(long = "tsgo-version", default_value_t = false)]
    tsgo_version: bool,

    /// Print tsgo's extended compilation diagnostics (file/line/symbol
    /// counts, memory use, phase timings) after the normal output.
    /// Passes `--extendedDiagnostics` through to the tsgo subprocess
    /// and prints the trailing stats block verbatim. Useful for
    /// performance investigation on large projects.
    #[arg(long = "tsgo-diagnostics", default_value_t = false)]
    tsgo_diagnostics: bool,

    /// Print every `.svelte` + SvelteKit Kit file the enumeration
    /// finds (one absolute path per line), then exit. Used by the
    /// `kit_file_parity` integration test to pin our discovery
    /// against upstream's.
    #[arg(long = "list-relevant", default_value_t = false, hide = true)]
    list_relevant: bool,

    /// Surface hint-severity diagnostics — TS6133 / 6192 / 6196
    /// (declared-but-never-read / unused-imports), TS6385 / 6387
    /// (deprecation hints). Default off, mirroring upstream
    /// svelte-check's CLI writer (which drops severity ≠
    /// ERROR/WARNING per writers.ts:166-171). With this flag,
    /// tsgo gets `--noUnusedLocals` and `--noUnusedParameters`
    /// appended to its argv so the codes fire from the CLI, and
    /// the surfaced diagnostics are tagged `severity: Hint`
    /// (printed as `HINT` in machine-output, severity 4 in
    /// machine-verbose JSON), matching upstream LS's
    /// `getSuggestionDiagnostics` semantics. Required for the
    /// `language-server`-style fixtures that expect hint codes
    /// (`$bindable-reassign.v5`, `deprecated-unused-hints`,
    /// etc.).
    #[arg(long = "include-suggestions", default_value_t = false)]
    include_suggestions: bool,

    /// TSGO-ENHANCEMENT: turn off the tsgo-mode enhancement checks (the
    /// `svn-enhance` divergences from `svelte-check --tsgo`, e.g. reporting
    /// missing `.svelte` imports). Also settable via the `SVN_DISABLE_ENHANCE`
    /// env var. A safety valve for a feature that intentionally diverges;
    /// see the `svn-enhance` crate docs.
    #[arg(long = "disable-enhance", default_value_t = false)]
    disable_enhance: bool,

    /// TSGO-ENHANCEMENT: type the `.svelte` components the project
    /// imports from other workspace packages, as the default
    /// `svelte-check` engine does (`svelte-check --tsgo` leaves them
    /// unresolved or `any`). Off by default: their props are then
    /// type-checked at every use, which can take far longer than the
    /// rest of the run. Also settable via the `SVN_EXTERNAL_COMPONENTS`
    /// env var. `--disable-enhance` wins over it.
    #[arg(long = "external-components", default_value_t = false)]
    external_components: bool,
}

/// Stack for each thread the check runs on. The script parser and the
/// tree walks recurse once per level of nesting, and a generated type
/// or expression can nest thousands deep. The memory is reserved, not
/// used, until a thread goes that deep.
const DEEP_STACK: usize = 256 * 1024 * 1024;

/// The stacks asked for, largest first. A system that commits reserved
/// memory up front (Linux with `vm.overcommit_memory=2`) may refuse
/// [`DEEP_STACK`] for every thread, and a smaller stack still holds far
/// more nesting than the platform default.
/// The argument TypeScript starts the binary with as a content mapper.
const CONTENT_MAPPER_ARG: &str = "--content-mapper";

const STACK_SIZES: [usize; 3] = [DEEP_STACK, 64 * 1024 * 1024, 16 * 1024 * 1024];

fn main() -> ExitCode {
    // The check runs inside a pool of its own, so it and every parallel
    // iteration in it get the stacks the pool was built with. Rayon's
    // global pool can be configured once only, and a failed attempt
    // leaves it unusable, so a refused size could not be retried there.
    let pool = first_that_builds(&STACK_SIZES, |size| {
        rayon::ThreadPoolBuilder::new()
            .stack_size(size)
            .build()
            .ok()
    });
    // Started by TypeScript as the project's content mapper (the
    // TypeScript 7 mode): not a check, and not a flag users pass.
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new(CONTENT_MAPPER_ARG)) {
        content_mapper::serve(pool.map(|(_, pool)| pool));
        return ExitCode::SUCCESS;
    }
    let Some((stack, pool)) = pool else {
        eprintln!(
            "svelte-check-native: could not start threads with room for deeply nested \
             input; checking on the platform's default stacks"
        );
        return finished(std::panic::catch_unwind(run));
    };
    if stack < DEEP_STACK {
        eprintln!(
            "svelte-check-native: could not reserve {} MiB stacks for the check's threads; \
             using {} MiB, which very deeply nested input can overflow",
            DEEP_STACK >> 20,
            stack >> 20
        );
    }
    finished(std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || pool.install(run),
    )))
}

/// The first of `sizes` that `build` succeeds with, and what it built.
fn first_that_builds<T>(
    sizes: &[usize],
    mut build: impl FnMut(usize) -> Option<T>,
) -> Option<(usize, T)> {
    sizes
        .iter()
        .find_map(|&size| build(size).map(|built| (size, built)))
}

/// The exit code of a check that ran to its end or panicked.
fn finished(run: std::thread::Result<ExitCode>) -> ExitCode {
    match run {
        Ok(code) => code,
        // The check panicked; the panic has been printed. The run
        // failed, and says so the way every failed run does.
        Err(_) => {
            eprintln!("svelte-check failed");
            ExitCode::from(1)
        }
    }
}

fn run() -> ExitCode {
    let cli = Cli::parse();

    // Reject recognised-but-unsupported upstream flags with a clear
    // message instead of a generic clap parse error. Watch mode is out
    // of scope (CLAUDE.md — use an external watcher). `--no-tsconfig`
    // and `--ignore` are tsconfig-less-mode surface that upstream's own
    // tsgo path rejects (a tsconfig is required), and we mirror
    // `svelte-check --tsgo`.
    if cli.watch || cli.preserve_watch_output {
        eprintln!(
            "svelte-check-native: watch mode is not supported. Run an external \
             watcher (e.g. `watchexec -- svelte-check-native`) instead."
        );
        return ExitCode::from(2);
    }
    if cli.ignore.is_some() {
        // Upstream: `--ignore` only takes effect with `--no-tsconfig`
        // (options.ts:88). Since we don't support that mode, `--ignore`
        // can never apply — surface upstream's exact constraint.
        eprintln!(
            "svelte-check-native: --ignore only has an effect when using \
             --no-tsconfig, which is not supported (a tsconfig is required)."
        );
        return ExitCode::from(2);
    }
    // Coding agents set marker env vars on the tools they spawn; like
    // upstream, `CLAUDECODE=1` makes machine output the default.
    //
    // The override only fires when the user didn't pass `--output`. An
    // explicit `--output machine-verbose` (e.g. from scripts/bench.mjs)
    // must reach the formatter unchanged.
    let in_agent_cli = std::env::var("CLAUDECODE").as_deref() == Ok("1");
    const OUTPUT_FORMATS: [&str; 4] = ["human", "human-verbose", "machine", "machine-verbose"];
    let output = cli
        .output
        .clone()
        .filter(|o| OUTPUT_FORMATS.contains(&o.as_str()))
        .unwrap_or_else(|| {
            if in_agent_cli {
                "machine".to_string()
            } else {
                "human-verbose".to_string()
            }
        });

    let workspace_arg = cli
        .workspace
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    // Canonicalize so subsequent walk-up logic (tsgo discovery, tsconfig
    // search) traverses real filesystem ancestors. Without this, a relative
    // workspace like `./test-success` walks `.parent()` → `./` → `""` →
    // None and never reaches actual node_modules locations.
    //
    // Uses `dunce::canonicalize` so on Windows drive paths come back as
    // `D:\…` rather than the verbatim `\\?\D:\…` form. tsgo silently skips
    // a workspace root passed in verbatim form and our lexical include-
    // glob matching (forward slashes in user patterns) doesn't survive
    // the prefix either — "0 files, 0 errors" on Windows traces back here.
    if let Ok(cwd) = std::env::current_dir() {
        // `path.resolve(workspace)`: absolute, `.`/`..` folded lexically.
        let mut shown = PathBuf::new();
        for part in cwd.join(&workspace_arg).components() {
            match part {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    shown.pop();
                }
                other => shown.push(other),
            }
        }
        output::set_shown_workspace(shown);
    }
    let workspace = match dunce::canonicalize(&workspace_arg) {
        Ok(p) => p,
        Err(err) => {
            eprintln!(
                "svelte-check-native: cannot resolve workspace {}: {err}",
                workspace_arg.display()
            );
            return ExitCode::from(2);
        }
    };

    if cli.emit_ts {
        // What the content mapper writes in TypeScript 7 mode.
        svn_emit::set_content_mapper_mode(cli.content_mapper);
        return run_emit_ts(&workspace);
    }

    if cli.tsgo_version {
        return run_tsgo_version(&workspace);
    }

    if cli.list_relevant {
        let (svelte, kit) = discover_relevant_files(&workspace);
        for p in svelte.iter().chain(kit.iter()) {
            println!("{}", p.display());
        }
        return ExitCode::from(0);
    }

    let selection =
        match file_selection::FileSelection::from_args(&cli.files, cli.files_from.as_deref()) {
            Ok(selection) => selection,
            Err(message) => {
                eprintln!("svelte-check-native: {message}");
                return ExitCode::from(2);
            }
        };
    // Never a full check: the caller named files, and none can be checked.
    if selection.as_ref().is_some_and(|files| files.is_empty()) {
        return render_runs(
            &workspace,
            Vec::new(),
            &output,
            resolve_color_mode(cli.color, cli.no_color),
            &cli.threshold,
            cli.fail_on_warnings,
            None,
        );
    }

    // Which mode `svelte-check --tsgo` runs (`options.ts`,
    // `typescriptVersions.ts`): its TypeScript 7 mode (content mappers)
    // when the project's TypeScript 7 is 7.1 or newer, else the
    // generated-source mode, for TypeScript 7.0, which needs TypeScript 5
    // or 6 as `typescript`. `TSGO_BIN` pins the engine and skips the
    // switch: the generated-source mode, whatever is installed.
    let tsconfig_lookup =
        (!cli.no_tsconfig).then(|| resolve_tsconfig(&workspace, cli.tsconfig.as_deref()));
    let project_dir = match &tsconfig_lookup {
        Some(Ok(path)) => path.parent().unwrap_or(&workspace).to_path_buf(),
        _ => workspace.clone(),
    };
    let engine_pinned = std::env::var_os("TSGO_BIN").is_some();
    // svelte-check reads `typescript` from its own install location. Ours
    // is the wrapper package, which names its directory: the platform
    // binary is a package of its own, and where each package has a
    // directory of its own (pnpm's global virtual store) no directory
    // above the binary holds the peers linked beside the wrapper.
    // Without the wrapper it is the binary's own directory, links
    // followed first: a binary linked into another directory is still
    // installed where the link points.
    let own_location = std::env::var_os("SVN_PACKAGE_DIR")
        .and_then(|dir| dunce::canonicalize(dir).ok())
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|exe| dunce::canonicalize(exe).ok())
                .and_then(|exe| exe.parent().map(Path::to_path_buf))
        })
        .unwrap_or_else(|| project_dir.clone());
    let selected_ts7 = if engine_pinned {
        None
    } else {
        svn_typecheck::ts_version::selected_typescript7(&own_location, &project_dir)
    };
    let ts7_mode = selected_ts7.is_some();

    if let Some(selected) = &selected_ts7 {
        if let Some(code) = validate_ts7_options(&cli, selected, &tsconfig_lookup) {
            return code;
        }
    } else {
        if cli.no_tsconfig {
            eprintln!(
                "svelte-check-native: --no-tsconfig is not supported. A tsconfig/\
                 jsconfig is required (this mirrors `svelte-check --tsgo`, whose \
                 tsgo path also requires one)."
            );
            return ExitCode::from(2);
        }
        if cli.tsgo_experimental_api {
            // Accepted for drop-in compat (upstream's test-sanity.js passes
            // it), but it selects nothing: every run checks the way
            // `svelte-check --tsgo` does. Upstream's API mode serves `.svelte`
            // types through a filesystem proxy and can report different
            // results, so the notice says which mode the output matches.
            // Printed in warning yellow (33) — same color the tool uses for
            // WARNING diagnostics — honoring --color/--no-color; Auto checks
            // stderr since the notice goes there.
            let color = match resolve_color_mode(cli.color, cli.no_color) {
                ColorMode::Always => true,
                ColorMode::Never => false,
                ColorMode::Auto => std::io::IsTerminal::is_terminal(&std::io::stderr()),
            };
            let msg = "svelte-check-native: --tsgo-experimental-api is ignored — results match `svelte-check --tsgo` and can differ from upstream's API mode.";
            if color {
                eprintln!("\x1b[33m{msg}\x1b[0m");
            } else {
                eprintln!("{msg}");
            }
        }
    }

    let tsconfig = match tsconfig_lookup {
        Some(Ok(path)) => path,
        Some(Err(msg)) => {
            if msg.ends_with("svelte-check failed") {
                eprintln!("Error: {msg}");
            } else {
                eprintln!("svelte-check-native: {msg}");
            }
            return ExitCode::from(2);
        }
        // `--no-tsconfig` was rejected above in either mode.
        None => return ExitCode::from(2),
    };

    let mut typescript7_package = PathBuf::new();
    if ts7_mode {
        match set_up_ts7(&own_location, &tsconfig, &output) {
            Ok(package) => typescript7_package = package,
            Err(code) => return code,
        }
    } else if !engine_pinned
        && let Some(problem) = svn_typecheck::ts_version::typescript6_problem(&own_location)
    {
        output::print_failure(&output, "Error", &problem);
        return ExitCode::from(1);
    }
    // The generated-source mode's compiler is the one svelte-check's
    // `--tsgo` picks: from the project before our own location, and
    // only a package that is what its directory's name says. Where that
    // finds none (an install that links nothing into `node_modules`),
    // the wider search of `discover` still runs.
    if !ts7_mode
        && !engine_pinned
        && std::env::var_os("SVN_ENGINE").is_none()
        && let Some(binary) =
            svn_typecheck::ts_version::tsgo_typescript(&own_location, &project_dir).and_then(
                |native| svn_typecheck::discovery::binary_of_package(native.package_json.parent()?),
            )
    {
        svn_typecheck::discovery::set_engine_override(binary);
    }
    if cli.debug_paths {
        return run_debug_paths(&workspace, Some(&tsconfig));
    }

    let diagnostic_sources = match parse_diagnostic_sources(cli.diagnostic_sources.as_deref()) {
        Ok(s) => s,
        Err(msg) => {
            eprintln!("svelte-check-native: {msg}");
            return ExitCode::from(2);
        }
    };
    let compiler_warnings = parse_compiler_warnings(cli.compiler_warnings.as_deref());
    let color = resolve_color_mode(cli.color, cli.no_color);

    // Tier 2: static analysis of svelte.config.js. Single parse →
    // single AST → both extractors (warningFilter for compiler-
    // warning filtering, kit.files for discovery overrides). When
    // found and parseable, both feed downstream — warningFilter
    // augments --compiler-warnings at the filter stage; kit.files
    // paths drive the discovery walker's hooks/params recognition.
    // `--config` overrides the workspace-dir discovery of a Svelte config
    // (upstream svelte-check #3031 / #3066). When given, resolve it
    // against the workspace and require it to exist (invocation error,
    // exit 2 — mirrors upstream's `getConfig` throw); otherwise fall
    // back to discovery.
    // Resolve which config supplies the Svelte/Kit settings, preferring
    // a `vite.config.*`'s inline `sveltekit()` / `svelte()` plugin
    // options over `svelte.config.js` (SvelteKit 2.62+, svelte/kit#15944;
    // mirrors upstream `@sveltejs/load-config`, which reads the Vite
    // plugin's `api.options` first and only falls back to
    // `svelte.config.js` when the plugin exposes no inline options).
    let (analysed_config, svelte_config_summary): (
        Option<PathBuf>,
        svelte_config::SvelteConfigSummary,
    ) = if let Some(p) = cli.config.as_deref() {
        // `--config` names an explicit svelte.config OR vite.config file
        // (upstream svelte-check #3031 / #3066). Require it to exist
        // (exit 2, mirroring upstream's `getConfig` throw), then try the
        // vite-plugin form first and fall back to the svelte.config form.
        let resolved = if p.is_absolute() {
            p.to_path_buf()
        } else {
            workspace.join(p)
        };
        // Without `.` and `..`, as svelte-check resolves it: the
        // directory it applies below is compared with each project's.
        let resolved = ts7_check::lexical_normalize(&resolved);
        if !resolved.is_file() {
            eprintln!(
                "svelte-check-native: could not find config file at {}",
                resolved.display()
            );
            return ExitCode::from(2);
        }
        let summary = svelte_config::analyse_vite_config(&resolved).unwrap_or_else(|| {
            let mut summary = svelte_config::analyse_with_kit_files(&resolved);
            // A vite.config whose plugin options can't be read statically
            // gives the bridge nothing to import; it looks for a
            // svelte.config itself, as it does without `--config`.
            if svelte_config::is_vite_config_file(&resolved) {
                summary.bridge = svn_svelte_compiler::BridgeConfig::default();
            }
            summary
        });
        (Some(resolved), summary)
    } else if let Some((path, summary)) = svelte_config::find_vite_config(&workspace)
        .and_then(|p| svelte_config::analyse_vite_config(&p).map(|s| (p, s)))
    {
        (Some(path), summary)
    } else if let Some(path) = svelte_config::find_svelte_config(&workspace) {
        let summary = svelte_config::analyse_with_kit_files(&path);
        (Some(path), summary)
    } else {
        (
            None,
            svelte_config::SvelteConfigSummary {
                // svelte-check's TypeScript 7 mode keeps TypeScript out
                // of the fallback preprocessing: Svelte parses it itself.
                ts_scripts_transpiled: !ts7_mode
                    && svelte_config::ResolvedConfig::without_config().ts_scripts_transpiled,
                ..svelte_config::SvelteConfigSummary::default()
            },
        )
    };
    // What `--svelte-warnings bridge` compiles with: the config the
    // summary came from, or its own lookup when there is none.
    let bridge_config = svelte_config_summary.bridge.clone();
    if let Some(cfg) = &analysed_config {
        warn_partial_warning_filter(cfg, &svelte_config_summary.warning_filter_plan);
    }
    // Per-file nearest-config resolution for warningFilter + runes
    // (upstream resolves each document's config via upward search from
    // the file's directory — nearest wins, no merging). The
    // workspace-root resolution above is the fallback; an explicit
    // `--config` pins it for every file.
    let mut config_resolver = svelte_config::ConfigResolver::new(
        workspace.clone(),
        svelte_config::ResolvedConfig {
            warning_filter_plan: svelte_config_summary.warning_filter_plan,
            runes: svelte_config_summary.runes,
            experimental_async: svelte_config_summary.experimental_async,
            ts_scripts_transpiled: svelte_config_summary.ts_scripts_transpiled,
            preprocess_configured: svelte_config_summary.preprocess_configured,
            compile_options: svelte_config_summary.compile_options.clone(),
        },
        cli.config.is_some(),
        analysed_config.is_some(),
    );
    // The config svelte-check reads the kit file settings from: the
    // explicit one, else the workspace's own (a vite.config first).
    // Mapper mode never generates Kit route overlays. Loading Vite here
    // would execute a project's config twice and consult an unrelated cache.
    let kit_config = match cli.config.as_deref() {
        _ if ts7_mode => None,
        Some(_) => analysed_config.clone(),
        None => svelte_config::find_vite_config(&workspace),
    };
    let kit_files_settings = match kit_config
        .as_deref()
        .and_then(|config| svelte_config::sveltekit_plugin(config).map(|plugin| (config, plugin)))
    {
        Some((config, plugin)) => {
            // Options the static reading could not resolve (not read from
            // this config, or a computed `files`) are read by loading the
            // config, as svelte-check does.
            let read_statically = analysed_config.as_deref() == Some(config)
                && !svelte_config_summary.kit_files_unresolved;
            let settings = if plugin.has_options && !read_statically {
                // Loading it starts Node and Vite, so the answer is kept
                // beside the other caches until a file it came from changes.
                let stored = (!run_cache::disabled()).then(|| {
                    svn_typecheck::cache::CacheLayout::for_workspace(&workspace)
                        .root
                        .join("kit-files.json")
                });
                svelte_config::execute_vite_kit_files(config, stored.as_deref())
                    .unwrap_or(svelte_config_summary.kit_files_settings)
            } else {
                svelte_config_summary.kit_files_settings
            };
            let root = plugin.root;
            settings.resolved_against(&dunce::canonicalize(&root).unwrap_or(root))
        }
        None => svelte_config_summary.kit_files_settings,
    };
    // Key `$$render_<hash>` names to workspace-relative paths so the
    // emitted overlay (and the committed emit snapshots) don't depend
    // on where the checkout lives on disk.
    svn_emit::set_render_hash_root(&workspace);
    svn_emit::set_svelte_major(svn_typecheck::workspace_svelte_major(&workspace));
    svn_typecheck::set_incremental(cli.incremental);

    let svelte_warnings_mode = match cli.svelte_warnings.as_str() {
        "bridge" => SvelteWarningsMode::Bridge,
        "native" => SvelteWarningsMode::Native,
        other => {
            eprintln!(
                "svelte-check-native: unknown --svelte-warnings value `{other}` (expected native or bridge)"
            );
            return ExitCode::from(2);
        }
    };

    // Validate the threshold value. Upstream warns and falls back to
    // "warning" rather than hard-failing (options.ts::getThreshold).
    let threshold = match cli.threshold.as_str() {
        "error" | "warning" => cli.threshold.as_str(),
        other => {
            eprintln!("Invalid threshold \"{other}\", using \"warning\" instead");
            "warning"
        }
    };

    if ts7_mode {
        return ts7_check::run(&ts7_check::Ts7Check {
            workspace: &workspace,
            tsconfig: &tsconfig,
            output_format: &output,
            threshold,
            fail_on_warnings: cli.fail_on_warnings,
            sources: diagnostic_sources,
            compiler_overrides: &compiler_warnings,
            color,
            config_resolver: &config_resolver,
            explicit_config: cli.config.as_ref().and(analysed_config.as_deref()),
            include_suggestions: cli.include_suggestions,
            timings: cli.timings,
            typescript_package: &typescript7_package,
            selection: selection.as_ref(),
        });
    }

    run_typecheck(
        &workspace,
        &tsconfig,
        &output,
        threshold,
        cli.fail_on_warnings,
        diagnostic_sources,
        &compiler_warnings,
        color,
        cli.timings,
        cli.tsgo_diagnostics,
        svelte_warnings_mode,
        cli.ignore_node_modules_warnings,
        &mut config_resolver,
        &kit_files_settings,
        &bridge_config,
        cli.include_suggestions,
        // TSGO-ENHANCEMENT: kill-switch — flag OR env var.
        cli.disable_enhance || std::env::var_os("SVN_DISABLE_ENHANCE").is_some(),
        // TSGO-ENHANCEMENT: opt-in — flag OR env var.
        cli.external_components || std::env::var_os("SVN_EXTERNAL_COMPONENTS").is_some(),
        cli.config.as_ref().and(analysed_config.as_deref()),
        selection.as_ref(),
    )
}

/// Stderr notice for a `warningFilter` that only partially translated —
/// shared by the workspace-root config and any nested configs the
/// per-file resolver discovers.
fn warn_partial_warning_filter(config_path: &Path, plan: &svelte_config::WarningFilterPlan) {
    if !plan.partial {
        return;
    }
    eprintln!(
        "svelte-check-native: partial `warningFilter` in {} — one or more branches couldn't be translated. Unrecognised: `{}`. Add `--compiler-warnings code:ignore,…` to cover the rest.",
        config_path.display(),
        plan.unrecognised_excerpt.as_deref().unwrap_or("?")
    );
}

/// How to source compile warnings. Drives the bridge-vs-native
/// dispatch inside `run_typecheck`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SvelteWarningsMode {
    /// Fallback: spawn the multi-worker Node bridge against the
    /// user's `svelte/compiler`. Slower than native but matches
    /// upstream byte-for-byte (including `css_unused_selector` and
    /// any just-released codes our native port hasn't covered yet).
    Bridge,
    /// Default: run the native Rust lint pass in-process.
    Native,
}

/// Tri-state color mode resolved from `--color` / `--no-color` / isatty.
///
/// `--no-color` wins (most defensive — explicit opt-out always honored).
/// `--color` forces ANSI even when stdout is piped (useful for CI tools
/// that render ANSI in their UI). Otherwise auto-detect via isatty.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ColorMode {
    Always,
    Never,
    Auto,
}

impl ColorMode {
    /// picocolors' `isColorSupported`, which decides upstream's colours:
    /// `--no-color` or `NO_COLOR` turn colour off, `--color` or
    /// `FORCE_COLOR` turn it on, and otherwise it is on for Windows, a
    /// terminal whose `TERM` isn't `dumb`, or CI.
    pub(crate) fn use_color(self) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Auto => {
                env_set("FORCE_COLOR")
                    || cfg!(windows)
                    || (std::io::IsTerminal::is_terminal(&std::io::stdout())
                        && std::env::var("TERM").as_deref() != Ok("dumb"))
                    || env_set("CI")
            }
        }
    }
}

/// A JavaScript `!!process.env[name]`: set and non-empty.
fn env_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

fn resolve_color_mode(force_on: bool, force_off: bool) -> ColorMode {
    if force_off || env_set("NO_COLOR") {
        ColorMode::Never
    } else if force_on {
        ColorMode::Always
    } else {
        ColorMode::Auto
    }
}

/// `--debug-paths`: print every resolved binary / file the run would
/// use, then exit. Useful when "which tsgo did it pick?" or "is bun
/// even being found?" comes up.
/// svelte-check's checks of the CLI args in its TypeScript 7 mode
/// (`validateTs7Options`): the API mode and `--no-tsconfig` are errors,
/// and a tsconfig is required. Like upstream's (an uncaught `Error`),
/// they go to stderr and exit 1.
fn validate_ts7_options(
    cli: &Cli,
    selected: &svn_typecheck::ts_version::SelectedTs7,
    tsconfig: &Option<Result<PathBuf, String>>,
) -> Option<ExitCode> {
    let reason = format!(
        "With TypeScript {} ({}), svelte-check uses its TypeScript 7 content-mapper backend, which",
        selected.version, selected.module_name
    );
    let conflicts: Vec<&str> = [
        (cli.tsgo_experimental_api, "--tsgo-experimental-api"),
        (cli.no_tsconfig, "--no-tsconfig"),
    ]
    .into_iter()
    .filter_map(|(set, flag)| set.then_some(flag))
    .collect();
    if !conflicts.is_empty() {
        eprintln!(
            "Error: Invalid svelte-check CLI args: {reason} cannot be used with {}",
            conflicts.join(", ")
        );
        return Some(ExitCode::from(1));
    }
    if matches!(tsconfig, Some(Err(_))) && cli.tsconfig.is_none() {
        eprintln!(
            "Error: Invalid svelte-check CLI args: {reason} requires a tsconfig/jsconfig file"
        );
        return Some(ExitCode::from(1));
    }
    None
}

/// The TypeScript 7 mode's setup (`ts7/index.ts`): Svelte 5 only, the
/// project's TypeScript 7.1+, and the banner on stderr. Failures are
/// `SvelteCheckTs7Error`s. The resolved compiler checks the project.
fn set_up_ts7(
    own_location: &Path,
    tsconfig: &Path,
    output_format: &str,
) -> Result<PathBuf, ExitCode> {
    use svn_typecheck::ts_version;
    let failure = |message: &str| {
        output::print_failure(output_format, "SvelteCheckTs7Error", message);
        Err(ExitCode::from(1))
    };
    let dir = tsconfig.parent().unwrap_or(tsconfig);
    if let Some(problem) = ts_version::svelte4_problem(dir) {
        return failure(&problem);
    }
    let package = match ts_version::resolve_typescript7(own_location, dir) {
        Ok(package) => package,
        Err(problem) => return failure(&problem),
    };
    eprintln!(
        "svelte-check: experimental TypeScript 7 support, with TypeScript {} ({})",
        package.version, package.module_name
    );
    let binary = package
        .package_json
        .parent()
        .and_then(svn_typecheck::discovery::binary_of_package);
    match binary {
        Some(binary) => svn_typecheck::discovery::set_engine_override(binary),
        None => {
            return failure(&format!(
                "Unsupported TypeScript version {} ({}): it has no compiler to run.",
                package.version,
                package.package_json.display()
            ));
        }
    }
    // The compiler's package: a content mapper that parses scripts with
    // TypeScript is told to use this one.
    Ok(package
        .package_json
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default())
}

fn run_debug_paths(workspace: &Path, tsconfig: Option<&Path>) -> ExitCode {
    println!("workspace:        {}", workspace.display());
    match tsconfig {
        Some(p) => println!("tsconfig:         {}", p.display()),
        None => println!("tsconfig:         <none>"),
    }
    match svn_typecheck::discover(workspace) {
        Ok(bin) => println!("tsgo:             {}", bin.path.display()),
        Err(e) => println!("tsgo:             <not found> ({e})"),
    }
    // The svelte-compiler crate keeps its discovery internal; report
    // best-effort by checking the same env var + PATH lookups it does.
    let runtime = std::env::var("SVN_JS_RUNTIME").ok();
    if let Some(r) = &runtime {
        println!("js runtime:       {r} (from SVN_JS_RUNTIME)");
    } else if let Ok(p) = which_on_path("bun") {
        println!("js runtime:       {} (bun)", p.display());
    } else if let Ok(p) = which_on_path("node") {
        println!("js runtime:       {} (node)", p.display());
    } else {
        println!("js runtime:       <not found> (compiler warnings will be skipped)");
    }
    ExitCode::from(0)
}

/// `--tsgo-version`: print resolved binary path + `tsgo --version`,
/// exit. No type-checking happens.
fn run_tsgo_version(workspace: &Path) -> ExitCode {
    let bin = match svn_typecheck::discover(workspace) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("svelte-check-native: tsgo not found: {e}");
            return ExitCode::from(2);
        }
    };
    println!("tsgo binary: {}", bin.path.display());
    // The discovery layer flags JS-wrapper installs (`tsc` under
    // node_modules/typescript/bin/) with
    // `needs_node = true`. Those can't be exec'd directly — we have
    // to spawn `node <path>` instead. The main type-check path at
    // runner.rs honors this; missing it here meant
    // `--tsgo-version` failed to launch on JS-wrapper-only installs
    // (rare today since npm pulls a platform-native package, but
    // still real for environments that opt out of platform packages).
    let output = if bin.needs_node {
        std::process::Command::new("node")
            .arg(&bin.path)
            .arg("--version")
            .output()
    } else {
        std::process::Command::new(&bin.path)
            .arg("--version")
            .output()
    };
    match output {
        Ok(o) => {
            let stdout = String::from_utf8_lossy(&o.stdout);
            let stderr = String::from_utf8_lossy(&o.stderr);
            if !stdout.trim().is_empty() {
                println!("tsgo version: {}", stdout.trim());
            }
            if !stderr.trim().is_empty() {
                eprintln!("{}", stderr.trim());
            }
            if o.status.success() {
                ExitCode::from(0)
            } else {
                ExitCode::from(1)
            }
        }
        Err(e) => {
            eprintln!("svelte-check-native: failed to invoke tsgo: {e}");
            ExitCode::from(2)
        }
    }
}

/// Tiny `which` reimplementation to avoid pulling in a dep solely for
/// `--debug-paths`. Walks `PATH` looking for an executable.
fn which_on_path(name: &str) -> std::io::Result<PathBuf> {
    let path = std::env::var_os("PATH")
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "PATH not set"))?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        name.to_string(),
    ))
}

/// Which diagnostic sources are active. Defaults to all-enabled.
///
/// `--diagnostic-sources "js,svelte"` switches off `css` (and disables
/// any source not named in the list). `js` covers TS too — they share
/// the same backend for us.
#[derive(Debug, Clone, Copy)]
struct DiagnosticSources {
    js: bool,
    svelte: bool,
    css: bool,
}

/// Parse `--diagnostic-sources "js,svelte"` into the enabled sources.
///
/// As svelte-check does, only the exact names `js`, `css` and `svelte`
/// count; empty and unknown entries are dropped. Without the option
/// every source is on.
fn parse_diagnostic_sources(spec: Option<&str>) -> Result<DiagnosticSources, String> {
    let Some(spec) = spec else {
        // Every source is on by default, matching svelte-check's
        // `['js', 'css', 'svelte']`.
        return Ok(DiagnosticSources {
            js: true,
            svelte: true,
            css: true,
        });
    };
    let mut sources = DiagnosticSources {
        js: false,
        svelte: false,
        css: false,
    };
    for entry in spec.split(',') {
        match entry.trim() {
            "js" => sources.js = true,
            "svelte" => sources.svelte = true,
            "css" => sources.css = true,
            _ => {}
        }
    }
    Ok(sources)
}

/// Per-compiler-warning severity override map.
///
/// `--compiler-warnings "css-unused-selector:ignore,unused-export-let:error"`
/// → `{ "css-unused-selector": Ignore, "unused-export-let": Error }`.
/// Anything not listed keeps its compiler-default severity (`warning`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompilerWarningOverride {
    Ignore,
    Error,
}

/// Apply a per-code override to a single compiler-warning severity.
/// Returns `None` if the override is `Ignore` (caller should drop the
/// diagnostic).
/// Build the `codeDescription.href` URL for a Svelte-compiler
/// diagnostic. Mirrors upstream svelte-check's `getCodeDescription`
/// (`svelte-check/dist/src/index.js:112550`):
///
/// - Warnings route to `compiler-warnings#<code>`.
/// - Errors route to `compiler-errors#<code>`.
/// - Code must start with a lowercase ASCII letter AND contain `_` or
///   `-`. Filters out numeric TS codes and opaque `unknown` slugs
///   that don't correspond to documented anchors.
/// - Hyphens in the code are normalized to underscores before
///   joining with the URL (matches the svelte.dev doc-anchor naming
///   convention).
///
/// Returns `None` when the code doesn't match upstream's filter —
/// emitting a URL for an undocumented code would send users to a
/// 404 anchor, worse than no link.
fn compiler_code_docs_url(code: &str, severity: svn_typecheck::Severity) -> Option<String> {
    let mut chars = code.chars();
    let first = chars.next()?;
    if !first.is_ascii_lowercase() {
        return None;
    }
    if !code.contains('_') && !code.contains('-') {
        return None;
    }
    let base = match severity {
        svn_typecheck::Severity::Error => "https://svelte.dev/docs/svelte/compiler-errors#",
        // Hint-severity diagnostics surface only via tsgo
        // (`--include-suggestions`), never via the Svelte compiler,
        // so they shouldn't reach this svelte-doc URL builder. Treat
        // any non-error severity as warning for URL purposes.
        svn_typecheck::Severity::Warning | svn_typecheck::Severity::Hint => {
            "https://svelte.dev/docs/svelte/compiler-warnings#"
        }
    };
    Some(format!("{base}{}", code.replace('-', "_")))
}

/// Native Svelte diagnostics — fatal compile errors AND lint warnings
/// — for every discovered component, from a SINGLE parse per file: the
/// emit fan-out's parse (the fused closure in `run_typecheck` calls
/// [`native_diagnostics_for_parsed`] on the artifacts it already has).
///
/// Per file the shared computation covers:
///
/// 1. **Fatal parse/syntax errors** (`ParseError::is_fatal`). The emit
///    and lint passes recover from and discard these, so a syntactically
///    broken file would check clean — or leak baffling TS noise from a
///    garbage overlay. Upstream throws and reports a single
///    `source: "svelte"` error per file
///    (`getDiagnostics.ts::createParserErrorDiagnostic`); we mirror that
///    — first fatal error wins — record the file in `broken` so the
///    caller drops tsgo's noise for it, and skip the checks below (the
///    AST is garbage, as the old lint pass did via the broken filter).
///
/// 2. **Lint diagnostics** via [`svn_lint::lint_parsed`], reusing this
///    file's parse and position map: the compiler's warnings, or its
///    first analyze-phase error (which drops the file's warnings, as
///    the throwing compile does). NOT marked broken: svelte2tsx still
///    produces a usable overlay, so tsgo runs and reports independently.
///
/// Diagnostics are merged by [`merge_native_diagnostics`] in the
/// original two-phase emission order (all fatal/structural diagnostics
/// first, then all warnings, both in source order) so output stays
/// byte-identical to the historical separate passes.
///
/// Only `native` mode computes these; `bridge` mode gets the real
/// compiler errors (with upstream-accurate codes) straight from
/// `compile_batch`.
struct NativeFileDiagnostics {
    path: PathBuf,
    /// Fatal-parse diagnostics.
    diags: Vec<svn_typecheck::CheckDiagnostic>,
    /// Set when a fatal parse error made the AST unusable.
    broken: bool,
    /// Lint warnings (empty for broken files — they're skipped).
    warnings: Vec<svn_lint::Warning>,
    /// The warnings should come from the component as the fallback
    /// preprocessor really transpiles it (see
    /// [`relint_with_real_transpile`]).
    needs_real_transpile: bool,
    /// What compiling the component does to the compiler's shared
    /// bidirectional-character regex (see [`carry_bidi_regex`]).
    bidi: svn_lint::BidiTrace,
    /// Our parser could not read the component (a fatal parse error).
    unread: bool,
}

/// One file's native diagnostics from an ALREADY-PARSED document —
/// the emit fan-out hands its own parse artifacts in so each file is
/// parsed once per run, total.
#[allow(clippy::too_many_arguments)]
fn native_diagnostics_for_parsed(
    path: &Path,
    source: &str,
    doc: &svn_parser::Document<'_>,
    fragment: &svn_parser::ast::Fragment,
    scripts: &svn_parser::ScriptParses<'_>,
    section_errors: &[svn_parser::ParseError],
    template_errors: &[svn_parser::ParseError],
    config_resolver: &svelte_config::ConfigResolver,
    compat: svn_lint::CompatFeatures,
    compile_option_warnings: Vec<(svn_lint::Code, String)>,
    already_transpiled: bool,
    styles_preprocessed: bool,
    bidi_last_index: u32,
    compiler_parse_errors: bool,
    preprocess_configured: Option<bool>,
) -> NativeFileDiagnostics {
    let pm = svn_core::PositionMap::new(source);

    // (1) Fatal parse/syntax error → broken; skip every later
    // check (the AST is garbage). First fatal error wins. With
    // `compiler_parse_errors` (svelte-check's TypeScript 7 mode, which
    // keeps such a file and reports what the compiler throws) the lint
    // pass names the compiler's error instead.
    if !compiler_parse_errors
        && let Some(err) = section_errors
            .iter()
            .chain(template_errors.iter())
            .find(|e| e.is_fatal())
    {
        let (start, end) = pm.range_positions(err.range());
        return NativeFileDiagnostics {
            path: path.to_path_buf(),
            diags: vec![svn_typecheck::CheckDiagnostic {
                source_path: path.to_path_buf(),
                // PositionMap is 0-based (line, UTF-16 char);
                // CheckDiagnostic is 1-based across the board.
                line: start.line.saturating_add(1),
                column: start.character.saturating_add(1),
                end_line: end.line.saturating_add(1),
                end_column: end.character.saturating_add(1),
                severity: svn_typecheck::Severity::Error,
                code: svn_typecheck::DiagnosticCode::Slug(err.code_slug().to_string()),
                message: err.to_string(),
                source: svn_typecheck::DiagnosticSource::Svelte,
                code_description_url: None,
                position_unknown: false,
            }],
            broken: true,
            warnings: Vec::new(),
            needs_real_transpile: false,
            bidi: svn_lint::BidiTrace::Untouched,
            unread: false,
        };
    }

    // (2) Lint warnings — reuse the parse and the position map
    // (no second parse_sections / line-index scan per file).
    // The nearest config's compilerOptions.runes forces the
    // mode; `None` keeps lint's auto-detection.
    let config = config_resolver.for_path(path);
    let options = svn_lint::LintOptions {
        runes: config.runes,
        experimental_async: config.experimental_async,
        // A component already run through the preprocessor has no
        // TypeScript left to transpile.
        // SVELTE-4-COMPAT: Svelte 4 cannot read TypeScript itself, so a
        // project on it always transpiles its scripts before the
        // compiler sees them, whatever the config says of the newer
        // preprocessors' defaults.
        ts_scripts_transpiled: (config.ts_scripts_transpiled || !svn_emit::svelte5_plus())
            && !already_transpiled,
        // Node's reading of the config, where it differs from the static
        // one (a `preprocess` imported from another file).
        preprocess_configured: preprocess_configured.unwrap_or(config.preprocess_configured),
        styles_preprocessed,
        compile_options: config.compile_options.clone(),
        compile_option_warnings,
        bidi_last_index,
        // A template the compiler's parser rejects never gets here:
        // the component is left out before it is linted. The text of
        // a second, transpiled reading has not been asked about.
        template_parse_accepted: !already_transpiled && !compiler_parse_errors,
        section_errors: compiler_parse_errors.then(|| section_errors.to_vec()),
    };
    let mut report =
        svn_lint::lint_parsed(doc, fragment, scripts, source, pm, path, options, compat);
    // `isNoFalsePositive` drops an `export_let_unused` the text explains
    // as an `export enum` / `export namespace`, for every component.
    report.warnings.retain(|w| {
        !fallback_transpile::is_transpile_false_positive(w.code.as_str(), &w.message, source)
    });
    // A compiler crash reaches svelte-check as an exception with no
    // position and no code; `createParserErrorDiagnostic` places it at
    // the start of the file and copies the message alone.
    let diags = report
        .exception
        .map(|message| svn_typecheck::CheckDiagnostic {
            source_path: path.to_path_buf(),
            line: 1,
            column: 1,
            end_line: 1,
            end_column: 1,
            severity: svn_typecheck::Severity::Error,
            code: svn_typecheck::DiagnosticCode::Missing,
            message,
            source: svn_typecheck::DiagnosticSource::Svelte,
            code_description_url: None,
            position_unknown: false,
        })
        .into_iter()
        .collect();

    NativeFileDiagnostics {
        path: path.to_path_buf(),
        diags,
        broken: false,
        warnings: report.warnings,
        needs_real_transpile: report.needs_real_transpile,
        bidi: report.bidi,
        unread: false,
    }
}

/// What the native pass reads besides the component itself.
struct NativeLint<'a> {
    config_resolver: &'a svelte_config::ConfigResolver,
    compat: svn_lint::CompatFeatures,
    compile_option_warnings: &'a [Vec<(svn_lint::Code, String)>],
}

impl NativeLint<'_> {
    /// Lint component `idx` from scratch: from its text, or from the
    /// text the fallback preprocessor hands the compiler (with the
    /// diagnostics mapped back). `None` when the preprocessed text does
    /// not parse.
    fn lint(
        &self,
        idx: usize,
        path: &Path,
        source: &str,
        preprocessed: Option<&fallback_transpile::Preprocessed>,
        bidi_last_index: u32,
    ) -> Option<NativeFileDiagnostics> {
        self.lint_with(
            idx,
            path,
            source,
            preprocessed,
            bidi_last_index,
            false,
            None,
        )
    }

    /// [`Self::lint`]; `styles_as_written` says the project's style
    /// preprocessors leave the component as it is, so its `<style
    /// lang>` is the CSS the compiler reads, and `preprocess_configured`
    /// is Node's answer to whether the config sets a `preprocess`, when
    /// the static reading got it wrong.
    #[allow(clippy::too_many_arguments)]
    fn lint_with(
        &self,
        idx: usize,
        path: &Path,
        source: &str,
        preprocessed: Option<&fallback_transpile::Preprocessed>,
        bidi_last_index: u32,
        styles_as_written: bool,
        preprocess_configured: Option<bool>,
    ) -> Option<NativeFileDiagnostics> {
        // A component whose styles went through the project's
        // preprocessors keeps its scripts and template as written.
        let styles_preprocessed = styles_as_written || preprocessed.is_some_and(|p| p.styles_only);
        let already_transpiled = preprocessed.is_some_and(|p| !p.styles_only);
        let text = preprocessed.map_or(source, |pre| pre.text.as_str());
        let (doc, section_errors) = svn_parser::parse_sections(text);
        let (fragment, template_errors) =
            svn_parser::parse_all_template_runs(text, &doc.template.text_runs);
        let script_alloc = oxc_allocator::Allocator::default();
        let scripts = svn_parser::ScriptParses::new(&script_alloc, &doc);
        let result = native_diagnostics_for_parsed(
            path,
            text,
            &doc,
            &fragment,
            &scripts,
            &section_errors,
            &template_errors,
            self.config_resolver,
            self.compat,
            self.compile_option_warnings
                .get(idx)
                .cloned()
                .unwrap_or_default(),
            already_transpiled,
            styles_preprocessed,
            bidi_last_index,
            false,
            preprocess_configured,
        );
        match preprocessed {
            Some(pre) => map_back(result, pre, source),
            None => Some(result),
        }
    }
}

/// The diagnostics of a component linted as `pre`, the text its
/// preprocessing hands the compiler, mapped back to `source` as the
/// language server maps them (`mapObjWithRangeToOriginal`, then
/// `adjustMappings`). `None` when the preprocessed text does not parse.
fn map_back(
    mut result: NativeFileDiagnostics,
    pre: &fallback_transpile::Preprocessed,
    source: &str,
) -> Option<NativeFileDiagnostics> {
    if result.broken {
        return None;
    }
    // The style tag's content in the component as written, where the
    // language server finds it (`adjustMappings`).
    let style = {
        let (doc, errors) = svn_parser::parse_sections(source);
        let content = doc.style.as_ref().map(|s| s.content_range).or_else(|| {
            errors.iter().find_map(|e| match e {
                svn_parser::ParseError::UnterminatedTag {
                    tag_name: "style",
                    range,
                } => Some(svn_core::Range::new(range.end, source.len() as u32)),
                _ => None,
            })
        });
        content.map(|r| {
            let (from, to) = svn_core::PositionMap::new(source).range_positions(r);
            ((from.line, from.character), (to.line, to.character))
        })
    };
    result.warnings = std::mem::take(&mut result.warnings)
        .into_iter()
        .filter(|w| {
            !fallback_transpile::is_transpile_false_positive(w.code.as_str(), &w.message, source)
        })
        .map(|w| {
            let ((mut sl, mut sc), (mut el, mut ec)) = fallback_transpile::map_range(
                pre,
                (w.start_line.saturating_sub(1), w.start_column),
                (w.end_line.saturating_sub(1), w.end_column),
            );
            // An unused selector that maps outside the style tag is
            // shown at the start of its content.
            if w.code == svn_lint::Code::css_unused_selector
                && let Some((from, to)) = style
                && !(from <= (sl, sc) && (sl, sc) <= to)
            {
                (sl, sc) = from;
                (el, ec) = from;
            }
            // `range` stays in the preprocessed text's offsets;
            // only the line/column pairs are reported.
            svn_lint::Warning {
                start_line: sl + 1,
                start_column: sc,
                end_line: el + 1,
                end_column: ec,
                ..w
            }
        })
        .collect();
    result.needs_real_transpile = false;
    Some(result)
}

/// The scripts of the components the compiler reads as the fallback
/// preprocessor's TypeScript transpile prints them (no Svelte config;
/// see [`fallback_transpile`]), being printed on a thread of their own.
struct RealTranspile {
    /// The components, by index, each with its script tags.
    wanted: Vec<(usize, Vec<fallback_transpile::ScriptTag>)>,
    /// Every transpiled script of those components, in order. Taken
    /// by [`RealTranspile::join`].
    printed: Option<std::thread::JoinHandle<Vec<Option<fallback_transpile::PrintedScript>>>>,
}

impl RealTranspile {
    /// The printed scripts, once the thread printing them is done.
    fn join(&mut self) -> Option<Vec<Option<fallback_transpile::PrintedScript>>> {
        self.printed.take()?.join().ok()
    }
}

impl Drop for RealTranspile {
    /// A run that ends before picking the prints up still waits for
    /// them: the thread drives JS and tsgo processes and their scratch
    /// directories, which an exit would leave running and behind.
    fn drop(&mut self) {
        let _ = self.join();
    }
}

/// Start printing the scripts of every component whose lint result
/// asks for the real transpile. TypeScript prints on one thread and
/// takes a while over a large project, so it runs beside the type
/// check; [`relint_with_real_transpile`] picks the prints up after it.
fn start_real_transpile(
    workspace: &Path,
    sources: &[(PathBuf, std::sync::Arc<str>)],
    results: &[Option<NativeFileDiagnostics>],
) -> Option<RealTranspile> {
    let wanted: Vec<(usize, Vec<fallback_transpile::ScriptTag>)> = results
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            r.as_ref()
                .is_some_and(|r| r.needs_real_transpile && !r.broken)
        })
        .map(|(idx, _)| (idx, fallback_transpile::script_tags(&sources[idx].1)))
        .collect();
    let scripts: Vec<(PathBuf, std::sync::Arc<str>, std::ops::Range<usize>)> = wanted
        .iter()
        .flat_map(|(idx, tags)| {
            let (path, source) = &sources[*idx];
            tags.iter()
                .filter(|t| t.transpiled)
                .map(move |t| (path.clone(), source.clone(), t.content.clone()))
        })
        .collect();
    if scripts.is_empty() {
        return None;
    }
    let workspace = workspace.to_path_buf();
    let printed = std::thread::Builder::new()
        .name("svn-transpile".into())
        .spawn(move || {
            let scripts: Vec<(&Path, &str)> = scripts
                .iter()
                .map(|(path, source, content)| (path.as_path(), &source[content.clone()]))
                .collect();
            fallback_transpile::print_scripts(&workspace, &scripts)
        })
        .ok()?;
    Some(RealTranspile {
        wanted,
        printed: Some(printed),
    })
}

/// Re-lint the components [`start_real_transpile`] printed the scripts
/// of: lint each as the compiler receives it, and map every diagnostic
/// back the way the language server does. A component keeps its
/// modelled result when anything here fails. Returns the preprocessed
/// components, by index.
fn relint_with_real_transpile(
    transpile: Option<RealTranspile>,
    sources: &[(PathBuf, std::sync::Arc<str>)],
    results: &mut [Option<NativeFileDiagnostics>],
    native: &NativeLint<'_>,
) -> std::collections::HashMap<usize, fallback_transpile::Preprocessed> {
    let mut preprocessed = std::collections::HashMap::new();
    let Some(mut transpile) = transpile else {
        return preprocessed;
    };
    let wanted = std::mem::take(&mut transpile.wanted);
    let Some(printed) = transpile.join() else {
        return preprocessed;
    };
    let mut printed = printed.into_iter();
    // Each component's printed scripts, taken in order; the linting
    // itself then runs across the components at once.
    let jobs: Vec<_> = wanted
        .iter()
        .filter_map(|(idx, tags)| {
            let count = tags.iter().filter(|t| t.transpiled).count();
            let scripts: Vec<_> = printed.by_ref().take(count).collect();
            let scripts = scripts.into_iter().collect::<Option<Vec<_>>>()?;
            Some((*idx, tags, scripts))
        })
        .collect();
    let relinted: Vec<_> = jobs
        .into_par_iter()
        .filter_map(|(idx, tags, scripts)| {
            let (path, source) = &sources[idx];
            let pre = fallback_transpile::preprocess(source, tags, &scripts);
            let result = native.lint(idx, path, source, Some(&pre), 0)?;
            Some((idx, result, pre))
        })
        .collect();
    for (idx, result, pre) in relinted {
        results[idx] = Some(result);
        preprocessed.insert(idx, pre);
    }
    preprocessed
}

/// Run the compiler's bidirectional-character regex through the
/// components in the order svelte-check compiles them. The regex is
/// global and stateful (`lastIndex`), and every component is compiled
/// in one process, so each starts where the previous one left it; the
/// parallel pass linted every component from a fresh regex, and a
/// component whose warnings change from where it really starts is
/// linted again from there.
///
/// svelte-check starts every component's diagnostics at once and each
/// reaches the compiler after its own chain of awaits, whose length
/// depends on the preprocessing: components finishing it in fewer
/// steps are compiled first, the rest in discovery order (see
/// [`fallback_transpile::preprocess_steps`]).
fn carry_bidi_regex(
    sources: &[(PathBuf, std::sync::Arc<str>)],
    discovery_order: &[PathBuf],
    results: &mut [Option<NativeFileDiagnostics>],
    native: &NativeLint<'_>,
    linted_from: &std::collections::HashMap<usize, style_preprocess::LintedFrom>,
) {
    let position: std::collections::HashMap<&Path, usize> = discovery_order
        .iter()
        .enumerate()
        .map(|(i, p)| (p.as_path(), i))
        .collect();
    // The preprocess steps read each source a character at a time; the
    // files are independent.
    let mut order: Vec<(u8, usize, usize)> = results
        .par_iter()
        .enumerate()
        .filter(|(_, r)| r.is_some())
        .map(|(idx, _)| {
            let (path, source) = &sources[idx];
            let config = native.config_resolver.for_path(path);
            let preprocess_configured = linted_from
                .get(&idx)
                .and_then(|from| from.preprocess_configured)
                .unwrap_or(config.preprocess_configured);
            // Only the language server's fallback preprocessor (no
            // Svelte config) is modelled; without any preprocessor
            // every component takes the same steps.
            let steps = if config.ts_scripts_transpiled && !preprocess_configured {
                fallback_transpile::preprocess_steps(source)
            } else {
                0
            };
            let at = position.get(path.as_path()).copied().unwrap_or(usize::MAX);
            (steps, at, idx)
        })
        .collect();
    order.sort();
    let mut last_index = 0u32;
    for (_, _, idx) in order {
        let Some(result) = &results[idx] else {
            continue;
        };
        let (after, warned) = result.bidi.run(last_index);
        if last_index != 0 && warned != result.bidi.run(0).1 {
            let (path, source) = &sources[idx];
            // Linted again the way it was last linted: as preprocessed, or
            // with its styles as written.
            let from = linted_from.get(&idx);
            if let Some(relinted) = native.lint_with(
                idx,
                path,
                source,
                from.and_then(|f| f.pre.as_ref()),
                last_index,
                from.is_some_and(|f| f.styles_as_written),
                from.and_then(|f| f.preprocess_configured),
            ) {
                results[idx] = Some(relinted);
            }
        }
        last_index = after;
    }
}

// TSGO-ENHANCEMENT: adapter over [`svn_enhance::parse_rejections`]: one
// error for a component svelte2tsx can't convert, lifted into the CLI's
// diagnostic type. The compiler's error carries its own code and docs
// link; svelte2tsx's has the code `-1` and the script's language as its
// source, as svelte-check's TypeScript pass reports it.
fn rejection_diagnostic(
    file: &Path,
    d: svn_enhance::RejectionDiagnostic,
    compiler_overrides: &std::collections::HashMap<String, CompilerWarningOverride>,
) -> Option<svn_typecheck::CheckDiagnostic> {
    // A warning of the Svelte pass is reclassified by
    // `--compiler-warnings`, as the native pass's are.
    let severity = match &d.kind {
        svn_enhance::RejectionKind::CompilerWarning(code) => apply_compiler_override(
            code,
            svn_svelte_compiler::Severity::Warning,
            compiler_overrides,
        )?,
        _ => svn_typecheck::Severity::Error,
    };
    let (code, code_description_url, source) = match d.kind {
        svn_enhance::RejectionKind::CompilerWarning(code) => (
            svn_typecheck::DiagnosticCode::Slug(code.clone()),
            compiler_code_docs_url(&code, severity),
            svn_typecheck::DiagnosticSource::Svelte,
        ),
        svn_enhance::RejectionKind::Compiler(code) => (
            svn_typecheck::DiagnosticCode::Slug(code.clone()),
            compiler_code_docs_url(&code, severity),
            svn_typecheck::DiagnosticSource::Svelte,
        ),
        svn_enhance::RejectionKind::Exception => (
            svn_typecheck::DiagnosticCode::Missing,
            None,
            svn_typecheck::DiagnosticSource::Svelte,
        ),
        svn_enhance::RejectionKind::Conversion { ts } => (
            svn_typecheck::DiagnosticCode::ConversionFailed,
            None,
            if ts {
                svn_typecheck::DiagnosticSource::Ts
            } else {
                svn_typecheck::DiagnosticSource::Js
            },
        ),
    };
    Some(svn_typecheck::CheckDiagnostic {
        source_path: file.to_path_buf(),
        line: d.line,
        column: d.column,
        end_line: d.end_line,
        end_column: d.end_column,
        severity,
        code,
        message: d.message,
        source,
        code_description_url,
        position_unknown: false,
    })
}

// TSGO-ENHANCEMENT: adapter over [`svn_enhance::missing_svelte_import_diagnostics`]
// (`doc` is the parsed component) and its plain-module twin
// [`svn_enhance::missing_svelte_import_diagnostics_in_script`] (`doc` is
// `None` for a `.ts`/`.js` file). The detection lives in the isolated
// `svn-enhance` crate (droppable once TS7.1's module-resolution API lands
// upstream — see that crate's docs); here we only lift its
// position-mapped results into `CheckDiagnostic`. The missing modules
// pass through untouched, for the stubs written before tsgo runs.
fn missing_svelte_import_diagnostics(
    file: &Path,
    source: &str,
    component: Option<(
        &svn_parser::Document<'_>,
        &svn_parser::Fragment,
        &svn_parser::ScriptParses<'_>,
    )>,
    resolver: &svn_enhance::SvelteImportResolver,
) -> MissingImportsFound {
    let script_is_ts = svn_parser::is_ts_svelte(source);
    let found = match component {
        Some((doc, fragment, scripts)) => svn_enhance::missing_svelte_import_diagnostics(
            file, source, doc, fragment, scripts, resolver,
        ),
        None => svn_enhance::missing_svelte_import_diagnostics_in_script(file, source, resolver),
    };
    let diagnostics = found
        .diagnostics
        .into_iter()
        .map(|d| enhancement_type_error(d, script_is_ts))
        .collect();
    (
        diagnostics,
        found.stub_targets,
        found.satisfied_expectations,
    )
}

// TSGO-ENHANCEMENT: what one read and parse of a TS/JS module of the
// program gives the passes that ask about it.
struct ScriptPass {
    /// Every module specifier it imports.
    specifiers: Vec<String>,
    /// Its missing `.svelte` imports; `None` when they are not checked.
    missing: Option<MissingImportsFound>,
    /// Its text, kept for a Kit file.
    kit_source: Option<String>,
}

// TSGO-ENHANCEMENT: a TypeScript error from the `svn-enhance` crate as
// the CLI's diagnostic. `script_is_ts` is the language of the file's
// script when it is a component.
fn enhancement_type_error(
    d: svn_enhance::EnhancementDiagnostic,
    script_is_ts: bool,
) -> svn_typecheck::CheckDiagnostic {
    svn_typecheck::CheckDiagnostic {
        // Same `ts`/`js` rule as the tsgo-mapped diagnostics: on a
        // `.svelte` file the script's language decides, on a module its
        // extension.
        source: svn_typecheck::diagnostic_source(&d.file, script_is_ts),
        source_path: d.file,
        line: d.line,
        column: d.column,
        end_line: d.end_line,
        end_column: d.end_column,
        severity: svn_typecheck::Severity::Error,
        code: svn_typecheck::DiagnosticCode::Numeric(d.code),
        message: d.message,
        code_description_url: None,
        position_unknown: false,
    }
}

// TSGO-ENHANCEMENT: one file's missing-import TS2307s, the modules
// behind them, and any `// @ts-expect-error` lines they satisfied.
type MissingImportsFound = (
    Vec<svn_typecheck::CheckDiagnostic>,
    Vec<svn_enhance::StubTarget>,
    Vec<(PathBuf, u32)>,
);

/// A component left out of the run, whether our own parser rejected it
/// (`false`: dropped because svelte2tsx refuses it), and svelte2tsx's
/// own error for it where that is known.
type DroppedFile = (PathBuf, bool, Option<svn_emit::ConversionError>);

/// What the per-component pass returns besides the prepared overlay:
/// its native diagnostics, its missing imports, whether it was dropped,
/// and (TSGO-ENHANCEMENT) the module specifiers it imports.
type ComponentPasses = (
    Option<NativeFileDiagnostics>,
    MissingImportsFound,
    Option<DroppedFile>,
    Vec<String>,
);

/// Merge per-file native diagnostics into the output vec in the
/// two-phase emission order documented on [`NativeFileDiagnostics`].
fn merge_native_diagnostics(
    per_file: Vec<NativeFileDiagnostics>,
    compiler_overrides: &std::collections::HashMap<String, CompilerWarningOverride>,
    diagnostics: &mut Vec<svn_typecheck::CheckDiagnostic>,
    seen: &mut std::collections::HashSet<WarningKey>,
    broken: &mut std::collections::HashSet<PathBuf>,
) {
    // Phase 1: all fatal/structural diagnostics + broken flags, in
    // source order — matches the old compile-error pass's emission slot.
    let mut warning_files: Vec<(PathBuf, Vec<svn_lint::Warning>)> = Vec::new();
    for pf in per_file {
        diagnostics.extend(pf.diags);
        if pf.broken {
            broken.insert(pf.path);
        } else if !pf.warnings.is_empty() {
            warning_files.push((pf.path, pf.warnings));
        }
    }

    // Phase 2: all warnings, in source order — matches the old lint
    // pass's emission slot. Each is recorded by its [`WarningKey`], which
    // keeps a warning the compiler repeats at one position as two.
    for (path, warnings) in warning_files {
        let mut occurrences = std::collections::HashMap::new();
        for w in warnings {
            let code = w.code.as_str();
            // Apply user `--compiler-warnings` reclassification. Default
            // severity from our lint pass is Warning.
            let base = if w.is_error {
                svn_svelte_compiler::Severity::Error
            } else {
                svn_svelte_compiler::Severity::Warning
            };
            let severity = apply_compiler_override(code, base, compiler_overrides);
            let Some(severity) = severity else { continue };
            let key = warning_key(
                &mut occurrences,
                &path,
                (code, w.start_line, w.start_column),
            );
            if !seen.insert(key) {
                continue;
            }
            let href = compiler_code_docs_url(code, severity);
            diagnostics.push(svn_typecheck::CheckDiagnostic {
                source_path: path.clone(),
                line: w.start_line,
                // LintContext::emit stored 0-based column; CLI adds 1
                // at the source-of-truth boundary (same as bridge).
                column: w.start_column.saturating_add(1),
                end_line: w.end_line,
                end_column: w.end_column.saturating_add(1),
                severity,
                code: svn_typecheck::DiagnosticCode::Slug(code.to_string()),
                message: w.message,
                source: svn_typecheck::DiagnosticSource::Svelte,
                code_description_url: href,
                position_unknown: false,
            });
        }
    }
}

/// Identity of a compiler warning for merging the native and bridge
/// passes: code, file, position, and which repeat at that position it
/// is. The compiler can report the same warning twice at one position
/// (a `$:` body is walked twice), and both repeats are real.
type WarningKey = (String, PathBuf, u32, u32, u32);

fn warning_key<C: Clone + Eq + std::hash::Hash + AsRef<str>>(
    occurrences: &mut std::collections::HashMap<(C, u32, u32), u32>,
    path: &Path,
    (code, line, column): (C, u32, u32),
) -> WarningKey {
    let n = occurrences.entry((code.clone(), line, column)).or_insert(0);
    *n += 1;
    (
        code.as_ref().to_string(),
        path.to_path_buf(),
        line,
        column,
        *n,
    )
}

fn apply_compiler_override(
    code: &str,
    base: svn_svelte_compiler::Severity,
    overrides: &std::collections::HashMap<String, CompilerWarningOverride>,
) -> Option<svn_typecheck::Severity> {
    // The language server applies the setting to the compile's warnings
    // only; an error the compile throws is reported as it is.
    if base == svn_svelte_compiler::Severity::Error {
        return Some(svn_typecheck::Severity::Error);
    }
    overrides
        .get(code)
        .copied()
        .map(|o| match o {
            CompilerWarningOverride::Ignore => None,
            CompilerWarningOverride::Error => Some(svn_typecheck::Severity::Error),
        })
        .unwrap_or_else(|| {
            Some(match base {
                svn_svelte_compiler::Severity::Error => svn_typecheck::Severity::Error,
                svn_svelte_compiler::Severity::Warning => svn_typecheck::Severity::Warning,
            })
        })
}

fn parse_compiler_warnings(
    spec: Option<&str>,
) -> std::collections::HashMap<String, CompilerWarningOverride> {
    let mut out = std::collections::HashMap::new();
    let Some(spec) = spec else {
        return out;
    };
    for entry in spec.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        // `setting.split(':')`: the name is the text before the first
        // colon and the value the text up to the next one, compared
        // exactly; anything else is dropped silently.
        let mut parts = entry.split(':');
        let code = parts.next().unwrap_or_default();
        let severity = match parts.next() {
            Some("ignore") => CompilerWarningOverride::Ignore,
            Some("error") => CompilerWarningOverride::Error,
            _ => continue,
        };
        out.insert(code.to_string(), severity);
    }
    out
}

/// Resolve the user's tsconfig path. Honors `--tsconfig` and otherwise
/// walks up from the workspace looking for `tsconfig.json` then
/// `jsconfig.json`. (`--no-tsconfig` is rejected up front in `main` —
/// a tsconfig is required, mirroring `svelte-check --tsgo`.)
///
/// A project-references solution (`files: []` plus `references`) is used
/// as written, as svelte-check uses it: its overlay extends the solution,
/// which lists no sources, so the compiler checks nothing and only the
/// Svelte diagnostics of every component under the workspace are reported.
fn resolve_tsconfig(workspace: &Path, explicit: Option<&Path>) -> Result<PathBuf, String> {
    let candidate: PathBuf = if let Some(p) = explicit {
        let resolved = if p.is_absolute() {
            p.to_path_buf()
        } else {
            workspace.join(p)
        };
        if !resolved.is_file() {
            return Err(format!("tsconfig not found at {}", resolved.display()));
        }
        // Canonicalize so the overlay's `extends` path is computable as a
        // proper relative path between two absolute directories.
        dunce::canonicalize(&resolved).unwrap_or(resolved)
    } else {
        svn_core::walk_up_dirs(workspace, |dir| {
            ["tsconfig.json", "jsconfig.json"]
                .iter()
                .map(|name| dir.join(name))
                .find(|c| c.is_file())
        })
        .ok_or_else(|| {
            format!(
                "no tsconfig.json or jsconfig.json found at or above {}",
                workspace.display()
            )
        })?
    };
    if let Some(err) = std::fs::read_to_string(&candidate)
        .ok()
        .and_then(|text| tsconfig_syntax_error(&text))
    {
        let (line, col) = line_col(
            &std::fs::read_to_string(&candidate).unwrap_or_default(),
            err.0,
        );
        return Err(format!(
            "{}:{line}:{col} - error {}\nsvelte-check failed",
            candidate.display(),
            err.1
        ));
    }
    Ok(candidate)
}

/// The first thing TypeScript's own config reader (`readConfigFile`)
/// rejects in a tsconfig, as `(byte offset, "TSxxxx: message")`. Upstream
/// fails the run on it; our JSON5 reader alone would accept single
/// quotes, bare keys and `Infinity`. The text is parsed as the JavaScript
/// expression TypeScript's JSON parser reads, then held to its rules:
/// double-quoted strings and keys; values that are strings, numbers
/// (optionally negated), `true`, `false`, `null`, objects or arrays.
fn tsconfig_syntax_error(text: &str) -> Option<(usize, String)> {
    use oxc_ast::ast::{
        ArrayExpressionElement, Expression, ObjectPropertyKind, PropertyKey, Statement,
        UnaryOperator,
    };
    use oxc_span::GetSpan;
    if text.trim().is_empty() {
        return None;
    }
    let wrapped = format!("({text}\n)");
    let alloc = oxc_allocator::Allocator::default();
    let parsed = svn_parser::parse_script_body(&alloc, &wrapped, svn_parser::ScriptLang::Js);
    if let Some(e) = parsed.errors.first() {
        let at = e
            .labels
            .as_ref()
            .first()
            .map_or(0, |l| l.offset().saturating_sub(1));
        return Some((
            (at as usize).min(text.len()),
            format!("TS1005: {}", e.message),
        ));
    }
    let Some(Statement::ExpressionStatement(stmt)) = parsed.program.body.first() else {
        return None;
    };
    let Expression::ParenthesizedExpression(root) = &stmt.expression else {
        return None;
    };
    const DOUBLE: &str = "TS1327: String literal with double quotes expected.";
    const VALUE: &str = "TS1328: Property value can only be string literal, numeric literal, 'true', 'false', 'null', object literal or array literal.";
    fn check(e: &Expression<'_>, text: &str) -> Option<(usize, &'static str)> {
        let at = |span: oxc_span::Span| (span.start as usize).saturating_sub(1);
        match e {
            Expression::StringLiteral(s) => {
                (!text[at(s.span)..].starts_with('"')).then(|| (at(s.span), DOUBLE))
            }
            Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_) => None,
            Expression::UnaryExpression(u)
                if u.operator == UnaryOperator::UnaryNegation
                    && matches!(u.argument, Expression::NumericLiteral(_)) =>
            {
                None
            }
            Expression::ObjectExpression(o) => o.properties.iter().find_map(|p| match p {
                ObjectPropertyKind::ObjectProperty(prop) => {
                    let key_ok = matches!(&prop.key, PropertyKey::StaticStringLiteral(k)
                        if text[at(k.span)..].starts_with('"'));
                    if !key_ok || prop.shorthand {
                        return Some((at(prop.key.span()), DOUBLE));
                    }
                    check(&prop.value, text)
                }
                // A method's value is a function: not a JSON value.
                ObjectPropertyKind::MethodProperty(method) => {
                    let key_ok = matches!(&method.key, PropertyKey::StaticStringLiteral(k)
                        if text[at(k.span)..].starts_with('"'));
                    if !key_ok {
                        return Some((at(method.key.span()), DOUBLE));
                    }
                    Some((at(method.value.span), VALUE))
                }
                ObjectPropertyKind::SpreadProperty(sp) => Some((at(sp.span), VALUE)),
            }),
            Expression::ArrayExpression(a) => a.elements.iter().find_map(|el| match el {
                ArrayExpressionElement::Elision(_) => None,
                ArrayExpressionElement::SpreadElement(sp) => Some((at(sp.span), VALUE)),
                other => other.as_expression().and_then(|e| check(e, text)),
            }),
            Expression::Identifier(id) => Some((at(id.span), VALUE)),
            other => Some((at(other.span()), VALUE)),
        }
    }
    check(&root.expression, text).map(|(at, msg)| (at, msg.to_string()))
}

/// 1-based line and column of a byte offset.
fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let col = before
        .rfind('\n')
        .map_or(before.len(), |nl| before.len() - nl - 1)
        + 1;
    (line, col)
}

/// Convert `kit_inject`'s byte-offset splices into the `(line, column,
/// length)` triples the diagnostic mapper subtracts, so a diagnostic on
/// an annotated line reports the column the user typed rather than the
/// one our annotation pushed it to.
///
/// Columns are UTF-16 code units, matching what tsgo reports. The
/// spliced text is always ASCII, so its own length needs no conversion;
/// the text BEFORE it on the line does, since a hook parameter can be
/// preceded by anything.
fn kit_inject_col_shifts(injected: &svn_emit::kit_inject::Injected) -> Vec<(u32, u32, u32)> {
    let text = &injected.text;
    let mut shifts = Vec::with_capacity(injected.insertions.len());
    let mut line = 1u32;
    let mut line_start = 0usize;
    let mut scanned = 0usize;

    for &(offset, len) in &injected.insertions {
        // Advance the line counter to the splice, remembering where its
        // line began. Insertions arrive in ascending offset order, so
        // this scans the text once overall rather than once per splice.
        for (i, byte) in text.as_bytes()[scanned..offset].iter().enumerate() {
            if *byte == b'\n' {
                line += 1;
                line_start = scanned + i + 1;
            }
        }
        scanned = offset;
        // 1-based, to match the columns tsgo reports and the mapper
        // compares against.
        let column = text[line_start..offset]
            .chars()
            .map(char::len_utf16)
            .sum::<usize>()
            + 1;
        shifts.push((line, column as u32, len as u32));
    }
    shifts
}

/// One project's completed pipeline output, before rendering: the
/// mapped diagnostics (absolute `source_path`s) and the discovered
/// entry files that count toward the `<N> FILES` denominator.
struct ProjectRun {
    diagnostics: Vec<svn_typecheck::CheckDiagnostic>,
    entries: Vec<PathBuf>,
    /// Every discovered `.svelte` file, then every Kit file, in
    /// discovery order — the order upstream reports files in.
    file_order: Vec<PathBuf>,
}

/// Merge one or more project runs and render the single
/// START/diagnostics/COMPLETED sequence, computing counts and the exit
/// code exactly as the single-project flow always has. Multi-run input
/// is the solution-root case: sub-project programs can overlap on
/// shared sources (two apps importing the same package file), so
/// diagnostics deduplicate on identity before counting. With a
/// `selection`, only its files are reported and counted.
fn render_runs(
    workspace: &Path,
    runs: Vec<ProjectRun>,
    output_format: &str,
    color: ColorMode,
    threshold: &str,
    fail_on_warnings: bool,
    selection: Option<&file_selection::FileSelection>,
) -> ExitCode {
    use std::collections::HashSet;
    let mut diagnostics: Vec<svn_typecheck::CheckDiagnostic> = Vec::new();
    // Identical diagnostics are collapsed only when several programs
    // overlap; within one program tsgo's repeats are upstream's too
    // (a comma sequence reports every unused operand at the same
    // position).
    let multi_run = runs.len() > 1;
    let mut seen: HashSet<(PathBuf, u32, u32, String)> = HashSet::new();
    let mut entry_set: HashSet<PathBuf> = HashSet::new();
    let mut file_rank: std::collections::HashMap<PathBuf, usize> = std::collections::HashMap::new();
    for run in &runs {
        for path in &run.file_order {
            let next = file_rank.len();
            file_rank.entry(path.clone()).or_insert(next);
        }
    }
    for run in runs {
        for d in run.diagnostics {
            let key = (
                d.source_path.clone(),
                d.line,
                d.column,
                format!("{:?}|{}", d.code, d.message),
            );
            if !multi_run || seen.insert(key) {
                diagnostics.push(d);
            }
        }
        entry_set.extend(run.entries);
    }
    if let Some(selection) = selection {
        selection.note_hidden_syntax_errors(&diagnostics);
        diagnostics.retain(|d| selection.reports(d));
        entry_set.retain(|path| selection.contains(path));
    }
    // Upstream reports file by file: discovered components and Kit
    // files in discovery order, then any other file in the order tsgo
    // first reported it; within a file, the Svelte compiler's
    // diagnostics come before TypeScript's.
    for d in &diagnostics {
        let next = file_rank.len();
        file_rank.entry(d.source_path.clone()).or_insert(next);
    }
    diagnostics.sort_by_key(|d| {
        let is_ts = !matches!(
            d.source,
            svn_typecheck::DiagnosticSource::Svelte
                | svn_typecheck::DiagnosticSource::SvelteStyle
                | svn_typecheck::DiagnosticSource::Css
                | svn_typecheck::DiagnosticSource::Scss
                | svn_typecheck::DiagnosticSource::Less
        );
        (file_rank[&d.source_path], is_ts)
    });

    // NOTE: `--threshold error` is a PRINT-TIME filter only — applied
    // per-diagnostic inside `print_diagnostics`. The counts and exit
    // code below are computed from the FULL set, mirroring upstream
    // (the COMPLETED line reports the true warning count and
    // `--fail-on-warnings` still fires). Filtering here instead would
    // zero out `warning_count` and make `--threshold error
    // --fail-on-warnings` exit 0 with warnings present.
    let error_count = diagnostics
        .iter()
        .filter(|d| matches!(d.severity, svn_typecheck::Severity::Error))
        .count();
    let warning_count = diagnostics
        .iter()
        .filter(|d| matches!(d.severity, svn_typecheck::Severity::Warning))
        .count();

    // `<N> FILES` mirrors upstream svelte-check's denominator exactly:
    // `|entries ∪ files-with-diagnostics|`, deduplicated on
    // source_path. The entries half was collected per run (already
    // gated on the svelte/css sources there).
    let files_for_completed: usize = {
        let mut seen: HashSet<&Path> = HashSet::new();
        seen.extend(entry_set.iter().map(PathBuf::as_path));
        for d in &diagnostics {
            seen.insert(d.source_path.as_path());
        }
        seen.len()
    };
    print_diagnostics(
        workspace,
        &diagnostics,
        output_format,
        color,
        files_for_completed,
        threshold,
    );

    if error_count > 0 || (fail_on_warnings && warning_count > 0) {
        ExitCode::from(1)
    } else {
        ExitCode::from(0)
    }
}

/// Default flow: parse + emit each .svelte file, hand the lot to tsgo,
/// format diagnostics, exit with the appropriate code.
///
/// `threshold` controls which diagnostics are kept: `error` filters out
/// warnings; `warning` keeps both. `fail_on_warnings` makes warnings
/// participate in the exit-code decision (matching upstream
/// svelte-check). `sources` opts diagnostics in/out per source family
/// (`js`/`svelte`/`css`). `compiler_overrides` reclassifies individual
/// compiler warnings (e.g. `css-unused-selector:error`). `color`
/// controls ANSI in human output; `timings` prints a phase-by-phase
/// breakdown when true.
#[allow(clippy::too_many_arguments)]
fn run_typecheck(
    workspace: &Path,
    tsconfig: &Path,
    output_format: &str,
    threshold: &str,
    fail_on_warnings: bool,
    sources: DiagnosticSources,
    compiler_overrides: &std::collections::HashMap<String, CompilerWarningOverride>,
    color: ColorMode,
    timings: bool,
    tsgo_diagnostics: bool,
    svelte_warnings_mode: SvelteWarningsMode,
    ignore_node_modules_warnings: bool,
    config_resolver: &mut svelte_config::ConfigResolver,
    kit_files_settings: &svn_core::sveltekit::KitFilesSettings,
    bridge_config: &svn_svelte_compiler::BridgeConfig,
    include_suggestions: bool,
    disable_enhance: bool,
    typed_external_components: bool,
    explicit_config: Option<&Path>,
    selection: Option<&file_selection::FileSelection>,
) -> ExitCode {
    match check_project(
        workspace,
        tsconfig,
        sources,
        compiler_overrides,
        timings,
        tsgo_diagnostics,
        svelte_warnings_mode,
        ignore_node_modules_warnings,
        config_resolver,
        kit_files_settings,
        bridge_config,
        include_suggestions,
        disable_enhance,
        typed_external_components,
        explicit_config,
    ) {
        Ok(run) => {
            if let Some(selection) = selection {
                // Which scripts the program has isn't kept here; which
                // components it has is.
                selection.note_files_outside(&run.file_order.iter().cloned().collect(), |path| {
                    path.extension().is_some_and(|ext| ext == "svelte")
                });
            }
            render_runs(
                workspace,
                vec![run],
                output_format,
                color,
                threshold,
                fail_on_warnings,
                selection,
            )
        }
        Err(code) => code,
    }
}

/// A run that could not complete: the compiler crashed or was killed,
/// or the check cache could not be set up. svelte-check lets the error
/// reach its top-level handler, which prints it and `svelte-check
/// failed` to stderr and exits 1 so CI cannot mistake it for a clean
/// run. Nothing goes to stdout: its writer only starts once the
/// compiler has finished.
fn run_failed(err: &svn_typecheck::CheckError) -> ExitCode {
    eprintln!("Error: {err}");
    eprintln!("svelte-check failed");
    ExitCode::from(1)
}

#[allow(clippy::too_many_arguments)]
fn check_project(
    workspace: &Path,
    tsconfig: &Path,
    sources: DiagnosticSources,
    compiler_overrides: &std::collections::HashMap<String, CompilerWarningOverride>,
    timings: bool,
    tsgo_diagnostics: bool,
    svelte_warnings_mode: SvelteWarningsMode,
    ignore_node_modules_warnings: bool,
    config_resolver: &mut svelte_config::ConfigResolver,
    kit_files_settings: &svn_core::sveltekit::KitFilesSettings,
    bridge_config: &svn_svelte_compiler::BridgeConfig,
    include_suggestions: bool,
    disable_enhance: bool,
    typed_external_components: bool,
    // `--config`: the language server looks it up for every component
    // below the tsconfig's directory.
    explicit_config: Option<&Path>,
) -> Result<ProjectRun, ExitCode> {
    let phase_start = std::time::Instant::now();
    let started = std::time::SystemTime::now();
    let notes_before = svn_core::notes::mark();

    let mark = std::time::Instant::now();
    // TS project scope: honor the tsconfig's `include`/`exclude`
    // patterns so files outside the user's declared project don't get
    // fed into the overlay. Real-world pattern: a monorepo-style
    // project has a root tsconfig whose `include` only covers an app
    // subtree (e.g. `src/renderer/**/*.svelte`) and a separate
    // sub-project `tsconfig.json` with its own paths; upstream
    // svelte-check respects include and silently skips out-of-scope
    // files when run at root, but we used to feed them all to tsgo,
    // firing a cascade of "Cannot find module
    // '$lib/…'" errors because the root tsconfig's `$lib` alias
    // points at the wrong tree for those files.
    let project_scope = svn_core::tsconfig::load_chain(tsconfig).ok().map(|chain| {
        // Resolve include/exclude/files against the config that DECLARES
        // them (TS extends precedence: leaf wins, later array-extends
        // entries beat earlier ones), producing absolute patterns — the
        // same rule the overlay builder uses. `None` = the field is
        // declared nowhere in the chain; a declared-but-empty include
        // compiles to an empty glob set that matches nothing (TS
        // replace-on-child: `"include": []` admits no files).
        //
        // Glob matching honours the filesystem's case sensitivity the
        // way TypeScript's `useCaseSensitiveFileNames` does — tsgo
        // resolves the overlay tsconfig itself, so a case-mismatched
        // `include` on a case-insensitive disk (macOS/Windows default)
        // still checks files; our scope filter must agree. Probe once
        // against the tsconfig path (it exists and shares the mount
        // with the files being matched).
        let case_insensitive = discovery::path_fs_is_case_insensitive(tsconfig);
        let include = discovery::resolve_patterns_against_declaring_dir(
            &chain,
            discovery::SpecKind::Include,
            |f| f.include.as_deref(),
        )
        .or_else(|| {
            // With neither `include` nor `files` anywhere in the chain
            // the compiler defaults `include` to `**/*` beside the entry
            // config, and the overlay writes that default out, so every
            // file under it is in the project.
            if svn_core::tsconfig::winning_patterns(&chain, |f| f.files.as_deref()).is_some() {
                return None;
            }
            let entry = chain.first()?;
            Some(vec![
                entry
                    .config_dir()
                    .join("**/*")
                    .to_string_lossy()
                    .into_owned(),
            ])
        })
        .map(|pats| {
            discovery::build_glob_set_absolute(&pats, case_insensitive)
                .unwrap_or_else(globset::GlobSet::empty)
        });
        let exclude = discovery::resolve_patterns_against_declaring_dir(
            &chain,
            discovery::SpecKind::Exclude,
            |f| f.exclude.as_deref(),
        )
        .map(|pats| {
            discovery::build_glob_set_absolute(&pats, case_insensitive)
                .unwrap_or_else(globset::GlobSet::empty)
        });
        // Files explicitly listed in tsconfig's `files` field bypass
        // both `include` glob matching AND `exclude` filtering (TS
        // spec: https://www.typescriptlang.org/tsconfig/#exclude —
        // "A file specified by exclude can still become part of your
        // codebase due to … being specified in the files list").
        // Canonicalized because the matcher compares against canonical
        // walker paths.
        let explicit_files: std::collections::HashSet<PathBuf> =
            discovery::resolve_patterns_against_declaring_dir(
                &chain,
                discovery::SpecKind::Files,
                |f| f.files.as_deref(),
            )
            .unwrap_or_default()
            .into_iter()
            .map(PathBuf::from)
            .filter_map(|p| dunce::canonicalize(&p).ok().or(Some(p)))
            .collect();
        (include, exclude, explicit_files)
    });
    // TypeScript only admits `.js` sources under `allowJs` (or `checkJs`,
    // which implies it — the language server reads it the same way in
    // `service.ts`). A `+page.js` listed in the overlay's `files` without
    // it makes the compiler abandon the whole program with TS6504, so
    // such files are left out exactly as upstream's program leaves
    // them out.
    let allow_js = svn_core::tsconfig::load_chain(tsconfig)
        .ok()
        .and_then(|chain| {
            svn_core::tsconfig::winning_field(&chain, |f| f.compiler_options.allow_js)
                .or_else(|| {
                    svn_core::tsconfig::winning_field(&chain, |f| f.compiler_options.check_js)
                })
                .map(|(_, v)| v)
        })
        .unwrap_or(false);
    let in_project_scope = |path: &Path| -> bool {
        let Some((include, exclude, files)) = &project_scope else {
            return true;
        };
        // `files` bypasses exclude. Walker paths are already canonical
        // because `workspace` was canonicalized at startup
        // (`main.rs:180`), so the lookup matches the canonical form
        // built into the set above without re-canonicalizing per file.
        // Limitation: a symlinked directory inside the workspace tree
        // could yield a walker path whose canonical form is elsewhere;
        // unobserved in real Svelte projects and not worth the
        // per-entry stat cost (~1100 calls × ~30µs each on 1k-file
        // workspaces).
        if files.contains(path) {
            return true;
        }
        // No `include` here means the chain declares `files` and no
        // `include`: ONLY the entries listed in `files` are in the
        // project. (Declaring neither gets the `**/*` default above.)
        if include.is_none() {
            return false;
        }
        // Patterns are now absolute (resolved against the declaring
        // config's dir), so match the canonical absolute walker path
        // directly — no workspace-relativization needed.
        let included = include.as_ref().is_none_or(|set| set.is_match(path));
        let excluded = exclude.as_ref().is_some_and(|set| set.is_match(path));
        included && !excluded
    };
    let discovered = discovery::discover_files(workspace, kit_files_settings);
    let discovered_scripts = discovered.scripts.clone();
    let (svelte_files_raw, kit_files_raw) = (discovered.svelte, discovered.kit);
    // TSGO-ENHANCEMENT: the TS/JS modules of the program, for the
    // missing-`.svelte`-import check. Same scope rule as kit files below;
    // JS sources only under `allowJs`.
    let script_files: Vec<PathBuf> = discovered
        .scripts
        .into_iter()
        .filter(|p| in_project_scope(p))
        .filter(|p| {
            allow_js
                || !matches!(
                    p.extension().and_then(|e| e.to_str()),
                    Some("js" | "jsx" | "mjs" | "cjs")
                )
        })
        .collect();
    // Svelte-file emit: we walk ALL discovered `.svelte` files, not
    // just the in-scope subset. An out-of-scope file might be
    // imported by an in-scope one — upstream's LanguageService
    // follows that import and type-checks the target. For us to
    // match, tsgo needs to find an overlay for the target; that's
    // what the SvelteAuxiliary kind provides (writes the overlay +
    // ambient sidecar, but doesn't list the path in the overlay
    // tsconfig's `files`, so the out-of-scope file is only
    // type-checked if something in scope reaches it).
    let svelte_files_all: Vec<PathBuf> = svelte_files_raw;
    let svelte_files: Vec<PathBuf> = svelte_files_all
        .iter()
        .filter(|p| in_project_scope(p))
        .cloned()
        .collect();
    let svelte_files_aux: Vec<PathBuf> = svelte_files_all
        .iter()
        .filter(|p| !in_project_scope(p))
        .cloned()
        .collect();
    // Kit files (route modules, hooks, params). We don't type-check
    // them ourselves — tsgo processes them via regular `.ts` include —
    // so only in-scope kit files feed the inject pass below. The FULL
    // discovered list (`kit_files_raw`) still counts toward the
    // COMPLETED denominator: upstream's findFiles enumeration has no
    // tsconfig scoping.
    let kit_files: Vec<PathBuf> = kit_files_raw
        .iter()
        .filter(|p| in_project_scope(p))
        .filter(|p| allow_js || p.extension().is_none_or(|e| e != "js"))
        .cloned()
        .collect();
    // Resolve each file's nearest svelte.config (warningFilter / runes)
    // now, sequentially — the parallel lint pass below only does
    // read-only lookups. Nested configs whose warningFilter didn't
    // fully translate get the same stderr notice as the root config.
    config_resolver.prime(svelte_files_all.iter());
    for (cfg_path, plan) in config_resolver.nested_partial_configs() {
        warn_partial_warning_filter(cfg_path, plan);
    }
    let t_discovery = mark.elapsed();

    // A run nothing has changed for since the last one is answered from
    // that one's stored results (see `run_cache`). Only the default
    // flow stores them: the native Svelte pass records every config it
    // looked for, which the other flows don't.
    let discovered_lists = run_cache::Discovered {
        svelte: &svelte_files_all,
        kit: &kit_files_raw,
        scripts: &discovered_scripts,
    };
    let run_cache_key = (sources.svelte
        && matches!(svelte_warnings_mode, SvelteWarningsMode::Native)
        && !tsgo_diagnostics
        && !run_cache::disabled())
    .then(|| {
        let mut overrides: Vec<String> = compiler_overrides
            .iter()
            .map(|(code, severity)| format!("{code}={severity:?}"))
            .collect();
        overrides.sort();
        run_cache::key(&[
            &workspace.to_string_lossy(),
            &tsconfig.to_string_lossy(),
            &format!("{sources:?}"),
            &overrides.join(","),
            &format!("{ignore_node_modules_warnings} {include_suggestions} {disable_enhance}"),
            &format!("{typed_external_components}"),
            &format!("{explicit_config:?}"),
            &format!("{kit_files_settings:?}"),
            &format!("{}", svn_typecheck::incremental()),
        ])
    });
    if let Some(key) = &run_cache_key
        && let Some(stored) = run_cache::load(
            workspace,
            tsconfig,
            key,
            discovered_lists,
            include_suggestions,
        )
    {
        for note in &stored.notes {
            eprintln!("{note}");
        }
        if timings {
            let count = |severity: svn_typecheck::Severity| {
                stored
                    .diagnostics
                    .iter()
                    .filter(|d| d.severity == severity)
                    .count()
            };
            eprintln!();
            eprintln!("Phase                        Duration");
            eprintln!("─────────────────────────────────────");
            eprintln!("discovery                    {:>9.2?}", t_discovery);
            eprintln!(
                "nothing changed (replayed)   {:>9.2?}",
                phase_start.elapsed().saturating_sub(t_discovery)
            );
            eprintln!("─────────────────────────────────────");
            eprintln!(
                "total (incl. format/exit)    {:>9.2?}",
                phase_start.elapsed()
            );
            eprintln!(
                "files: {} | errors: {} | warnings: {}",
                svelte_files.len(),
                count(svn_typecheck::Severity::Error),
                count(svn_typecheck::Severity::Warning),
            );
        }
        return Ok(ProjectRun {
            diagnostics: stored.diagnostics,
            entries: stored.entries,
            file_order: stored.file_order,
        });
    }
    // The generated types as this run finds them, before anything below
    // can make SvelteKit write them again (see `run_cache::save`).
    let kit_types_snapshot = run_cache_key
        .as_ref()
        .map(|_| run_cache::snapshot_kit_types(workspace));
    // The other paths this run consults, for the stored results.
    let mut consulted: Vec<PathBuf> = explicit_config.iter().map(|p| p.to_path_buf()).collect();

    // TSGO-ENHANCEMENT: the shared `.svelte`-import resolver. Building
    // it walks the workspace for a user-authored `*.svelte` wildcard,
    // so it starts here, beside the reads.
    let import_resolver_task = (!disable_enhance).then(|| {
        let (workspace, tsconfig) = (workspace.to_path_buf(), tsconfig.to_path_buf());
        std::thread::spawn(move || svn_enhance::SvelteImportResolver::new(&workspace, &tsconfig))
    });

    let mark = std::time::Instant::now();
    // Read every source up-front; we need the bytes for both the
    // tsgo-typecheck path and the svelte/compiler bridge.
    //
    // `svelte_sources` contains in-scope + auxiliary entries back to
    // back. Entries up to `svelte_sources_in_scope_end` are listed in
    // the overlay tsconfig's `files` (and run through the compiler
    // warning bridge); the tail past that are auxiliary overlays
    // that only exist so tsgo's import-following can reach them.
    // Sources are held as `Arc<str>` so the typecheck crate's
    // `CheckInput` can share them (no disk re-read, no duplicate copy)
    // while this vec stays alive for the lint / bridge passes below.
    //
    // Reads fan out over rayon — 1000+ open/read/close round-trips on
    // one thread are the largest serial pre-emit segment, and the pool
    // is idle at this point anyway. The order-preserving `collect`
    // plus the sequential fold below keep `svelte_sources` (and any
    // read-error stderr lines) in exactly the input order the serial
    // loop produced. The read is counted inside the `parse + analyze
    // + emit` timing phase (the `mark` above) rather than falling
    // untimed between phases.
    let read_ordered = |files: &[PathBuf]| -> Vec<(PathBuf, std::io::Result<String>)> {
        files
            .par_iter()
            .map(|file| (file.clone(), std::fs::read_to_string(file)))
            .collect()
    };
    let mut svelte_sources: Vec<(PathBuf, std::sync::Arc<str>)> =
        Vec::with_capacity(svelte_files.len() + svelte_files_aux.len());
    for (file, result) in read_ordered(&svelte_files) {
        match result {
            Ok(s) => svelte_sources.push((file, s.into())),
            Err(err) => {
                svn_core::notes::say_once(format!("failed to read {}: {err}", file.display()));
            }
        }
    }
    let svelte_sources_in_scope_end = svelte_sources.len();
    for (file, result) in read_ordered(&svelte_files_aux) {
        match result {
            Ok(s) => svelte_sources.push((file, s.into())),
            Err(err) => {
                svn_core::notes::say_once(format!("failed to read {}: {err}", file.display()));
            }
        }
    }

    // The parse → analyze → emit + kit-inject + collision-rewrite
    // pipeline feeds tsgo, and it runs unconditionally.
    //
    // `--diagnostic-sources` does NOT gate it. On the command surface we
    // mirror, upstream calls `runTypeScriptDiagnostics` every time and
    // consults `diagnosticSources` only to decide whether svelte/css
    // records get seeded (`index.ts:444-510` vs `:324-330`); its writer
    // applies no source filter at all. Gating here meant
    // `--diagnostic-sources svelte` reported zero type errors and exited
    // 0 on a workspace full of them, where upstream fails the build —
    // a clean-looking run that checked nothing.
    //
    // Overlay cache writes happen INSIDE the fan-outs below via
    // `CheckSession::prepare` — each task writes its generated TS to
    // the cache and drops the string before returning, so peak RSS
    // never holds the whole emitted-TS corpus across the phase
    // barrier into the typecheck crate. `checker` carries the session
    // plus the per-input results (in input order) to the
    // `CheckSession::finish` call after `t_emit`.
    type PreparedResults = Vec<Result<svn_typecheck::PreparedInput, svn_typecheck::CheckError>>;
    let mut checker: Option<(svn_typecheck::CheckSession, PreparedResults)>;
    // Native Svelte diagnostics (fatal parse errors + lint warnings).
    // Decided up front because the default flow computes them INSIDE
    // the emit fan-out below, from the same parse that feeds emit —
    // one parse per file per run. The results are tiny (diagnostics
    // only, no ASTs retained), so holding them across the tsgo phase
    // costs nothing; they merge into the output after tsgo, in the
    // same slot as before.
    let run_native = sources.svelte && matches!(svelte_warnings_mode, SvelteWarningsMode::Native);
    let native_compat = run_native.then(|| svn_lint::detect_for_workspace(workspace));
    let config_resolver_ref: &svelte_config::ConfigResolver = config_resolver;
    // The compiler warns about a deprecated or removed compile option
    // once per process: the first component compiled with it shows the
    // warning, and no other.
    let mut compile_option_warnings: Vec<Vec<(svn_lint::Code, String)>> =
        vec![Vec::new(); svelte_sources.len()];
    if run_native {
        let mut warned: std::collections::HashSet<svn_lint::Code> =
            std::collections::HashSet::new();
        for (idx, (file, _)) in svelte_sources.iter().enumerate() {
            if let Some(check) = &config_resolver_ref.for_path(file).compile_options {
                for (code, message) in &check.warnings {
                    if warned.insert(*code) {
                        compile_option_warnings[idx].push((*code, message.clone()));
                    }
                }
            }
        }
    }
    let compile_option_warnings = &compile_option_warnings;
    let mut native_results: Vec<Option<NativeFileDiagnostics>>;
    let mut real_transpile: Option<RealTranspile> = None;
    let mut style_preprocessing: Option<style_preprocess::Running> = None;
    // TSGO-ENHANCEMENT: for a component svelte2tsx rejects, the error the
    // default engine reports in place of the compiler's (a style
    // preprocessor's, or the config's).
    let mut rejected_replacements: std::collections::HashMap<
        PathBuf,
        svn_typecheck::CheckDiagnostic,
    > = std::collections::HashMap::new();
    // svelte-check's CSS plugin, run on its own thread beside the emit and
    // tsgo phases; it reads only the components' text. Like the
    // compiler's warnings, its diagnostics are reported for every
    // component of the workspace, the ones outside the tsconfig too.
    let css_checking = sources.css.then(|| {
        let items = svelte_sources
            .iter()
            .enumerate()
            .filter(|(_, (_, source))| css_validate::wanted(source))
            .map(|(idx, (path, source))| css_validate::Item {
                idx,
                path: path.clone(),
                source: source.clone(),
            })
            .collect();
        css_validate::start(workspace, items)
    });
    if run_native {
        // What Node makes of each component's Svelte config, and the
        // project's style preprocessors, beside everything below: it
        // reads only the components' text, and loading a project's
        // config takes Node longer than the type check takes the
        // compiler. A component the compiler would reject is preprocessed first
        // all the same: a preprocessor's error replaces the compile's.
        // Components svelte2tsx rejects included (TSGO-ENHANCEMENT):
        // the default engine reports a preprocessor's error for them.
        // Every component of the workspace, the ones outside the
        // tsconfig too: their compiler diagnostics are reported as well.
        let items: Vec<style_preprocess::Item> = (0..svelte_sources.len())
            .map(|idx| {
                let (path, source) = &svelte_sources[idx];
                style_preprocess::Item {
                    idx,
                    path: path.clone(),
                    source: source.clone(),
                    config_directory: path
                        .parent()
                        .map_or_else(|| workspace.to_path_buf(), Path::to_path_buf),
                }
            })
            .collect();
        let explicit = explicit_config.map(|config| {
            (
                config.to_path_buf(),
                tsconfig.parent().unwrap_or(workspace).to_path_buf(),
            )
        });
        style_preprocessing = style_preprocess::start(workspace, explicit, items);
    }
    // Components whose template the compiler's `parse()` rejects — left
    // out of the program, the diagnostics and the entry count.
    let mut dropped_files: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    // The dropped components our own parser rejects, as opposed to those
    // dropped because svelte2tsx would refuse to convert them.
    let mut parser_dropped: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    // TSGO-ENHANCEMENT: svelte2tsx's own error for a dropped component,
    // which the default engine reports.
    let mut conversion_errors: std::collections::HashMap<PathBuf, svn_emit::ConversionError> =
        std::collections::HashMap::new();
    // TSGO-ENHANCEMENT: native TS2307 for missing relative `.svelte`
    // imports. Collected during the emit fan-out (below) and merged into
    // the diagnostics stream after tsgo, since it's a `js`-source error.
    let mut missing_import_diags: Vec<svn_typecheck::CheckDiagnostic> = Vec::new();
    // TSGO-ENHANCEMENT: `// @ts-expect-error` lines (file, 1-based line)
    // satisfied by suppressed missing-import TS2307s.
    let mut missing_import_expectations: Vec<(PathBuf, u32)> = Vec::new();
    // TSGO-ENHANCEMENT: the stub files written for those modules, whose
    // TS2306 "is not a module" is dropped after tsgo.
    let mut module_stub_paths: Vec<PathBuf> = Vec::new();
    // TSGO-ENHANCEMENT: shared `.svelte`-import resolver, built once
    // (tsconfig `paths` + node_modules + `exports`) and borrowed by the
    // per-file pass below and the rejected-component checks after tsgo.
    // Reports no missing import when `--disable-enhance` /
    // `SVN_DISABLE_ENHANCE` is set, or when the workspace declares its
    // own `*.svelte` wildcard.
    let svelte_import_resolver = match import_resolver_task {
        None => svn_enhance::SvelteImportResolver::disabled(),
        Some(task) => match task.join() {
            Ok(resolver) => resolver,
            // Re-raised here, as if the resolver had been built inline.
            Err(panic) => std::panic::resume_unwind(panic),
        },
    };
    let svelte_import_resolver_ref = &svelte_import_resolver;
    {
        // TSGO-ENHANCEMENT: the modules behind those TS2307s, stubbed
        // before tsgo runs so svelte's `*.svelte` wildcard doesn't type them.
        let mut missing_modules: Vec<svn_enhance::StubTarget> = Vec::new();
        // Cache-global setup (cache dir, type shims) plus the
        // background `.svelte-kit/types/` mirror start here, BEFORE
        // the emit fan-out, so the mirror's tree walk overlaps the
        // whole emit phase instead of just the overlay writes.
        let mut session = match svn_typecheck::CheckSession::new(workspace) {
            Ok(session) => session,
            Err(err) => return Err(run_failed(&err)),
        };
        session.set_allow_js(allow_js);
        let session_ref = &session;
        // Per-file parse → analyze → emit is pure compute with no shared
        // mutable state (each iteration owns its own oxc Allocator inside
        // the called functions); the trailing `prepare` call writes only
        // paths derived from this file's source path. rayon distributes
        // across the thread pool and the order-preserving `unzip` keeps
        // the resulting inputs matching `svelte_sources` index-for-index.
        let emit_component = |idx: usize, file: &PathBuf, source: &std::sync::Arc<str>| {
            let (doc, section_errors) = svn_parser::parse_sections(source);
            let (fragment, template_errors) =
                svn_parser::parse_all_template_runs(source, &doc.template.text_runs);
            // A component the compiler's strict `parse()` rejects is
            // dropped from the run by upstream: svelte2tsx throws, so
            // there is no overlay, no diagnostic of any source, and
            // the file is not an entry.
            let parse_rejected = section_errors
                .iter()
                .chain(template_errors.iter())
                .any(|e| e.compiler_rejects());
            if parse_rejected
                || svn_lint::script_tag_rejected(&doc)
                || svn_lint::template_parse_rejected(&fragment, source)
            {
                return (
                    None,
                    (
                        None,
                        (Vec::new(), Vec::new(), Vec::new()),
                        Some((file.clone(), true, None)),
                        Vec::new(),
                    ),
                );
            }
            // Fused native pass: derive fatal/lint diagnostics from
            // THIS parse instead of re-parsing the corpus after
            // tsgo. EVERY discovered source is linted, including the
            // out-of-tsconfig-scope aux tail: upstream's svelte
            // diagnostics come straight from the compiler with no
            // tsconfig include/exclude filtering (the same
            // no-scoping rule its findFiles denominator follows),
            // so a narrow include must not silence compiler
            // warnings — observed as runes warnings vanishing on a
            // monorepo whose chosen config included only e2e
            // globs. Bridge mode already lints the full set;
            // native now agrees.
            // Every pass below reads the scripts from one parse each.
            let script_alloc = oxc_allocator::Allocator::default();
            let scripts = svn_parser::ScriptParses::new(&script_alloc, &doc);
            let native = native_compat.map(|compat| {
                native_diagnostics_for_parsed(
                    file,
                    source,
                    &doc,
                    &fragment,
                    &scripts,
                    &section_errors,
                    &template_errors,
                    config_resolver_ref,
                    compat,
                    compile_option_warnings
                        .get(idx)
                        .cloned()
                        .unwrap_or_default(),
                    false,
                    false,
                    0,
                    false,
                    None,
                )
            });
            // TSGO-ENHANCEMENT: missing `.svelte` imports (TS2307) —
            // in-scope files only; the aux tail is present solely for
            // tsgo's import-following and isn't reported on.
            let missing = if idx < svelte_sources_in_scope_end {
                missing_svelte_import_diagnostics(
                    file,
                    source,
                    Some((&doc, &fragment, &scripts)),
                    svelte_import_resolver_ref,
                )
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            };
            let summary = svn_analyze::walk_template(&fragment, source);
            // Overlay extension mirrors upstream svelte-check's
            // `isTsSvelte(text)` per-file dispatch
            // (`language-tools/packages/svelte-check/src/incremental.ts:213`):
            // `<script lang="ts">` → `.svelte.svn.ts` with TS-strict
            // inference; otherwise `.svelte.svn.js`, which flips tsgo
            // into JS-loose inference (`$state([])` → `any[]`;
            // `noImplicitAny:false` defaults) and lets tsgo natively
            // parse user-authored JSDoc `@typedef` / `@type`
            // annotations on Svelte-4 `export let` props.
            let is_ts = svn_parser::is_ts_svelte(source);
            // TSGO-ENHANCEMENT: what the component imports, read from
            // this parse, for the walk to components outside the
            // workspace below.
            let specifiers = if disable_enhance {
                Vec::new()
            } else {
                svn_enhance::component_specifiers(&doc, &fragment, source, is_ts, &scripts)
            };
            let emitted = svn_emit::emit_document_with_parses(
                &doc, &fragment, &summary, file, is_ts, &scripts,
            );
            // A component svelte2tsx refuses to convert leaves the
            // run upstream: no overlay, no diagnostics of any kind,
            // not counted; importers resolve it through Svelte's
            // `*.svelte` wildcard.
            // Leaving it out of the session also lets the cache GC
            // remove an overlay an earlier run wrote for it.
            if emitted.rejected_by_svelte2tsx {
                return (
                    None,
                    (
                        None,
                        (Vec::new(), Vec::new(), Vec::new()),
                        Some((file.clone(), false, emitted.conversion_error)),
                        Vec::new(),
                    ),
                );
            }
            let kind = if idx < svelte_sources_in_scope_end {
                svn_typecheck::InputKind::Svelte
            } else {
                svn_typecheck::InputKind::SvelteAuxiliary
            };
            let input = svn_typecheck::CheckInput {
                source_path: file.clone(),
                source: source.clone(),
                generated_ts: emitted.typescript,
                kit_col_shifts: Vec::new(),
                line_map: emitted.line_map,
                token_map: emitted.token_map,
                overlay_line_starts: emitted.overlay_line_starts,
                source_line_starts: emitted.source_line_starts,
                kind,
                is_ts_overlay: is_ts,
            };
            (
                Some(session_ref.prepare(input)),
                (native, missing, None, specifiers),
            )
        };
        let (mut prepared_svelte, mut natives): (Vec<Option<_>>, Vec<_>) = svelte_sources
            .par_iter()
            .enumerate()
            .map(|(idx, (file, source))| emit_component(idx, file, source))
            .unzip();
        // TSGO-ENHANCEMENT: components the program imports from outside
        // the workspace (a monorepo's other packages, `node_modules`) get
        // overlays too, emitted after the rest like the out-of-scope
        // ones: kept out of the overlay's `files`, so checked (and
        // reported) only as files the program reaches. The walk starts
        // from what the workspace's components and modules import.
        // TSGO-ENHANCEMENT: each TS/JS module of the program, read and
        // parsed once for everything below that asks about it: what it
        // imports, its missing `.svelte` imports (checked against the
        // source as written, before any `$types` injection), and, for a
        // Kit file, the text the inject pass starts from.
        let kit_file_set: std::collections::HashSet<&Path> =
            kit_files.iter().map(PathBuf::as_path).collect();
        let script_passes: Vec<Option<ScriptPass>> = if disable_enhance {
            Vec::new()
        } else {
            script_files
                .par_iter()
                .map(|file| {
                    let source = std::fs::read_to_string(file).ok()?;
                    Some(ScriptPass {
                        specifiers: svn_enhance::module_specifiers(file, &source),
                        missing: svelte_import_resolver_ref.is_enabled().then(|| {
                            missing_svelte_import_diagnostics(
                                file,
                                &source,
                                None,
                                svelte_import_resolver_ref,
                            )
                        }),
                        kit_source: kit_file_set.contains(file.as_path()).then_some(source),
                    })
                })
                .collect()
        };
        // TSGO-ENHANCEMENT: asked for with `--external-components`; a
        // run without it leaves them as `--tsgo` leaves them.
        let mut external_components =
            if disable_enhance || !typed_external_components {
                svn_enhance::ExternalComponents::default()
            } else {
                let mut entries: Vec<(PathBuf, Vec<String>)> = svelte_sources
                    [..svelte_sources_in_scope_end]
                    .iter()
                    .zip(natives.iter())
                    .map(|((file, _), (_, _, _, specifiers))| (file.clone(), specifiers.clone()))
                    .collect();
                entries.extend(script_files.iter().zip(&script_passes).filter_map(
                    |(file, pass)| Some((file.clone(), pass.as_ref()?.specifiers.clone())),
                ));
                // Components outside the workspace the tsconfig's `files`
                // names: checked like the project's own, as the default
                // engine checks them.
                let listed: Vec<PathBuf> = project_scope
                    .as_ref()
                    .map(|(_, _, files)| {
                        let mut listed: Vec<PathBuf> = files
                            .iter()
                            .filter(|f| {
                                f.extension().is_some_and(|e| e == "svelte")
                                    && !f.starts_with(workspace)
                                    && f.is_file()
                            })
                            .cloned()
                            .collect();
                        listed.sort();
                        listed
                    })
                    .unwrap_or_default();
                svn_enhance::external_components_sharing(
                    workspace,
                    tsconfig,
                    entries,
                    &svelte_files_all,
                    &listed,
                    allow_js,
                    Some(svelte_import_resolver_ref),
                )
            };
        // TSGO-ENHANCEMENT: the external components' imports resolve
        // from their own packages; set up before their overlays are
        // written.
        consulted.extend(external_components.components.iter().cloned());
        consulted.append(&mut external_components.read);
        session_ref.link_external_packages(&external_components.components);
        session_ref
            .set_external_import_rewrites(std::mem::take(&mut external_components.import_rewrites));
        let first_external = svelte_sources.len();
        for (file, result) in read_ordered(&external_components.components) {
            match result {
                Ok(s) => svelte_sources.push((file, s.into())),
                Err(err) => {
                    svn_core::notes::say_once(format!("failed to read {}: {err}", file.display()));
                }
            }
        }
        let (external_prepared, external_natives): (Vec<Option<_>>, Vec<_>) = svelte_sources
            [first_external..]
            .par_iter()
            .enumerate()
            .map(|(offset, (file, source))| emit_component(first_external + offset, file, source))
            .unzip();
        prepared_svelte.extend(external_prepared);
        natives.extend(external_natives);
        let mut prepared: PreparedResults = prepared_svelte.into_iter().flatten().collect();
        // Split the per-file `(native, missing, dropped)` triples back
        // apart, keeping source order for the native merge and
        // flattening the missing-import diagnostics into one stream.
        let natives: Vec<ComponentPasses> = natives;
        native_results = Vec::with_capacity(natives.len());
        for (native, (missing, modules, expectations), dropped, _) in natives {
            native_results.push(native);
            missing_import_diags.extend(missing);
            missing_modules.extend(modules);
            missing_import_expectations.extend(expectations);
            if let Some((file, by_parser, conversion_error)) = dropped {
                if by_parser {
                    parser_dropped.insert(file.clone());
                }
                if let Some(error) = conversion_error {
                    conversion_errors.insert(file.clone(), error);
                }
                dropped_files.insert(file);
            }
        }
        // TSGO-ENHANCEMENT: missing `.svelte` imports in the program's
        // TS/JS modules, after the components'.
        let mut kit_sources: std::collections::HashMap<&Path, String> =
            std::collections::HashMap::new();
        for (file, pass) in script_files.iter().zip(script_passes) {
            let Some(pass) = pass else { continue };
            if let Some((missing, modules, expectations)) = pass.missing {
                missing_import_diags.extend(missing);
                missing_modules.extend(modules);
                missing_import_expectations.extend(expectations);
            }
            if let Some(source) = pass.kit_source {
                kit_sources.insert(file.as_path(), source);
            }
        }
        if native_compat.is_some() {
            real_transpile = start_real_transpile(workspace, &svelte_sources, &native_results);
        }

        // Kit files (`+server.ts`, `+page.ts`, hooks, params): run them
        // through the inject pass to splice in `$types` imports so the
        // user's handler destructures (`{url}` / `{request}` / …)
        // type-check against `RequestEvent` / `LoadEvent` / etc.
        // Per-file read + oxc parse with no shared mutable state — fan
        // out over rayon like the `.svelte` emit above. rayon's Vec
        // collect preserves the caller's order, so `inputs` stays
        // deterministic.
        // Resolved once per run rather than per file: which module the
        // hook types live in is a property of the installed SvelteKit,
        // and every kit file in a workspace resolves the same one.
        let kit_inject_opts = svn_emit::kit_inject::KitInjectOptions {
            settings: kit_files_settings,
            hooks_types_module: svn_core::sveltekit::hooks_types_module(workspace),
        };
        prepared.extend(
            kit_files
                .par_iter()
                .filter_map(|file| {
                    let read;
                    let source: &str = match kit_sources.get(file.as_path()) {
                        Some(source) => source,
                        None => {
                            read = std::fs::read_to_string(file).ok()?;
                            &read
                        }
                    };
                    // A kit file with nothing to add is copied unchanged,
                    // as svelte-check copies every kit file: the original
                    // leaves the program either way, and one left in place
                    // sits outside the `rootDir` that an `outDir` without
                    // one implies (the overlay's directory), so tsgo
                    // reports it with TS6059.
                    let injected = svn_emit::kit_inject::inject(file, source, &kit_inject_opts)
                        .unwrap_or_else(|| svn_emit::kit_inject::Injected {
                            text: source.to_string(),
                            insertions: Vec::new(),
                        });
                    let kit_col_shifts = kit_inject_col_shifts(&injected);
                    Some(session_ref.prepare(svn_typecheck::CheckInput {
                        source_path: file.clone(),
                        source: "".into(),
                        generated_ts: injected.text,
                        kit_col_shifts,
                        line_map: Vec::new(),
                        token_map: Vec::new(),
                        overlay_line_starts: Vec::new(),
                        source_line_starts: Vec::new(),
                        kind: svn_typecheck::InputKind::KitFile,
                        is_ts_overlay: true,
                    }))
                })
                .collect::<Vec<_>>(),
        );

        // TSGO-ENHANCEMENT: a package specifier that resolves to a
        // component outside the workspace (`exports` → `./src/X.svelte`)
        // reaches its generated types through overlay `paths`. Set
        // before the stubs below, which add aliases of their own.
        if !disable_enhance && typed_external_components {
            session.set_path_aliases(external_components.aliases);
            session.set_external_roots(external_components.roots);
        }
        // TSGO-ENHANCEMENT: route `data` typed through JavaScript load
        // functions, as the default engine types it.
        session.set_typed_route_data(!disable_enhance);

        // TSGO-ENHANCEMENT: one stub per missing module, so the import
        // is unresolved for tsgo the way it is for the default
        // svelte-check engine instead of typed by svelte's wildcard.
        if !missing_modules.is_empty() {
            let stubs = svn_enhance::module_stubs(missing_modules)
                .into_iter()
                .map(|(target, text)| {
                    let text = text.to_string();
                    match target {
                        svn_enhance::StubTarget::SvelteFile(source) => {
                            svn_typecheck::ModuleStub::SvelteFile { source, text }
                        }
                        svn_enhance::StubTarget::Specifier(specifier) => {
                            svn_typecheck::ModuleStub::Specifier { specifier, text }
                        }
                    }
                })
                .collect();
            if let Err(err) = session.add_module_stubs(stubs) {
                return Err(run_failed(&err));
            }
            module_stub_paths = session.module_stub_paths().to_vec();
        }

        checker = Some((session, prepared));
    }
    let t_emit = mark.elapsed();

    // The compiler reads the program's files, so it starts only once the
    // project's configs have run.
    let mark = std::time::Instant::now();
    if checker.is_some()
        && let Some(running) = &style_preprocessing
    {
        running.wait_for_configs();
    }
    let t_configs = mark.elapsed();

    // Run tsgo (`js`/`ts` source). Skipped entirely when
    // `--diagnostic-sources` opts out of `js` (`checker` stays None).
    // Every overlay is already on disk from the fan-out's `prepare`
    // calls; `finish` surfaces the first per-input error (in input
    // order) before running the corpus-level steps + tsgo.
    let mark = std::time::Instant::now();
    let (mut diagnostics, tsgo_diag_block, program_files, replayed) =
        if let Some((session, prepared)) = checker.take() {
            let outcome = prepared
                .into_iter()
                .collect::<Result<Vec<_>, _>>()
                .and_then(|prepared| {
                    session.finish(prepared, tsconfig, tsgo_diagnostics, include_suggestions)
                });
            match outcome {
                Ok(out) => (
                    out.diagnostics,
                    out.extended_diagnostics,
                    out.program_files,
                    out.replayed,
                ),
                Err(err) => return Err(run_failed(&err)),
            }
        } else {
            (Vec::new(), None, Vec::new(), false)
        };
    let t_typecheck = mark.elapsed();

    // Mostly a wait: for TypeScript's prints and for Node, which started
    // before the type check and may outlast it.
    let mark = std::time::Instant::now();

    // The scripts printed beside the type check are in: lint their
    // components as the compiler reads them.
    if let Some(compat) = native_compat {
        let native = NativeLint {
            config_resolver: config_resolver_ref,
            compat,
            compile_option_warnings,
        };
        let mut linted_from: std::collections::HashMap<usize, style_preprocess::LintedFrom> =
            relint_with_real_transpile(
                real_transpile.take(),
                &svelte_sources,
                &mut native_results,
                &native,
            )
            .into_iter()
            .map(|(idx, pre)| {
                (
                    idx,
                    style_preprocess::LintedFrom {
                        pre: Some(pre),
                        ..Default::default()
                    },
                )
            })
            .collect();
        if let Some(running) = style_preprocessing.take() {
            let (answers, mut inputs) = running.join();
            consulted.append(&mut inputs);
            let relinted = style_preprocess::relint(
                answers,
                |idx| svelte_sources[idx].clone(),
                |path| config_resolver_ref.for_path(path).preprocess_configured,
                true,
                |idx, path, source, from| {
                    native.lint_with(
                        idx,
                        path,
                        source,
                        from.pre.as_ref(),
                        0,
                        from.styles_as_written,
                        from.preprocess_configured,
                    )
                },
            );
            for (idx, result, from) in relinted {
                if native_results[idx].is_some() {
                    native_results[idx] = Some(result);
                    linted_from.insert(idx, from);
                } else if from.pre.is_none()
                    && !from.styles_as_written
                    && from.preprocess_configured.is_none()
                    && result.warnings.is_empty()
                    && let [diag] = &result.diags[..]
                {
                    // TSGO-ENHANCEMENT: a component svelte2tsx rejects whose
                    // preprocessing threw, or whose config failed to load.
                    rejected_replacements.insert(result.path.clone(), diag.clone());
                }
            }
        }
        carry_bidi_regex(
            &svelte_sources,
            &svelte_files_all,
            &mut native_results,
            &native,
            &linted_from,
        );
    }
    let t_preprocessed = mark.elapsed();

    // TSGO-ENHANCEMENT: merge native TS2307s for missing `.svelte` imports
    // (empty unless the js/ts source ran). tsgo usually can't see these —
    // svelte's own `declare module '*.svelte'` wildcard swallows the
    // unresolved specifier — so this is what keeps us at parity with the default
    // `svelte-check`. When that wildcard ISN'T in scope (a minimal
    // project that never imports `svelte`), tsgo would report the 2307
    // itself; the module stubs written above normally make the import
    // resolve so it doesn't, and this dedup guards any import a stub does
    // not reach, so we never double-report.
    //
    // Key on (path, line, message), NOT column: tsgo's column comes back
    // through the overlay line-map, which collapses a second same-line
    // import onto the first statement's column — a column key would let
    // that duplicate slip through. The message embeds the specifier, so it
    // pins the exact module without depending on column mapping, and won't
    // over-suppress a missing `.svelte` that merely shares a line with an
    // unrelated missing-module 2307. Placed before the broken-file filter
    // below so a missing import inside a syntactically broken file is
    // dropped along with tsgo's other noise.
    //
    // An import that reaches one of our stubs draws TS2306 "File '…' is
    // not a module" at the specifier — the stub is a script by design, so
    // the compiler treats the import as unresolved. The TS2307 above
    // stands in its place, so drop it. tsgo names the file by its
    // absolute path with forward slashes.
    if !module_stub_paths.is_empty() {
        let stub_names: Vec<String> = module_stub_paths
            .iter()
            .map(|p| format!("'{}'", p.to_string_lossy().replace('\\', "/")))
            .collect();
        diagnostics.retain(|d| {
            !(matches!(d.code, svn_typecheck::DiagnosticCode::Numeric(2306))
                && stub_names
                    .iter()
                    .any(|name| d.message.contains(name.as_str())))
        });
    }
    if !missing_import_expectations.is_empty() {
        diagnostics.retain(|d| {
            !(matches!(d.code, svn_typecheck::DiagnosticCode::Numeric(2578))
                && missing_import_expectations
                    .iter()
                    .any(|(file, line)| *file == d.source_path && *line == d.line))
        });
    }
    if !missing_import_diags.is_empty() {
        let existing_2307: std::collections::HashSet<(&PathBuf, u32, &str)> = diagnostics
            .iter()
            .filter(|d| matches!(d.code, svn_typecheck::DiagnosticCode::Numeric(2307)))
            .map(|d| (&d.source_path, d.line, d.message.as_str()))
            .collect();
        missing_import_diags
            .retain(|d| !existing_2307.contains(&(&d.source_path, d.line, d.message.as_str())));
        drop(existing_2307);
        diagnostics.append(&mut missing_import_diags);
    }

    // Compiler-warning bridge: ask the user's `svelte/compiler` for any
    // non-typecheck diagnostics (`state_referenced_locally`,
    // `element_invalid_self_closing_tag`, accessibility hints, etc.).
    // Skipped when `--diagnostic-sources` opts out of `svelte`. Each
    // emitted warning gets routed through `apply_compiler_override`
    // first so `--compiler-warnings code:severity` reclassifications
    // win.
    let mark = std::time::Instant::now();
    // Files with a fatal Svelte parse error (native mode). Their tsgo
    // overlay is garbage, so we drop tsgo's diagnostics for them below
    // and report only the syntax error.
    let mut broken_files: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    if sources.svelte {
        // The warnings already reported, by [`WarningKey`]. Only one of
        // the native pass and the bridge runs, and the key counts repeats
        // at one position, so nothing the compiler said twice is lost.
        let mut seen: std::collections::HashSet<WarningKey> = std::collections::HashSet::new();

        if run_native {
            // Fatal compile diagnostics (syntax errors → marked broken so
            // their tsgo noise is dropped below; analyze-phase structural
            // errors like gh#30's const placement → not broken, tsgo still
            // runs) AND lint warnings, all from a single parse per file.
            // Already computed inside the emit fan-out from its parse
            // (which always runs); the aux tail's `None`s flatten away
            // and in-scope source order is preserved.
            let per_file: Vec<NativeFileDiagnostics> =
                native_results.into_iter().flatten().collect();
            merge_native_diagnostics(
                per_file,
                compiler_overrides,
                &mut diagnostics,
                &mut seen,
                &mut broken_files,
            );
        }

        // TSGO-ENHANCEMENT: a component svelte2tsx can't convert is
        // dropped above, as `--tsgo` drops it: no diagnostic, not
        // counted. The default engine counts it and reports the
        // compiler's error and svelte2tsx's; do the same for every one
        // svelte2tsx really rejects. Its program holds the tsconfig's
        // components and those a file of the program imports, so one
        // outside the tsconfig counts when tsgo's program imports it.
        let mut rejections_reported: std::collections::HashSet<PathBuf> =
            std::collections::HashSet::new();
        if !disable_enhance && !dropped_files.is_empty() {
            let rejected_outside: Vec<PathBuf> = svelte_sources[svelte_sources_in_scope_end..]
                .iter()
                .filter(|(p, _)| dropped_files.contains(p))
                .map(|(p, _)| p.clone())
                .collect();
            // A rejected component inside the tsconfig is a file of the
            // default engine's program (as the script it falls back to),
            // so what that script imports is in the program as well.
            let rejected_inside: Vec<PathBuf> = svelte_sources[..svelte_sources_in_scope_end]
                .iter()
                .filter(|(p, _)| dropped_files.contains(p))
                .map(|(p, _)| p.clone())
                .collect();
            let mut importers = program_files.clone();
            importers.extend(rejected_inside.iter().cloned());
            let imported: std::collections::HashSet<PathBuf> = svn_enhance::components_imported_by(
                svelte_import_resolver_ref,
                &importers,
                &rejected_inside,
                &rejected_outside,
            )
            .into_iter()
            .collect();
            let rejected: Vec<(PathBuf, String)> = svelte_sources
                .iter()
                .enumerate()
                .filter(|(i, (p, _))| {
                    dropped_files.contains(p)
                        && (*i < svelte_sources_in_scope_end || imported.contains(p))
                })
                .map(|(_, (p, s))| (p.clone(), String::from(&**s)))
                .collect();
            let rejected_sources: std::collections::HashMap<PathBuf, String> =
                rejected.iter().cloned().collect();
            let rejections = svn_enhance::parse_rejections(
                workspace,
                &rejected,
                |p| config_resolver_ref.for_path(p).preprocess_configured,
                |p| {
                    conversion_errors
                        .get(p)
                        .map(|e| (e.start, e.end, e.message.clone()))
                },
            );
            let (rejections, accepted) = rejections
                .map(|r| (r.rejected, r.accepted))
                .unwrap_or_default();
            // Our parser could not read a component the compiler parses,
            // so it stays out of the run; svelte-check would check it, and
            // a clean result must not hide that it was not. One dropped
            // because svelte2tsx refuses it is left out by upstream too.
            for file in accepted.iter().filter(|f| parser_dropped.contains(*f)) {
                let shown = file.strip_prefix(workspace).unwrap_or(file);
                svn_core::notes::say(format!(
                    "svelte-check-native: {} was not checked: svelte/compiler parses it, \
                     but svelte-check-native's parser rejects it",
                    shown.display()
                ));
            }
            for rejection in rejections {
                dropped_files.remove(&rejection.file);
                // A preprocessor's or the config's error stands in for
                // what the compiler says; svelte2tsx's error stays.
                let replacement = rejected_replacements.remove(&rejection.file);
                let compiled = replacement.is_none();
                diagnostics.extend(replacement);
                diagnostics.extend(
                    rejection
                        .diagnostics
                        .into_iter()
                        .filter(|d| {
                            compiled
                                || matches!(d.kind, svn_enhance::RejectionKind::Conversion { .. })
                        })
                        .filter(|d| match &d.kind {
                            svn_enhance::RejectionKind::CompilerWarning(code) => {
                                !rejected_sources.get(&rejection.file).is_some_and(|source| {
                                    fallback_transpile::is_transpile_false_positive(
                                        code, &d.message, source,
                                    )
                                })
                            }
                            _ => true,
                        })
                        .filter_map(|d| {
                            rejection_diagnostic(&rejection.file, d, compiler_overrides)
                        }),
                );
                rejections_reported.insert(rejection.file);
            }
            // Its importers see the component's script, as the default
            // engine's language server falls back to it.
            let reported: Vec<(PathBuf, String)> = rejected
                .into_iter()
                .filter(|(p, _)| rejections_reported.contains(p))
                .collect();
            let at_imports = svn_enhance::rejected_import_diagnostics(
                svelte_import_resolver_ref,
                tsconfig,
                &program_files,
                &reported,
            );
            // A `// @ts-expect-error` above such an import has its error
            // now; the compiler saw none there and called it unused.
            if !at_imports.satisfied_expectations.is_empty() {
                diagnostics.retain(|d| {
                    !(matches!(d.code, svn_typecheck::DiagnosticCode::Numeric(2578))
                        && at_imports
                            .satisfied_expectations
                            .iter()
                            .any(|(file, line)| *file == d.source_path && *line == d.line))
                });
            }
            // What the compiler said of what a rejected component exports,
            // it said of svelte's `*.svelte` declaration.
            if !at_imports.judged_names.is_empty() {
                diagnostics.retain(|d| {
                    let ts = matches!(
                        d.source,
                        svn_typecheck::DiagnosticSource::Ts
                            | svn_typecheck::DiagnosticSource::Js
                            | svn_typecheck::DiagnosticSource::Unlabeled
                    );
                    let svn_typecheck::DiagnosticCode::Numeric(code) = d.code else {
                        return true;
                    };
                    !(ts && at_imports.judged_wrongly(&d.source_path, d.line, d.column, code))
                });
            }
            for d in at_imports.diagnostics {
                let script_is_ts = d.file.extension().is_some_and(|e| e == "svelte")
                    && std::fs::read_to_string(&d.file)
                        .is_ok_and(|source| svn_parser::is_ts_svelte(&source));
                diagnostics.push(enhancement_type_error(d, script_is_ts));
            }
        }

        let run_bridge = matches!(svelte_warnings_mode, SvelteWarningsMode::Bridge);
        if run_bridge {
            // Every discovered component, the out-of-tsconfig-scope aux
            // tail included: compiler diagnostics are not scoped by the
            // tsconfig (the native pass above lints the same set). A
            // monorepo root whose tsconfig includes no components
            // otherwise compiles nothing.
            //
            // `compile_batch` wants owned Strings (they cross a worker
            // boundary); copy out of the shared Arcs — bridge mode is
            // the opt-in slow path and already spawns JS subprocesses.
            let bridge_sources: Vec<(PathBuf, String)> = std::mem::take(&mut svelte_sources)
                .into_iter()
                // TSGO-ENHANCEMENT: already reported above.
                .filter(|(p, _)| !rejections_reported.contains(p))
                // A component left out of the run has no diagnostics of
                // any kind: its compile error would name a file that is
                // not counted.
                .filter(|(p, _)| !dropped_files.contains(p))
                .map(|(p, s)| (p, String::from(&*s)))
                .collect();
            match svn_svelte_compiler::compile_batch_with_config(
                workspace,
                bridge_sources,
                bridge_config,
            ) {
                Ok(per_file) => {
                    for (path, warnings) in per_file {
                        let mut occurrences = std::collections::HashMap::new();
                        for w in warnings {
                            let severity =
                                apply_compiler_override(&w.code, w.severity, compiler_overrides);
                            let Some(severity) = severity else { continue };
                            let href = compiler_code_docs_url(&w.code, severity);
                            let site = (w.code.clone(), w.start.line, w.start.column);
                            let key = warning_key(&mut occurrences, &path, site);
                            if !seen.insert(key) {
                                continue;
                            }
                            // svelte/compiler emits 1-based line numbers
                            // but 0-based column offsets. CheckDiagnostic
                            // is documented as 1-based across the board
                            // (and the formatter subtracts 1 to convert
                            // back to 0-based LSP-style on the way out),
                            // so add 1 to columns at the source-of-truth
                            // boundary.
                            diagnostics.push(svn_typecheck::CheckDiagnostic {
                                source_path: path.clone(),
                                line: w.start.line,
                                column: w.start.column.saturating_add(1),
                                end_line: w.end.line,
                                end_column: w.end.column.saturating_add(1),
                                severity,
                                code: svn_typecheck::DiagnosticCode::Slug(w.code.clone()),
                                message: w.message,
                                source: svn_typecheck::DiagnosticSource::Svelte,
                                code_description_url: href,
                                position_unknown: false,
                            });
                        }
                    }
                }
                Err(e) => {
                    // The run was asked for the compiler's own
                    // diagnostics and has none of them. Reporting the
                    // rest would pass for a clean run where nothing on
                    // the Svelte side was checked, so the run fails, the
                    // way it does when the TypeScript compiler cannot
                    // complete: the reason on stderr, nothing on stdout,
                    // exit 1.
                    eprintln!("Error: --svelte-warnings=bridge could not run svelte/compiler: {e}");
                    eprintln!("svelte-check failed");
                    return Err(ExitCode::from(1));
                }
            }
        }
    }
    // Drop tsgo's diagnostics for files we flagged with a fatal parse
    // error — their overlay was generated from a recovered (garbage)
    // AST, so any TS diagnostic on them is noise. Upstream reports only
    // the parse error for such files. The Svelte-source parse error
    // itself is retained.
    if !broken_files.is_empty() {
        diagnostics.retain(|d| {
            matches!(d.source, svn_typecheck::DiagnosticSource::Svelte)
                || !broken_files.contains(&d.source_path)
        });
    }
    let t_compiler = mark.elapsed();

    // The language server's plugin host reports nothing for a component
    // inside `node_modules` (`canSkipDiagnostics`), unless it sits below
    // `src/node_modules`, Sapper's convention.
    let plugin_host_skips = |path: &Path| {
        let text = path.to_string_lossy().replace('\\', "/");
        text.contains("/node_modules/") && !text.contains("/src/node_modules/")
    };
    diagnostics.retain(|d| {
        !(matches!(
            d.source,
            svn_typecheck::DiagnosticSource::Svelte | svn_typecheck::DiagnosticSource::SvelteStyle
        ) && plugin_host_skips(&d.source_path))
    });
    // The CSS plugin's diagnostics follow the compiler's, file by file. A
    // component left out of the run (the compiler or svelte2tsx rejects
    // it) has none, as it has no entry upstream.
    let mark = std::time::Instant::now();
    if let Some(running) = css_checking {
        let answers = running.join();
        answers.note_if_not_run();
        for (idx, mut found) in answers.per_item {
            let path = &svelte_sources[idx].0;
            if !dropped_files.contains(path)
                && !broken_files.contains(path)
                && !plugin_host_skips(path)
            {
                diagnostics.append(&mut found);
            }
        }
    }

    let t_css = mark.elapsed();

    // `--ignore-node-modules-warnings`: drop every Svelte-source
    // warning whose path contains a `node_modules/` component.
    // Mirrors upstream's common `warningFilter: (w) => !w.filename?.
    // includes('node_modules')` pattern (19/100 sampled real-world
    // uses in a survey of public svelte.config files). Only
    // affects Svelte diagnostics; TS/JS diagnostics fall through
    // because tsgo's `include`/`exclude` already own that boundary.
    // A compile's warnings only: the compiler's `warningFilter` never sees
    // an error it throws.
    let is_compiler_warning = |d: &svn_typecheck::CheckDiagnostic| {
        matches!(d.source, svn_typecheck::DiagnosticSource::Svelte)
            && matches!(&d.code, svn_typecheck::DiagnosticCode::Slug(code) if svn_lint::is_warning_code(code))
    };
    if ignore_node_modules_warnings {
        diagnostics
            .retain(|d| !is_compiler_warning(d) || !path_is_under_node_modules(&d.source_path));
    }

    // Tier 2: apply the drop rules we statically translated from each
    // file's NEAREST `svelte.config.js` `warningFilter` (per-document
    // resolution, mirroring upstream's configLoader). Applies only to
    // the Svelte diagnostic source — TS/JS diagnostics are tsgo's
    // domain.
    diagnostics.retain(|d| {
        if !is_compiler_warning(d) {
            return true;
        }
        let plan = &config_resolver.for_path(&d.source_path).warning_filter_plan;
        if plan.rules.is_empty() && plan.constant.is_none() {
            return true;
        }
        let code = match &d.code {
            svn_typecheck::DiagnosticCode::Slug(s) => s.as_str(),
            svn_typecheck::DiagnosticCode::Numeric(_)
            | svn_typecheck::DiagnosticCode::Missing
            | svn_typecheck::DiagnosticCode::ConversionFailed => "",
        };
        !plan.should_drop(code, Some(&d.source_path))
    });

    // `--tsgo-diagnostics` block — printed to stderr so machine-output
    // consumers parsing stdout (editors, CI wrappers) don't have to
    // skip past perf stats. Same stream choice as `--timings`.
    if let Some(block) = tsgo_diag_block.as_deref() {
        eprintln!();
        eprintln!("tsgo --extendedDiagnostics");
        eprintln!("{block}");
    }

    if timings {
        let error_count = diagnostics
            .iter()
            .filter(|d| matches!(d.severity, svn_typecheck::Severity::Error))
            .count();
        let warning_count = diagnostics
            .iter()
            .filter(|d| matches!(d.severity, svn_typecheck::Severity::Warning))
            .count();
        let total = phase_start.elapsed();
        eprintln!();
        eprintln!("Phase                        Duration");
        eprintln!("─────────────────────────────────────");
        eprintln!("discovery                    {:>9.2?}", t_discovery);
        eprintln!("parse + analyze + emit       {:>9.2?}", t_emit);
        eprintln!("config load (wait)           {:>9.2?}", t_configs);
        if replayed {
            eprintln!("tsgo type-check (replayed)   {:>9.2?}", t_typecheck);
        } else {
            eprintln!("tsgo type-check              {:>9.2?}", t_typecheck);
        }
        // The side processes run beside the phases above; these two are
        // what the run still had to wait for them afterwards.
        eprintln!("preprocessed lint (wait)     {:>9.2?}", t_preprocessed);
        eprintln!("svelte diagnostics           {:>9.2?}", t_compiler);
        eprintln!("css diagnostics (wait)       {:>9.2?}", t_css);
        eprintln!("─────────────────────────────────────");
        eprintln!("total (incl. format/exit)    {:>9.2?}", total);
        eprintln!(
            "files: {} | errors: {} | warnings: {}",
            svelte_files.len(),
            error_count,
            warning_count,
        );
    }

    // Denominator entries: every discovered `.svelte` + Kit file counts
    // toward `<N> FILES` while a `svelte` or `css` source is enabled —
    // upstream's per-entry seeding early-returns for js-only selections
    // and the count collapses to diagnostic-bearing files.
    let file_order: Vec<PathBuf> = svelte_files_all
        .iter()
        .filter(|f| !dropped_files.contains(*f))
        .chain(kit_files_raw.iter())
        .cloned()
        .collect();
    let entries = if sources.svelte || sources.css {
        file_order.clone()
    } else {
        Vec::new()
    };
    if let Some(key) = &run_cache_key
        && let Some(kit_types_snapshot) = kit_types_snapshot
        && !svn_core::notes::said_something_once()
    {
        run_cache::save(
            workspace,
            key,
            started,
            discovered_lists,
            consulted,
            kit_types_snapshot,
            run_cache::Results {
                diagnostics: diagnostics.clone(),
                entries: entries.clone(),
                file_order: file_order.clone(),
                notes: svn_core::notes::said_since(notes_before),
            },
        );
    }
    Ok(ProjectRun {
        diagnostics,
        entries,
        file_order,
    })
}

/// `--emit-ts` flow: discover `.svelte` files, parse, emit, print to stdout
/// with file separators. Exits 0 unconditionally — debug-mode is best-effort.
fn run_emit_ts(workspace: &Path) -> ExitCode {
    // Same relative keying as the check path — `--emit-ts` output is what
    // the emit snapshots lock, so it must be checkout-location-independent.
    svn_emit::set_render_hash_root(workspace);
    svn_emit::set_svelte_major(svn_typecheck::workspace_svelte_major(workspace));
    let mut files = discover_svelte_files(workspace);
    // Directory traversal order is filesystem-dependent (APFS yields
    // sorted entries, ext4 hash order), so multi-file emits would print
    // in a different order per OS. Sort so the snapshot output is
    // deterministic everywhere. Debug flow only — the check path keeps
    // upstream's discovery order.
    files.sort();
    if files.is_empty() {
        eprintln!(
            "svelte-check-native: no .svelte files found under {}",
            workspace.display()
        );
        return ExitCode::from(0);
    }

    for file in &files {
        let source = match std::fs::read_to_string(file) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("failed to read {}: {err}", file.display());
                continue;
            }
        };

        let (doc, parse_errors) = svn_parser::parse_sections(&source);
        for err in &parse_errors {
            eprintln!("{}: parse warning: {err}", file.display());
        }

        let (fragment, template_errors) =
            svn_parser::parse_all_template_runs(&source, &doc.template.text_runs);
        for err in &template_errors {
            eprintln!("{}: template warning: {err}", file.display());
        }

        let summary = svn_analyze::walk_template(&fragment, &source);
        let is_ts = svn_parser::is_ts_svelte(&source);
        let emitted = svn_emit::emit_document_with_lang(&doc, &fragment, &summary, file, is_ts);
        let display_path = file
            .strip_prefix(workspace)
            .unwrap_or(file)
            .display()
            .to_string();
        println!("// === {display_path} ===");
        println!("{}", emitted.typescript);
    }

    ExitCode::from(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use svn_typecheck::Severity;

    // ---- CLI flag surface ----

    /// A crash is a failed run: svelte-check prints the error and
    /// "svelte-check failed" and exits 1, like any other failure.
    #[test]
    fn a_refused_stack_size_falls_to_the_next_smaller() {
        let built = first_that_builds(&STACK_SIZES, |size| (size <= 16 << 20).then_some(()));
        assert_eq!(built, Some((16 << 20, ())));
        assert_eq!(first_that_builds(&STACK_SIZES, |_| None::<()>), None);
        assert_eq!(
            first_that_builds(&STACK_SIZES, |_| Some(())),
            Some((DEEP_STACK, ()))
        );
    }

    #[test]
    fn a_panicked_check_exits_1() {
        let panicked: std::thread::Result<ExitCode> = Err(Box::new("boom"));
        assert_eq!(finished(panicked), ExitCode::from(1));
    }

    #[test]
    fn config_flag_is_parsed() {
        // `--config <path>` (upstream #3031/#3066) is accepted and
        // captured for Svelte-config override.
        let cli = Cli::try_parse_from(["svelte-check-native", "--config", "my.svelte.config.js"])
            .expect("--config should parse");
        assert_eq!(
            cli.config.as_deref(),
            Some(Path::new("my.svelte.config.js"))
        );
    }

    #[test]
    fn tsgo_flag_is_accepted_as_noop() {
        // We are definitionally tsgo-powered; `--tsgo` is accepted for
        // drop-in compat but selects nothing.
        let cli = Cli::try_parse_from(["svelte-check-native", "--tsgo"]).expect("--tsgo parses");
        assert!(cli.tsgo);
    }

    #[test]
    fn tsgo_experimental_api_flag_is_accepted_as_noop() {
        // Upstream svelte-check's `test-sanity.js` (our `upstream_sanity`
        // gate) runs the binary with `--tsgo-experimental-api` and
        // expects identical output. We always use tsgo, so it's a no-op
        // accept that produces the same diagnostics as the default path.
        let cli = Cli::try_parse_from(["svelte-check-native", "--tsgo-experimental-api"])
            .expect("--tsgo-experimental-api should parse");
        assert!(cli.tsgo_experimental_api);
    }

    #[test]
    fn disable_enhance_flag_is_parsed() {
        // TSGO-ENHANCEMENT kill-switch. Off by default; the flag opts out.
        let default = Cli::try_parse_from(["svelte-check-native"]).expect("parses");
        assert!(!default.disable_enhance);
        let cli = Cli::try_parse_from(["svelte-check-native", "--disable-enhance"])
            .expect("--disable-enhance parses");
        assert!(cli.disable_enhance);
    }

    #[test]
    fn external_components_flag_is_parsed() {
        let default = Cli::try_parse_from(["svelte-check-native"]).expect("parses");
        assert!(!default.external_components);
        let cli = Cli::try_parse_from(["svelte-check-native", "--external-components"])
            .expect("--external-components parses");
        assert!(cli.external_components);
    }

    // ---- parse_diagnostic_sources ----

    #[test]
    fn diagnostic_sources_default_matches_upstream() {
        // svelte-check's default is `['js', 'css', 'svelte']`.
        let s = parse_diagnostic_sources(None).unwrap();
        assert!(s.js && s.svelte && s.css);
    }

    #[test]
    fn diagnostic_sources_explicit_names() {
        let s = parse_diagnostic_sources(Some("js, svelte")).unwrap();
        assert!(s.js && s.svelte && !s.css);
        let s = parse_diagnostic_sources(Some("js,svelte,css")).unwrap();
        assert!(s.js && s.svelte && s.css);
    }

    #[test]
    fn diagnostic_sources_other_spellings_are_dropped() {
        // svelte-check keeps only the exact names `js`, `css` and
        // `svelte`: `ts`, another letter case, and the style dialects
        // enable nothing, and an unknown name is no error.
        for other in [
            "ts",
            "typescript",
            "JS",
            "Svelte",
            "scss",
            "sass",
            "less",
            "postcss",
        ] {
            let s = parse_diagnostic_sources(Some(other)).unwrap();
            assert!(!s.js && !s.svelte && !s.css, "{other} must enable nothing");
        }
        let s = parse_diagnostic_sources(Some("js,frobnicate,svelte")).unwrap();
        assert!(s.js && s.svelte && !s.css);
    }

    #[test]
    fn compiler_docs_url_routes_warning_to_compiler_warnings_anchor() {
        assert_eq!(
            compiler_code_docs_url("state_referenced_locally", Severity::Warning),
            Some(
                "https://svelte.dev/docs/svelte/compiler-warnings#state_referenced_locally"
                    .to_string()
            ),
        );
    }

    #[test]
    fn tsconfig_syntax_matches_typescripts_config_reader() {
        // Results of `ts.parseConfigFileTextToJson` (TypeScript 5.9).
        let code = |text: &str| tsconfig_syntax_error(text).map(|(at, m)| (at, m[..6].to_string()));
        for ok in [
            r#"{ "a": 1, }"#,
            "{ // x\n \"a\": /* y */ 1 }",
            r#"{ "a": 0x10 }"#,
            r#"{ "a": .5 }"#,
            r#"{ "a": [1,] }"#,
            r#"{ "a": -1 }"#,
            "",
        ] {
            assert_eq!(code(ok), None, "{ok}");
        }
        assert_eq!(code("{ 'a': 1 }"), Some((2, "TS1327".into())));
        assert_eq!(code("{ a: 1 }"), Some((2, "TS1327".into())));
        assert_eq!(code(r#"{ "a": 'x' }"#), Some((7, "TS1327".into())));
        assert_eq!(code(r#"{ "a": +1 }"#), Some((7, "TS1328".into())));
        assert_eq!(code(r#"{ "a": Infinity }"#), Some((7, "TS1328".into())));
        assert_eq!(code(r#"{ "a": NaN }"#), Some((7, "TS1328".into())));
        assert!(code(r#"{ "a": 1"#).is_some());
    }

    #[test]
    fn compiler_docs_url_routes_error_to_compiler_errors_anchor() {
        // Bridge-emitted compile-error codes (parse errors, etc.)
        // go to the compiler-errors page, not warnings.
        assert_eq!(
            compiler_code_docs_url("compile_error", Severity::Error),
            Some("https://svelte.dev/docs/svelte/compiler-errors#compile_error".to_string()),
        );
    }

    #[test]
    fn compiler_docs_url_normalizes_hyphens_to_underscores() {
        // svelte.dev's anchor slugs use underscores; upstream
        // svelte-check normalizes hyphenated codes before joining.
        assert_eq!(
            compiler_code_docs_url("element-invalid-self-closing-tag", Severity::Warning),
            Some(
                "https://svelte.dev/docs/svelte/compiler-warnings#element_invalid_self_closing_tag"
                    .to_string()
            ),
        );
    }

    #[test]
    fn compiler_docs_url_skips_codes_without_separator() {
        // Single-word codes like "unknown" aren't documented
        // anchors; upstream's filter requires at least one `_` or `-`.
        assert_eq!(compiler_code_docs_url("unknown", Severity::Warning), None);
    }

    #[test]
    fn compiler_docs_url_skips_uppercase_first_char() {
        // Upstream filters out codes whose first char isn't a lower
        // ASCII letter (rules out TS numeric codes, PascalCase, etc.).
        assert_eq!(compiler_code_docs_url("TS2322", Severity::Warning), None);
        assert_eq!(
            compiler_code_docs_url("PascalCase_code", Severity::Warning),
            None,
        );
    }

    #[test]
    fn compiler_docs_url_skips_empty_code() {
        assert_eq!(compiler_code_docs_url("", Severity::Warning), None);
    }

    #[test]
    fn compiler_docs_url_accepts_hyphen_only_code() {
        // Codes with `-` but no `_` still pass the filter; normalize
        // to underscore in the URL.
        assert_eq!(
            compiler_code_docs_url("a11y-autofocus", Severity::Warning),
            Some("https://svelte.dev/docs/svelte/compiler-warnings#a11y_autofocus".to_string()),
        );
    }
}

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;
