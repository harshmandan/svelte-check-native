//! The TypeScript 7 mode's compiler run: TypeScript 7.1+ reads `.svelte`
//! files itself, through the content mapper the project's tsconfig
//! names in `contentMappers`, and we are that mapper.
//!
//! svelte-check opens the tsconfig and every tsconfig it references,
//! transitively, and checks each project with its own options. Each
//! project here is checked through a copy of its tsconfig, written beside
//! it for the run, that changes one thing: the `@sveltejs/ts-content-mapper`
//! entry of `contentMappers` points at a package of ours whose command
//! is this binary's `--content-mapper` mode. Everything else — files,
//! options, other mappers, where problems in the file are — is the
//! project's own. Where the copy can't be written, a config in our cache
//! `extends` the project's instead, re-emitting what resolves against the
//! root config's folder.
//!
//! The compiler runs once per project, from the project's directory, as
//! svelte-check runs it (`ts7/projects.ts`): `tsc --project <config>
//! --runExternalCode --noEmit --pretty true --noErrorTruncation --locale
//! en --listFiles --explainFiles false --tsBuildInfoFile <in our cache>`,
//! with `--incremental true` for `--incremental` or a project that sets
//! `incremental` or `composite`. No `--build`: a referenced project is
//! read from its declaration files, and one that isn't built is TS6305.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::cache::{self, CacheLayout};
use crate::discovery::TsgoBinary;
use crate::runner::{self, RunOutput};
use crate::types::CheckError;

/// svelte2tsx's `svelte-native-jsx.d.ts`, verbatim.
const SVELTE_NATIVE_JSX: &str = include_str!("svelte_native_jsx.d.ts");

/// Checks a list of files through TypeScript's API; see its header.
const LISTED_CHECK: &str = include_str!("listed_check.mjs");

/// The package svelte-check's projects name as their content mapper.
pub const SVELTE_CONTENT_MAPPER: &str = "@sveltejs/ts-content-mapper";

/// One project's compiler run.
#[derive(Debug)]
pub struct ProjectRun {
    /// The project's own tsconfig.
    pub tsconfig: PathBuf,
    /// Whether the project (after `extends`) has a non-empty
    /// `contentMappers` array.
    pub has_content_mappers: bool,
    pub output: RunOutput,
}

/// What the run needs from the caller.
pub struct Ts7Inputs<'a> {
    pub workspace: &'a Path,
    /// The root tsconfig (absolute).
    pub tsconfig: &'a Path,
    /// The TypeScript 7.1+ compiler.
    pub compiler: &'a TsgoBinary,
    /// The binary to start as the content mapper (this executable).
    pub mapper_exe: &'a Path,
    /// The environment variable the mapper reads its shim list from.
    pub shims_env: &'a str,
    /// More environment for the mapper: what makes its emit the same as
    /// the check's (`svelte-check-native --content-mapper` reads them).
    pub mapper_env: &'a [(&'a str, OsString)],
    pub include_suggestions: bool,
    /// Check only these files' types, where the TypeScript found can.
    pub listed: Option<ListedFiles<'a>>,
}

/// The files a check is about, and what asking TypeScript's API for
/// them alone takes.
pub struct ListedFiles<'a> {
    /// `{"files": […], "directories": […]}`, absolute, `/`-separated.
    pub selection: Value,
    /// The JavaScript runtime the API's client runs on.
    pub runtime: &'a Path,
    /// The directory of the TypeScript package.
    pub typescript_package: &'a Path,
}

/// What a check returns: each project's run, and the shim files the
/// content mapper referenced (in order), which the virtual text of every
/// `.svelte` file starts with.
#[derive(Debug)]
pub struct Ts7Output {
    pub projects: Vec<ProjectRun>,
    pub shims: Vec<PathBuf>,
}

/// Check the root project and every project it references.
pub fn check(inputs: &Ts7Inputs<'_>) -> Result<Ts7Output, CheckError> {
    let layout = CacheLayout::for_workspace(inputs.workspace);
    cache::ensure_version_stamp(&layout.root)?;
    let dir = layout.root.join("ts7");
    std::fs::create_dir_all(&dir)?;

    let shim_text = crate::resolve_shim_text(
        !crate::has_real_svelte(inputs.workspace),
        crate::svelte_html_types(inputs.workspace).is_none(),
    );
    cache::write_if_changed(&layout.svelte_shims, &shim_text)?;
    // svelte2tsx's virtual code references its own `svelte-native-jsx.d.ts`
    // beside its shims; ours does too, so the program (and svelte-check's
    // file count) has the same files.
    let native_jsx = dir.join("svelte-native-jsx.d.ts");
    cache::write_if_changed(&native_jsx, SVELTE_NATIVE_JSX)?;
    let mut shims = vec![layout.svelte_shims.clone(), native_jsx];
    shims.extend(crate::svelte_html_types(inputs.workspace));
    let shims_value = std::env::join_paths(&shims)
        .map_err(|err| CheckError::Io(std::io::Error::other(err.to_string())))?;

    let mapper_package = dir.join("content-mapper");
    write_mapper_package(&mapper_package, inputs.mapper_exe)?;

    let projects = projects(inputs.tsconfig);

    // TypeScript reads Svelte's declarations from disk, where a
    // `declare module '*.svelte'` resolves every import of a component,
    // the missing ones too. svelte-check blanks that declaration in the
    // project's Svelte before it checks, and again in any other copy the
    // programs turn out to read, checking once more if it had to.
    let svelte_types = |from: &Path| {
        crate::ts_version::find_package("svelte", from)
            .and_then(|svelte| Some(svelte.package_json.parent()?.join("types/index.d.ts")))
    };
    let failed = |message: String| {
        CheckError::Ts7(format!(
            "Cannot prepare Svelte declarations for TypeScript: {message}"
        ))
    };
    remove_svelte_ambient_declarations(
        projects
            .iter()
            .filter_map(|config| svelte_types(config.parent()?)),
    )
    .map_err(failed)?;
    let runs = loop {
        let runs = run_projects(inputs, &projects, &dir, &mapper_package, &shims_value)?;
        let read = runs
            .iter()
            .flat_map(|run| &run.output.program_files)
            .filter(|file| {
                file.to_string_lossy()
                    .replace('\\', "/")
                    .ends_with("/node_modules/svelte/types/index.d.ts")
            })
            .cloned();
        if remove_svelte_ambient_declarations(read)
            .map_err(failed)?
            .is_empty()
        {
            break runs;
        }
    };
    Ok(Ts7Output {
        projects: runs,
        shims,
    })
}

/// The tsconfigs checked: the given one, then every project it
/// references, directly or through another.
pub fn projects(tsconfig: &Path) -> Vec<PathBuf> {
    let mut projects = vec![tsconfig.to_path_buf()];
    projects.extend(
        svn_core::tsconfig::flatten_references_from_chain(tsconfig)
            .into_iter()
            .map(|reference| reference.config_path)
            .filter(|path| path != tsconfig),
    );
    projects
}

/// One compiler run per project, in order.
fn run_projects(
    inputs: &Ts7Inputs<'_>,
    projects: &[PathBuf],
    dir: &Path,
    mapper_package: &Path,
    shims_value: &OsString,
) -> Result<Vec<ProjectRun>, CheckError> {
    let mut runs = Vec::with_capacity(projects.len());
    for (index, project) in projects.iter().enumerate() {
        let chain = svn_core::tsconfig::load_chain(project).unwrap_or_default();
        let mappers = svn_core::tsconfig::winning_field(&chain, |f| f.content_mappers.as_ref())
            .map(|(_, value)| value.clone());
        let has_content_mappers = mappers
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|list| !list.is_empty());
        // svelte-check hands TypeScript the project's tsconfig itself. A
        // copy of it beside it, naming our mapper, reads the same: every
        // relative path, `${configDir}`, the default `include` and the
        // positions of problems in the file are the project's own.
        let own_mappers = chain.first().is_some_and(|f| f.content_mappers.is_some());
        let copy = std::fs::read_to_string(project)
            .ok()
            .map(|text| config_copy(&text, own_mappers, mappers.as_ref(), mapper_package))
            .and_then(|text| ConfigCopy::write(project, &text));
        // Without one (a folder we can't write to), a config in our cache
        // that `extends` the project's.
        let generated = match &copy {
            Some(copy) => copy.path.clone(),
            None => {
                let project_dir = project.parent().unwrap_or(inputs.workspace);
                let generated_dir = cache::CacheLayout::for_workspace(project_dir)
                    .root
                    .join("ts7");
                std::fs::create_dir_all(&generated_dir)?;
                let generated = generated_dir.join(format!("tsconfig.{index}.json"));
                let config = generated_config(project, &chain, mappers, mapper_package);
                cache::write_if_changed(&generated, &serde_json::to_string_pretty(&config)?)?;
                generated
            }
        };

        let mut env: Vec<(&str, OsString)> = [(inputs.shims_env, shims_value.clone())]
            .into_iter()
            .chain(inputs.mapper_env.iter().cloned())
            .collect();
        let project_dir = project.parent().unwrap_or(inputs.workspace);
        // A fallback config lives in the cache. The mapper must still
        // look up the original project's Svelte options and callbacks.
        if copy.is_none() {
            env.push(("SVN_MAPPER_PROJECT", project.as_os_str().to_owned()));
        }
        // Where an incremental project's build info goes: never into the
        // project, whatever its config inherits.
        let build_info = dir.join(format!(
            "{}.tsbuildinfo",
            blake3::hash(project.to_string_lossy().as_bytes()).to_hex()
        ));
        let set = |pick: fn(&svn_core::tsconfig::CompilerOptions) -> Option<bool>| {
            svn_core::tsconfig::winning_field(&chain, |f| pick(&f.compiler_options))
                .is_some_and(|(_, value)| value)
        };
        // Declaration problems are reported only for a program without
        // any other error, which takes checking all of it to know.
        if let Some(listed) = &inputs.listed
            && let Some(copy) = &copy
            && !set(|o| o.declaration)
            && !set(|o| o.composite)
            && let Some(mut output) =
                check_listed(inputs, listed, copy, dir, project_dir, &build_info, &env)
        {
            copy.attribute_to_project(&mut output, project_dir);
            runs.push(ProjectRun {
                tsconfig: project.clone(),
                has_content_mappers,
                output,
            });
            continue;
        }
        let mut args: Vec<OsString> = [
            "--runExternalCode",
            "--noEmit",
            "--locale",
            "en",
            // `explainFiles` replaces the file list's paths with prose.
            "--explainFiles",
            "false",
            "--tsBuildInfoFile",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        args.push(build_info.into_os_string());
        if crate::incremental() || set(|o| o.incremental) || set(|o| o.composite) {
            args.extend(["--incremental", "true"].map(OsString::from));
        }
        let mut output = runner::run_with(
            inputs.compiler,
            &generated,
            project_dir,
            false,
            inputs.include_suggestions,
            &args,
            &env,
        )?;
        if let Some(copy) = copy {
            copy.attribute_to_project(&mut output, project_dir);
        }
        runs.push(ProjectRun {
            tsconfig: project.clone(),
            has_content_mappers,
            output,
        });
    }
    Ok(runs)
}

/// One project's listed files, checked through TypeScript's API: the
/// whole program is loaded, and only those files' types are checked.
/// `None` when that isn't possible (a TypeScript without the API, a
/// runtime that can't run its client) or didn't complete; the compiler
/// then checks the project as always.
fn check_listed(
    inputs: &Ts7Inputs<'_>,
    listed: &ListedFiles<'_>,
    copy: &ConfigCopy,
    dir: &Path,
    project_dir: &Path,
    build_info: &Path,
    env: &[(&str, OsString)],
) -> Option<RunOutput> {
    if inputs.compiler.needs_node {
        return None;
    }
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(listed.typescript_package.join("package.json")).ok()?,
    )
    .ok()?;
    let Some(api) = api_entry(&manifest) else {
        if std::env::var_os("SVN_DEBUG_LISTED").is_some() {
            eprintln!(
                "svelte-check-native: checking every file instead: {} has no ./async export",
                listed.typescript_package.display()
            );
        }
        return None;
    };
    let api = listed.typescript_package.join(api);
    let script = dir.join("listed-check.mjs");
    cache::write_if_changed(&script, LISTED_CHECK).ok()?;

    // The API takes no compiler flags, so what the command line sets is
    // set in the copy of the tsconfig.
    let mut options = Map::new();
    options.insert("noEmit".into(), json!(true));
    options.insert("noErrorTruncation".into(), json!(true));
    // The API reads a referenced project from its source, as an editor
    // does; the command line reads its declaration files.
    options.insert(
        "disableSourceOfProjectReferenceRedirect".into(),
        json!(true),
    );
    options.insert(
        "tsBuildInfoFile".into(),
        json!(build_info.to_string_lossy()),
    );
    if inputs.include_suggestions {
        options.insert("noUnusedLocals".into(), json!(true));
        options.insert("noUnusedParameters".into(), json!(true));
    }
    let own = std::fs::read_to_string(&copy.path).ok()?;
    std::fs::write(&copy.path, with_compiler_options(&own, &options)?).ok()?;

    let mut request = listed.selection.clone();
    let fields = request.as_object_mut()?;
    let slashed = |path: &Path| json!(path.to_string_lossy().replace('\\', "/"));
    fields.insert("api".into(), json!(api.to_string_lossy()));
    fields.insert(
        "compiler".into(),
        json!(inputs.compiler.path.to_string_lossy()),
    );
    fields.insert("directory".into(), slashed(project_dir));
    fields.insert("config".into(), slashed(&copy.path));

    let mut cmd = std::process::Command::new(listed.runtime);
    cmd.arg(&script).current_dir(project_dir);
    for (name, value) in env {
        cmd.env(name, value);
    }
    let output = runner::complete(cmd, Some(request.to_string().into_bytes()), false);
    match output {
        Ok(output) => Some(output),
        Err(err) => {
            if std::env::var_os("SVN_DEBUG_LISTED").is_some() {
                eprintln!("svelte-check-native: checking every file instead: {err}");
            }
            // The compiler sets these on its command line.
            std::fs::write(&copy.path, own).ok()?;
            None
        }
    }
}

/// The file a package's `./async` export names: a plain path in
/// `typescript`, one under conditions in tsrs.
fn api_entry(manifest: &Value) -> Option<&str> {
    let entry = manifest.get("exports")?.get("./async")?;
    entry
        .as_str()
        .or_else(|| entry.get("import")?.as_str())
        .or_else(|| entry.get("default")?.as_str())
}

/// A tsconfig's text with `options` set in its `compilerOptions`, over
/// its own values. Added on a line that is there already, after the
/// options the file has, so the positions of problems in it stay.
fn with_compiler_options(text: &str, options: &Map<String, Value>) -> Option<String> {
    let mut added = Value::Object(options.clone()).to_string();
    let tokens = json_tokens(text);
    let token = |i: usize| &text[tokens[i].0..tokens[i].1];
    let mut depth = 0usize;
    let mut inside = false;
    for (i, &(at, _)) in tokens.iter().enumerate() {
        match token(i) {
            "{" | "[" => {
                inside |= depth == 1
                    && token(i) == "{"
                    && i >= 2
                    && serde_json::from_str::<String>(token(i - 2))
                        .is_ok_and(|key| key == "compilerOptions");
                depth += 1;
            }
            "}" | "]" => {
                depth = depth.checked_sub(1)?;
                if inside && depth == 1 {
                    let separator = if matches!(token(i - 1), "{" | ",") {
                        ""
                    } else {
                        ","
                    };
                    let members = &added[1..added.len() - 1];
                    return Some(format!(
                        "{}{separator}{members}{}",
                        &text[..at],
                        &text[at..]
                    ));
                }
            }
            _ => {}
        }
    }
    let &(start, after) = tokens.first()?;
    if &text[start..after] != "{" {
        return None;
    }
    added.insert_str(0, "\"compilerOptions\":");
    Some(format!("{}{added},{}", &text[..after], &text[after..]))
}

/// svelte-check's `removeSvelteAmbientDeclarations`: blank every
/// `declare module '*.svelte' { … }` in the given Svelte declaration
/// files, and say which files changed. The file is replaced, not
/// written into: a package manager's store may hold the same file
/// under a hard link, which a replacement leaves as it was.
fn remove_svelte_ambient_declarations(
    candidates: impl Iterator<Item = PathBuf>,
) -> Result<Vec<PathBuf>, String> {
    let mut patched = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for candidate in candidates {
        let missing = |e: &std::io::Error| {
            matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            )
        };
        let file = match std::fs::canonicalize(&candidate) {
            Ok(file) => file,
            Err(e) if missing(&e) => continue,
            Err(e) => {
                return Err(format!(
                    "Could not resolve declaration {}: {e}",
                    candidate.display()
                ));
            }
        };
        if !seen.insert(file.clone()) {
            continue;
        }
        let replace = || -> std::io::Result<bool> {
            let original = std::fs::read_to_string(&file)?;
            let updated = blank_ambient_declarations(&original);
            Ok(updated != original && replace_atomically(&file, &original, &updated)?)
        };
        match replace() {
            Ok(true) => patched.push(file),
            Ok(false) => {}
            Err(e) => {
                return Err(format!(
                    "Could not remove Svelte's ambient '*.svelte' declaration from {}: {e}",
                    candidate.display()
                ));
            }
        }
    }
    Ok(patched)
}

/// `text` with each `declare module '*.svelte' {` … `\n}` turned into
/// spaces, line breaks kept, so every position after it stays put.
fn blank_ambient_declarations(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let found = [
            "declare module '*.svelte' {",
            "declare module \"*.svelte\" {",
        ]
        .iter()
        .filter_map(|open| rest.find(open))
        .min();
        let Some(start) = found else { break };
        let Some(close) = rest[start..].find("\n}") else {
            break;
        };
        let end = start + close + 2;
        out.push_str(&rest[..start]);
        out.extend(
            rest[start..end]
                .chars()
                .map(|c| if c == '\n' || c == '\r' { c } else { ' ' }),
        );
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Put `updated` in place of `file`, unless it changed meanwhile.
/// `false` when another run already made the same change.
fn replace_atomically(file: &Path, original: &str, updated: &str) -> std::io::Result<bool> {
    use std::io::Write;
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let temporary =
        file.with_file_name(format!(".svelte-check-{}-{unique}.tmp", std::process::id()));
    let write = || -> std::io::Result<bool> {
        let permissions = std::fs::metadata(file)?.permissions();
        let mut handle = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        handle.write_all(updated.as_bytes())?;
        handle.set_permissions(permissions)?;
        handle.sync_all()?;
        drop(handle);
        let current = std::fs::read_to_string(file)?;
        if current != original {
            if current == updated {
                return Ok(false);
            }
            return Err(std::io::Error::other(
                "The file changed while preparing its replacement; retry the check",
            ));
        }
        std::fs::rename(&temporary, file)?;
        Ok(true)
    };
    let result = write();
    if !matches!(result, Ok(true)) {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// A copy of a project's tsconfig beside it, for one compiler run.
/// Never overwrite an existing file or follow a symlink at this path.
struct ConfigCopy {
    project: PathBuf,
    path: PathBuf,
}

impl ConfigCopy {
    fn write(project: &Path, text: &str) -> Option<Self> {
        let name = project.file_name()?.to_string_lossy();
        let path = project.with_file_name(format!(".{name}.svelte-check-native.json"));
        use std::io::Write;
        let mut file = std::fs::File::create_new(&path).ok()?;
        let copy = Self {
            project: project.to_path_buf(),
            path,
        };
        file.write_all(text.as_bytes()).ok()?;
        Some(copy)
    }

    /// Problems TypeScript reports in the copy, or that name it, are the
    /// project tsconfig's.
    fn attribute_to_project(&self, output: &mut RunOutput, workspace: &Path) {
        let mut names = vec![(
            self.path.to_string_lossy().into_owned(),
            self.project.to_string_lossy().into_owned(),
        )];
        if let (Some(dir), Some(copy_name), Some(project_name)) = (
            self.project
                .parent()
                .and_then(|d| dunce::canonicalize(d).ok()),
            self.path.file_name(),
            self.project.file_name(),
        ) {
            names.push((
                dir.join(copy_name).to_string_lossy().into_owned(),
                dir.join(project_name).to_string_lossy().into_owned(),
            ));
        }
        let copy = crate::overlay::normalize(&self.path);
        for diagnostic in &mut output.diagnostics {
            if !diagnostic.file.as_os_str().is_empty()
                && crate::overlay::normalize(&workspace.join(&diagnostic.file)) == copy
            {
                diagnostic.file = self.project.clone();
            }
            for line in std::iter::once(&mut diagnostic.message).chain(&mut diagnostic.chain) {
                for (from, to) in &names {
                    if line.contains(from.as_str()) {
                        *line = line.replace(from.as_str(), to);
                    }
                }
            }
        }
    }
}

impl Drop for ConfigCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The text of a project's tsconfig copy: the project's own, with the
/// `package` of svelte-check's content mapper entries naming ours. When
/// the entries come from a config the project extends, the copy declares
/// them itself, at the start of its object so no line below moves.
fn config_copy(
    text: &str,
    own_mappers: bool,
    mappers: Option<&Value>,
    mapper_package: &Path,
) -> String {
    let ours = json!(mapper_package.to_string_lossy()).to_string();
    let tokens = json_tokens(text);
    if own_mappers {
        let token = |i: usize| &text[tokens[i].0..tokens[i].1];
        let string_is = |i, expected: &str| {
            serde_json::from_str::<String>(token(i)).is_ok_and(|value| value == expected)
        };
        let mut out = String::with_capacity(text.len() + ours.len());
        let mut last = 0;
        let mut depth = 0usize;
        let mut in_mappers = false;
        for (i, &(start, end)) in tokens.iter().enumerate() {
            // Only contentMappers[*].package, never a plugin's nested
            // options or a similarly named field in another section.
            match token(i) {
                "[" | "{" => {
                    if depth == 1 {
                        in_mappers = token(i) == "["
                            && i >= 2
                            && token(i - 1) == ":"
                            && string_is(i - 2, "contentMappers");
                    }
                    depth += 1;
                }
                "]" | "}" => depth = depth.saturating_sub(1),
                _ => {}
            }
            let is_package_value = in_mappers
                && depth == 3
                && i >= 2
                && token(i - 1) == ":"
                && string_is(i - 2, "package")
                && string_is(i, SVELTE_CONTENT_MAPPER);
            if is_package_value {
                out.push_str(&text[last..start]);
                out.push_str(&ours);
                last = end;
            }
        }
        out.push_str(&text[last..]);
        return out;
    }
    let inherited_ours = mappers.and_then(Value::as_array).is_some_and(|entries| {
        entries
            .iter()
            .any(|e| e.get("package").and_then(Value::as_str) == Some(SVELTE_CONTENT_MAPPER))
    });
    let open = tokens.first().filter(|&&(s, e)| &text[s..e] == "{");
    match (inherited_ours, open, mappers) {
        (true, Some(&(_, after)), Some(Value::Array(entries))) => {
            let entries: Vec<Value> = entries
                .iter()
                .map(|entry| match entry {
                    Value::Object(fields)
                        if fields.get("package").and_then(Value::as_str)
                            == Some(SVELTE_CONTENT_MAPPER) =>
                    {
                        let mut fields = fields.clone();
                        fields.insert("package".into(), json!(mapper_package.to_string_lossy()));
                        Value::Object(fields)
                    }
                    other => other.clone(),
                })
                .collect();
            format!(
                "{}\"contentMappers\":{},{}",
                &text[..after],
                Value::Array(entries),
                &text[after..]
            )
        }
        _ => text.to_string(),
    }
}

/// The tokens of a JSON-with-comments text, as byte ranges: each string
/// (quotes included) and each punctuation byte. Comments, whitespace and
/// the bytes of numbers and literals are left out.
fn json_tokens(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(bytes.len());
                tokens.push((start, i));
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < bytes.len() && !(bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/')) {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            b'{' | b'}' | b'[' | b']' | b':' | b',' => {
                tokens.push((i, i + 1));
                i += 1;
            }
            _ => i += 1,
        }
    }
    tokens
}

/// The package TypeScript resolves our content mapper from: its
/// `typescript.contentMapper` names the command to start. It carries
/// the name of the mapper it stands in for, which is how TypeScript
/// calls the mapper in its messages ("The content mapper '…' returned
/// …"): they read as svelte-check's do.
fn write_mapper_package(dir: &Path, mapper_exe: &Path) -> Result<(), CheckError> {
    let manifest = json!({
        "name": SVELTE_CONTENT_MAPPER,
        "version": "0.0.0",
        "private": true,
        "typescript": {
            "contentMapper": {
                "exec": [mapper_exe.to_string_lossy(), "--content-mapper"],
                // The options TypeScript passes on with each project.
                "compilerOptions": ["isolatedDeclarations"],
                "extensions": [".svelte"],
            }
        }
    });
    cache::write_if_changed(
        &dir.join("package.json"),
        &serde_json::to_string_pretty(&manifest)?,
    )?;
    Ok(())
}

/// The generated root config for `project`: `extends` it, re-emits the
/// options resolved from `${configDir}`, and — when the project names
/// svelte-check's content mapper — points that entry at ours.
fn generated_config(
    project: &Path,
    chain: &[svn_core::tsconfig::TsConfigFile],
    content_mappers: Option<Value>,
    mapper_package: &Path,
) -> Value {
    let mut config = Map::new();
    config.insert("extends".into(), json!(project.to_string_lossy()));
    let project_dir = project.parent().unwrap_or(Path::new(""));
    let mut options: Map<String, Value> = crate::overlay::config_dir_options(chain)
        .into_iter()
        .collect();
    // A path-shaped `types` entry resolves from the root config's folder
    // (`extends` doesn't rebase it), which for svelte-check is the
    // project's.
    if let Some((_, types)) =
        svn_core::tsconfig::winning_field(chain, |f| f.compiler_options.types.as_deref())
        && types
            .iter()
            .any(|t| t.starts_with('.') && !Path::new(t).is_absolute())
    {
        let types: Vec<String> = types
            .iter()
            .map(|t| {
                if t.starts_with('.') {
                    crate::overlay::normalize(&project_dir.join(t))
                        .to_string_lossy()
                        .into_owned()
                } else {
                    t.clone()
                }
            })
            .collect();
        options.entry("types").or_insert(json!(types));
    }
    if !options.is_empty() {
        config.insert("compilerOptions".into(), Value::Object(options));
    }
    // Project references are never inherited. Also preserve the original
    // root for input patterns containing TypeScript's configDir variable.
    if let Some(root) = chain.first()
        && !root.references.is_empty()
    {
        config.insert(
            "references".into(),
            Value::Array(
                root.references
                    .iter()
                    .map(|r| json!({"path": crate::overlay::normalize(&project_dir.join(&r.path))}))
                    .collect(),
            ),
        );
    }
    for (name, patterns) in [
        (
            "files",
            svn_core::tsconfig::winning_field(chain, |f| f.files.as_ref()),
        ),
        (
            "include",
            svn_core::tsconfig::winning_field(chain, |f| f.include.as_ref()),
        ),
        (
            "exclude",
            svn_core::tsconfig::winning_field(chain, |f| f.exclude.as_ref()),
        ),
    ] {
        if let Some((file, values)) = patterns
            && values.iter().any(|p| Path::new(p).is_absolute())
        {
            // load_chain has already expanded configDir against the entry.
            let base = file.path.parent().unwrap_or(project_dir);
            let paths: Vec<_> = values.iter().map(|p| base.join(p)).collect();
            config.insert(name.into(), json!(paths));
        }
    }
    // Without `files` or `include` anywhere, TypeScript takes every file
    // under the root config's folder (its wildcards skip `node_modules`
    // and the like on their own): the project's folder for svelte-check.
    if !chain.is_empty()
        && !chain
            .iter()
            .any(|f| f.files.is_some() || f.include.is_some())
    {
        config.insert(
            "include".into(),
            json!(crate::overlay::glob_specs(vec![
                project_dir.join("**/*").to_string_lossy().into_owned()
            ])),
        );
    }
    if let Some(Value::Array(entries)) = content_mappers {
        let entries = entries
            .into_iter()
            .map(|entry| match entry {
                Value::Object(mut fields)
                    if fields.get("package").and_then(Value::as_str)
                        == Some(SVELTE_CONTENT_MAPPER) =>
                {
                    fields.insert("package".into(), json!(mapper_package.to_string_lossy()));
                    Value::Object(fields)
                }
                other => other,
            })
            .collect();
        config.insert("contentMappers".into(), Value::Array(entries));
    }
    Value::Object(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_api_is_found_in_either_form_of_export() {
        let file = "./dist/api/async/api.js";
        let entry = |export: Value| {
            api_entry(&json!({ "exports": { "./async": export } })).map(str::to_owned)
        };
        assert_eq!(entry(json!(file)).as_deref(), Some(file));
        assert_eq!(entry(json!({ "default": file })).as_deref(), Some(file));
        assert_eq!(entry(json!({ "types": "./api.d.ts" })), None);
        assert_eq!(api_entry(&json!({ "exports": { ".": file } })), None);
    }

    #[test]
    fn compiler_options_are_added_without_moving_a_line() {
        let mut options = Map::new();
        options.insert("noEmit".into(), json!(true));
        let set = |text| with_compiler_options(text, &options).unwrap();
        assert_eq!(
            set(
                "{\n  // the \"compilerOptions\": {\n  \"compilerOptions\": {\n    \"paths\": { \"a\": [\"b\"] } // }\n  },\n  \"include\": []\n}"
            ),
            "{\n  // the \"compilerOptions\": {\n  \"compilerOptions\": {\n    \"paths\": { \"a\": [\"b\"] } // }\n  ,\"noEmit\":true},\n  \"include\": []\n}"
        );
        assert_eq!(
            set(r#"{"compilerOptions":{"strict":true,}}"#),
            r#"{"compilerOptions":{"strict":true,"noEmit":true}}"#
        );
        assert_eq!(
            set(r#"{"compilerOptions":{}}"#),
            r#"{"compilerOptions":{"noEmit":true}}"#
        );
        assert_eq!(
            set(r#"{"extends":"./a.json"}"#),
            r#"{"compilerOptions":{"noEmit":true},"extends":"./a.json"}"#
        );
        // Another section's field of the same name is not it.
        assert_eq!(
            set(r#"{"x":{"compilerOptions":{}}}"#),
            r#"{"compilerOptions":{"noEmit":true},"x":{"compilerOptions":{}}}"#
        );
    }

    #[test]
    fn only_svelte_checks_mapper_is_replaced() {
        let mappers = json!([
            { "package": SVELTE_CONTENT_MAPPER, "include": ["src/**"] },
            { "package": "other-mapper" }
        ]);
        let config = generated_config(
            Path::new("/p/tsconfig.json"),
            &[],
            Some(mappers),
            Path::new("/cache/content-mapper"),
        );
        assert_eq!(
            config,
            json!({
                "extends": "/p/tsconfig.json",
                "contentMappers": [
                    { "package": "/cache/content-mapper", "include": ["src/**"] },
                    { "package": "other-mapper" }
                ]
            })
        );
    }

    #[test]
    fn no_content_mappers_stays_without() {
        let config = generated_config(
            Path::new("/p/tsconfig.json"),
            &[],
            None,
            Path::new("/cache/content-mapper"),
        );
        assert_eq!(config, json!({ "extends": "/p/tsconfig.json" }));
    }

    #[test]
    fn copy_names_our_mapper_in_place() {
        let text = "{\n  // \"package\": \"@sveltejs/ts-content-mapper\"\n  \"contentMappers\": [{ \"package\": \"@sveltejs/ts-content-mapper\" }, { \"package\": \"other\" }],\n  \"include\": [\"src/**/*\"]\n}\n";
        let copy = config_copy(text, true, None, Path::new("/cache/content-mapper"));
        assert_eq!(
            copy,
            "{\n  // \"package\": \"@sveltejs/ts-content-mapper\"\n  \"contentMappers\": [{ \"package\": \"/cache/content-mapper\" }, { \"package\": \"other\" }],\n  \"include\": [\"src/**/*\"]\n}\n"
        );
    }

    #[test]
    fn copy_declares_inherited_mappers_without_moving_lines() {
        let mappers = json!([{ "package": SVELTE_CONTENT_MAPPER }]);
        let copy = config_copy(
            "/* base */ {\n  \"extends\": \"./base.json\"\n}\n",
            false,
            Some(&mappers),
            Path::new("/m"),
        );
        assert_eq!(
            copy,
            "/* base */ {\"contentMappers\":[{\"package\":\"/m\"}],\n  \"extends\": \"./base.json\"\n}\n"
        );
    }

    #[test]
    fn copy_changes_only_direct_mapper_entries() {
        let text = r#"{
            "plugin":{"package":"@sveltejs/ts-content-mapper"},
            "contentMappers":[{"package":"@sveltejs\/ts-content-mapper",
                "options":{"package":"@sveltejs/ts-content-mapper"}}],
            "other":[{"package":"@sveltejs/ts-content-mapper"}]
        }"#;
        let copy = config_copy(text, true, None, Path::new("/ours"));
        assert_eq!(copy, text.replace(r"@sveltejs\/ts-content-mapper", "/ours"));
    }

    #[test]
    fn blanking_an_ambient_module_preserves_the_package_store() {
        let tmp = tempfile::tempdir().unwrap();
        let store = tmp.path().join("store");
        let installed = tmp.path().join("index.d.ts");
        let text =
            "declare module '*.svelte' {\n export default any;\n}\ndeclare module 'other' {}";
        std::fs::write(&store, text).unwrap();
        std::fs::hard_link(&store, &installed).unwrap();
        let patch =
            || remove_svelte_ambient_declarations(std::iter::once(installed.clone())).unwrap();
        assert_eq!(patch().len(), 1);
        assert!(patch().is_empty());
        assert_eq!(std::fs::read_to_string(store).unwrap(), text);
        let result = std::fs::read_to_string(installed).unwrap();
        assert_eq!(result.len(), text.len());
        assert_eq!(result.trim(), "declare module 'other' {}");
    }

    #[test]
    fn copy_without_svelte_mapper_is_verbatim() {
        let text = "{ \"compilerOptions\": {} }";
        assert_eq!(config_copy(text, false, None, Path::new("/m")), text);
    }
}
