//! The TypeScript 7 mode's compiler run: TypeScript 7.1+ reads `.svelte`
//! files itself, through the content mapper the project's tsconfig
//! names in `contentMappers`, and we are that mapper.
//!
//! svelte-check opens the tsconfig and every tsconfig it references,
//! transitively, and checks each project with its own options. Each
//! project here gets a generated tsconfig in our cache that `extends`
//! the project's and changes one thing: the `@sveltejs/ts-content-mapper`
//! entry of `contentMappers` points at a package of ours whose command
//! is this binary's `--content-mapper` mode. Everything else — files,
//! options, other mappers — is the project's own. Options whose value
//! the project wrote with `${configDir}` are re-emitted resolved, since
//! the compiler resolves the placeholder against the root config it is
//! handed.
//!
//! The compiler runs as `tsc -p <generated> --runExternalCode --noEmit
//! --listFiles` (svelte-check uses the TypeScript 7 API, which neither
//! emits nor needs the flag spelt out).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::cache::{self, CacheLayout};
use crate::discovery::TsgoBinary;
use crate::runner::{self, RunOutput};
use crate::types::CheckError;

/// svelte2tsx's `svelte-native-jsx.d.ts`, verbatim.
const SVELTE_NATIVE_JSX: &str = include_str!("svelte_native_jsx.d.ts");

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

    let mut projects = vec![inputs.tsconfig.to_path_buf()];
    projects.extend(
        svn_core::tsconfig::flatten_references_from_chain(inputs.tsconfig)
            .into_iter()
            .map(|reference| reference.config_path)
            .filter(|path| path != inputs.tsconfig),
    );

    let mut runs = Vec::with_capacity(projects.len());
    for (index, project) in projects.into_iter().enumerate() {
        let chain = svn_core::tsconfig::load_chain(&project).unwrap_or_default();
        let mappers = svn_core::tsconfig::winning_field(&chain, |f| f.content_mappers.as_ref())
            .map(|(_, value)| value.clone());
        let has_content_mappers = mappers
            .as_ref()
            .and_then(Value::as_array)
            .is_some_and(|list| !list.is_empty());
        // Beside the project, so what TypeScript looks up from the root
        // config's folder (`node_modules/@types`, the packages a `types`
        // entry names) is what it finds from the project's own.
        let project_dir = project.parent().unwrap_or(inputs.workspace);
        let generated_dir = cache::CacheLayout::for_workspace(project_dir)
            .root
            .join("ts7");
        std::fs::create_dir_all(&generated_dir)?;
        let generated = generated_dir.join(format!("tsconfig.{index}.json"));
        let config = generated_config(&project, &chain, mappers, &mapper_package);
        cache::write_if_changed(&generated, &serde_json::to_string_pretty(&config)?)?;

        let output = runner::run_with(
            inputs.compiler,
            &generated,
            inputs.workspace,
            false,
            inputs.include_suggestions,
            &[
                OsString::from("--runExternalCode"),
                OsString::from("--noEmit"),
            ],
            &[(inputs.shims_env, shims_value.clone())]
                .into_iter()
                .chain(inputs.mapper_env.iter().cloned())
                .collect::<Vec<_>>(),
        )?;
        runs.push(ProjectRun {
            tsconfig: project,
            has_content_mappers,
            output,
        });
    }
    Ok(Ts7Output {
        projects: runs,
        shims,
    })
}

/// The package TypeScript resolves our content mapper from: its
/// `typescript.contentMapper` names the command to start.
fn write_mapper_package(dir: &Path, mapper_exe: &Path) -> Result<(), CheckError> {
    let manifest = json!({
        "name": "svelte-check-native-content-mapper",
        "version": "0.0.0",
        "private": true,
        "typescript": {
            "contentMapper": {
                "exec": [mapper_exe.to_string_lossy(), "--content-mapper"],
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
            json!([project_dir.join("**/*").to_string_lossy()]),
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
}
