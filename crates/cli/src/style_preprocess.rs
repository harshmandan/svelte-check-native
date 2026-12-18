//! The CSS the compiler reads when the project preprocesses styles.
//!
//! With a `preprocess` in the Svelte config, the language server runs it
//! over each component before compiling, and maps every position the
//! compiler reports back through the preprocessing's source map. The
//! preprocessors are JavaScript (`vitePreprocess`, `svelte-preprocess`,
//! PostCSS and its plugins, Sass), so the only way to know the CSS the
//! compiler reads is to run them: on Node, as svelte-check does. The
//! config is found as the language server finds it (a `vite.config` with
//! the Svelte plugin's options, else a `svelte.config`), from the
//! component's directory, or in TypeScript 7 mode its project's.
//!
//! Only the style preprocessors run; scripts and markup are modelled as
//! before. A component's answer is kept on disk, keyed by its text and
//! by every config file the search for its config can reach, the files
//! beside them that configure the tools, and the nearest lockfile, so a
//! run after the first starts Node only for what changed.
//!
//! The lint pass reads plain `<style>` blocks as written to begin with
//! (what most preprocessors leave them as), and skips a `<style lang>`.
//! Once the answers are in, a component whose CSS differs from that
//! guess is linted again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::NativeFileDiagnostics;
use crate::fallback_transpile::Preprocessed;
use svn_svelte_compiler::{ConfigFacts, StylePreprocess};

/// Bumped when what is cached changes shape or meaning.
const CACHE_VERSION: &str = "styles-9";

/// One component: its config's facts are wanted, and, when `styles` is
/// set, what the style preprocessors make of it.
pub(crate) struct Item {
    /// Where the caller keeps its result.
    pub idx: usize,
    pub path: PathBuf,
    pub source: Arc<str>,
    /// Where its config is looked up from.
    pub config_directory: PathBuf,
}

impl Item {
    /// Only a component with a `<style>` has styles to preprocess.
    fn has_style(&self) -> bool {
        self.source.contains("<style")
    }
}

/// What the language server works with for one component.
#[derive(Debug, Clone)]
pub(crate) struct Answer {
    pub idx: usize,
    /// The config's facts: `None` when Node could not be asked.
    pub facts: Option<ConfigFacts>,
    pub preprocess: StylePreprocess,
}

/// A cached answer and the files it was worked out from, with their
/// hashes then.
#[derive(Serialize, Deserialize)]
struct Cached<T> {
    value: T,
    files: Vec<(PathBuf, String)>,
}

/// Hashes of the files cached answers are checked against, each file
/// read once per run.
#[derive(Default)]
struct FileHashes(std::sync::Mutex<HashMap<PathBuf, Option<String>>>);

impl FileHashes {
    /// The file's hash, or `absent` when it does not exist: a file a
    /// config looked for and did not find (`.env.local`, say) changes
    /// the answer once it is created. `None` only when it can't be read.
    fn of(&self, path: &Path) -> Option<String> {
        if let Some(found) = self.0.lock().ok()?.get(path) {
            return found.clone();
        }
        let hash = match std::fs::read(path) {
            Ok(bytes) => Some(blake3::hash(&bytes).to_hex().to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some("absent".to_string()),
            Err(_) => None,
        };
        self.0.lock().ok()?.insert(path.to_path_buf(), hash.clone());
        hash
    }

    /// The cached value, when every file it was worked out from is as it
    /// was.
    fn read<T: serde::de::DeserializeOwned>(&self, file: &Path) -> Option<T> {
        let bytes = std::fs::read(file).ok()?;
        let cached: Cached<T> = serde_json::from_slice(&bytes).ok()?;
        cached
            .files
            .iter()
            .all(|(path, hash)| self.of(path).as_deref() == Some(hash.as_str()))
            .then_some(cached.value)
    }

    /// Keep `value`, unless the files it depends on are unknown.
    fn write<T: Serialize>(&self, file: &Path, value: &T, files: Option<&[PathBuf]>) {
        let Some(files) = files else { return };
        let Some(files) = files
            .iter()
            .map(|path| Some((path.clone(), self.of(path)?)))
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        if let Ok(json) = serde_json::to_vec(&Cached { value, files }) {
            let _ = std::fs::write(file, json);
        }
    }
}

/// Whether Node has anything to say for components whose config is
/// looked up from `directory`: there is a config to load, or
/// svelte-preprocess for the fallback. Otherwise the language server
/// works with a fallback that neither preprocesses styles nor counts as
/// configured.
fn node_needed(directory: &Path, explicit: Option<(&Path, &Path)>, probes: &Probes) -> bool {
    if explicit.is_some_and(|(_, root)| directory.starts_with(root)) {
        return true;
    }
    directory.ancestors().any(|dir| {
        CONFIGS.iter().any(|name| probes.is_file(&dir.join(name)))
            || probes.is_file(&dir.join("node_modules/svelte-preprocess/package.json"))
    })
}

/// Whether a path is a file, asked of the disk once per run: every
/// component's directory shares most of its ancestors with the others,
/// and each ancestor is probed for every config name.
#[derive(Default)]
struct Probes(std::cell::RefCell<HashMap<PathBuf, bool>>);

impl Probes {
    fn is_file(&self, path: &Path) -> bool {
        if let Some(&known) = self.0.borrow().get(path) {
            return known;
        }
        let found = path.is_file();
        self.0.borrow_mut().insert(path.to_path_buf(), found);
        found
    }
}

/// What decides each directory's answers, the cache, and the facts
/// known so far in this run.
struct Lookup<'a> {
    cache_dir: PathBuf,
    hashes: FileHashes,
    probes: Probes,
    explicit: Option<(&'a Path, &'a Path)>,
    /// `None` where Node has nothing to say.
    environments: std::cell::RefCell<HashMap<PathBuf, Option<blake3::Hash>>>,
    /// The config's facts are the same for every directory with the
    /// same environment (the same config files above it), so they are
    /// kept, and asked of Node, once per environment.
    facts: std::cell::RefCell<HashMap<blake3::Hash, Option<ConfigFacts>>>,
}

/// What a list of items has from the cache and still needs from Node.
#[derive(Default)]
struct Plan {
    environments: Vec<Option<blake3::Hash>>,
    outcomes: HashMap<usize, StylePreprocess>,
    /// An environment and a directory to ask its facts from.
    facts_missing: Vec<(blake3::Hash, PathBuf)>,
    /// The position of an item whose styles Node has to preprocess.
    outcomes_missing: Vec<(usize, blake3::Hash)>,
}

impl Plan {
    fn needs_node(&self) -> bool {
        !self.facts_missing.is_empty() || !self.outcomes_missing.is_empty()
    }
}

impl Lookup<'_> {
    fn key(&self, parts: &[&[u8]]) -> PathBuf {
        let mut key = blake3::Hasher::new();
        key.update(CACHE_VERSION.as_bytes());
        for part in parts {
            key.update(part);
            key.update(&[0]);
        }
        self.cache_dir
            .join(format!("{}.json", key.finalize().to_hex()))
    }

    fn style_key(&self, item: &Item, env: &blake3::Hash) -> PathBuf {
        self.key(&[
            b"style",
            env.as_bytes(),
            item.path.to_string_lossy().as_bytes(),
            item.source.as_bytes(),
        ])
    }

    fn environment(&self, directory: &Path) -> Option<blake3::Hash> {
        if let Some(known) = self.environments.borrow().get(directory) {
            return *known;
        }
        let environment = node_needed(directory, self.explicit, &self.probes)
            .then(|| environment_hash(directory, self.explicit, &self.hashes, &self.probes));
        self.environments
            .borrow_mut()
            .insert(directory.to_path_buf(), environment);
        environment
    }

    /// `asked` are the facts Node is being asked for already.
    fn plan(&self, items: &[Item], asked: &[(blake3::Hash, PathBuf)]) -> Plan {
        let mut plan = Plan::default();
        for (at, item) in items.iter().enumerate() {
            let env = self.environment(&item.config_directory);
            plan.environments.push(env);
            let Some(env) = env else {
                plan.outcomes.insert(item.idx, StylePreprocess::Unchanged);
                continue;
            };
            let known = self.facts.borrow().contains_key(&env);
            if !known
                && !plan
                    .facts_missing
                    .iter()
                    .chain(asked)
                    .any(|(missing, _)| *missing == env)
            {
                match self
                    .hashes
                    .read::<ConfigFacts>(&self.key(&[b"config", env.as_bytes()]))
                {
                    Some(found) => {
                        self.facts.borrow_mut().insert(env, Some(found));
                    }
                    None => plan
                        .facts_missing
                        .push((env, item.config_directory.clone())),
                }
            }
            // Nothing to preprocess, or, as the config's facts say,
            // nothing that would: Node has no say, and loading the
            // config to hear it would hold up the type check.
            let no_preprocessor =
                matches!(self.facts.borrow().get(&env), Some(Some(found)) if !found.styles);
            if !item.has_style() || no_preprocessor {
                plan.outcomes.insert(item.idx, StylePreprocess::Unchanged);
                continue;
            }
            match self
                .hashes
                .read::<StylePreprocess>(&self.style_key(item, &env))
            {
                Some(found) => {
                    plan.outcomes.insert(item.idx, found);
                }
                None => plan.outcomes_missing.push((at, env)),
            }
        }
        plan
    }

    /// What Node is asked for a plan.
    fn request<'i>(
        items: &'i [Item],
        plan: &'i Plan,
    ) -> (Vec<&'i Path>, Vec<svn_svelte_compiler::StyleInput<'i>>) {
        let directories = plan
            .facts_missing
            .iter()
            .map(|(_, dir)| dir.as_path())
            .collect();
        let inputs = plan
            .outcomes_missing
            .iter()
            .map(|(at, _)| svn_svelte_compiler::StyleInput {
                file: &items[*at].path,
                source: &items[*at].source,
                config_directory: &items[*at].config_directory,
            })
            .collect();
        (directories, inputs)
    }

    /// Take in Node's answers for what a plan was missing (`None` when
    /// it could not be asked), and keep them for the next run.
    fn keep(
        &self,
        items: &[Item],
        plan: &mut Plan,
        reply: Option<(Vec<ConfigFacts>, Vec<svn_svelte_compiler::StyleOutcome>)>,
    ) {
        let Some((facts, styles)) = reply else {
            for (env, _) in &plan.facts_missing {
                self.facts.borrow_mut().insert(*env, None);
            }
            for (at, _) in &plan.outcomes_missing {
                plan.outcomes
                    .insert(items[*at].idx, StylePreprocess::NotRun);
            }
            return;
        };
        let _ = std::fs::create_dir_all(&self.cache_dir);
        for ((env, _), found) in plan.facts_missing.iter().zip(facts) {
            let file = self.key(&[b"config", env.as_bytes()]);
            self.hashes.write(&file, &found, found.files.as_deref());
            self.facts.borrow_mut().insert(*env, Some(found));
        }
        for ((at, env), found) in plan.outcomes_missing.iter().zip(styles) {
            let item = &items[*at];
            // A preprocessor that threw may not have said what it
            // read, so its error is asked for again next time.
            if !matches!(
                found.preprocess,
                StylePreprocess::NotRun | StylePreprocess::Threw(_)
            ) {
                self.hashes.write(
                    &self.style_key(item, env),
                    &found.preprocess,
                    found.files.as_deref(),
                );
            }
            plan.outcomes.insert(item.idx, found.preprocess);
        }
    }

    fn answers(&self, items: &[Item], plan: &Plan) -> Vec<Answer> {
        items
            .iter()
            .zip(&plan.environments)
            .map(|(item, env)| Answer {
                idx: item.idx,
                facts: match env {
                    Some(env) => self.facts.borrow().get(env).cloned().flatten(),
                    None => Some(ConfigFacts {
                        configured: false,
                        styles: false,
                        config: None,
                        custom_element_files: Vec::new(),
                        error: None,
                        files: None,
                    }),
                },
                preprocess: plan
                    .outcomes
                    .get(&item.idx)
                    .cloned()
                    .unwrap_or(StylePreprocess::NotRun),
            })
            .collect()
    }
}

/// Names further items once the first ones' config facts are known.
pub(crate) type Later<'a> = &'a mut dyn FnMut(&[Answer]) -> Vec<Item>;

/// The config facts and style preprocessing of each item, from the cache
/// or from Node (`explicit` is `--config` with the directory it applies
/// below), with every path the answers were worked out from.
///
/// With `later`, the caller is shown the answers for `items` as soon as
/// their configs are loaded and names more items, answered after those
/// of `items`. The same Node process answers both, so a caller that
/// needs the configs before it knows its components (it type-checks in
/// between) loads them once.
pub(crate) fn answers_and_inputs(
    workspace: &Path,
    explicit: Option<(&Path, &Path)>,
    items: Vec<Item>,
    configs_loaded: Option<std::sync::mpsc::Sender<()>>,
    later: Option<Later<'_>>,
) -> (Vec<Answer>, Vec<PathBuf>) {
    let lookup = Lookup {
        cache_dir: svn_typecheck::cache::CacheLayout::for_workspace(workspace)
            .root
            .join("styles"),
        hashes: FileHashes::default(),
        probes: Probes::default(),
        explicit,
        environments: Default::default(),
        facts: Default::default(),
    };
    let ask_node = |items: &[Item], plan: &mut Plan| {
        if plan.needs_node() {
            let (directories, inputs) = Lookup::request(items, plan);
            let reply = svn_svelte_compiler::preprocess_styles(
                workspace,
                explicit,
                &directories,
                &inputs,
                None,
                None,
            );
            lookup.keep(items, plan, reply);
        }
    };
    let mut first = lookup.plan(&items, &[]);
    let mut answers;
    match later {
        None => {
            if first.needs_node() {
                let (directories, inputs) = Lookup::request(&items, &first);
                let reply = svn_svelte_compiler::preprocess_styles(
                    workspace,
                    explicit,
                    &directories,
                    &inputs,
                    configs_loaded,
                    None,
                );
                lookup.keep(&items, &mut first, reply);
            } else {
                // Everything is cached: Node, and so the configs' code,
                // never runs.
                drop(configs_loaded);
            }
            answers = lookup.answers(&items, &first);
        }
        Some(later) if !first.needs_node() => {
            drop(configs_loaded);
            answers = lookup.answers(&items, &first);
            let later_items = later(&answers);
            let mut second = lookup.plan(&later_items, &[]);
            ask_node(&later_items, &mut second);
            answers.extend(lookup.answers(&later_items, &second));
        }
        Some(later) => {
            let mut second: Option<(Vec<Item>, Plan)> = None;
            let reply = {
                let (directories, inputs) = Lookup::request(&items, &first);
                let mut more = |early: Vec<ConfigFacts>| {
                    // Known for the rest of the run; kept on disk once
                    // Node says which files they depend on.
                    for ((env, _), found) in first.facts_missing.iter().zip(early) {
                        lookup.facts.borrow_mut().insert(*env, Some(found));
                    }
                    let later_items = later(&lookup.answers(&items, &first));
                    let plan = lookup.plan(&later_items, &first.facts_missing);
                    let wanted = svn_svelte_compiler::MoreStyleInputs {
                        directories: plan
                            .facts_missing
                            .iter()
                            .map(|(_, dir)| dir.clone())
                            .collect(),
                        components: plan
                            .outcomes_missing
                            .iter()
                            .map(|(at, _)| svn_svelte_compiler::LaterStyleInput {
                                file: later_items[*at].path.clone(),
                                source: later_items[*at].source.clone(),
                                config_directory: later_items[*at].config_directory.clone(),
                            })
                            .collect(),
                    };
                    second = Some((later_items, plan));
                    wanted
                };
                svn_svelte_compiler::preprocess_styles(
                    workspace,
                    explicit,
                    &directories,
                    &inputs,
                    configs_loaded,
                    Some(&mut more),
                )
            };
            match second {
                Some((later_items, mut plan)) => {
                    // Node answers the first request's then the second's.
                    let (first_reply, second_reply) = match reply {
                        Some((mut facts, mut styles)) => {
                            let later_facts =
                                facts.split_off(first.facts_missing.len().min(facts.len()));
                            let later_styles =
                                styles.split_off(first.outcomes_missing.len().min(styles.len()));
                            (Some((facts, styles)), Some((later_facts, later_styles)))
                        }
                        None => (None, None),
                    };
                    lookup.keep(&items, &mut first, first_reply);
                    lookup.keep(&later_items, &mut plan, second_reply);
                    answers = lookup.answers(&items, &first);
                    answers.extend(lookup.answers(&later_items, &plan));
                }
                // Node never got as far as the configs.
                None => {
                    lookup.keep(&items, &mut first, None);
                    answers = lookup.answers(&items, &first);
                    let later_items = later(&answers);
                    let mut plan = lookup.plan(&later_items, &[]);
                    lookup.keep(&later_items, &mut plan, None);
                    answers.extend(lookup.answers(&later_items, &plan));
                }
            }
        }
    }
    let mut inputs: Vec<PathBuf> = lookup.probes.0.into_inner().into_keys().collect();
    if let Ok(hashed) = lookup.hashes.0.into_inner() {
        inputs.extend(hashed.into_keys());
    }
    inputs.sort();
    inputs.dedup();
    (answers, inputs)
}

/// [`answers_and_inputs`] on a thread of its own for a caller that
/// type-checks between the two requests: the first items' answers, then
/// [`TwoRequests::finish`] with the later items.
pub(crate) struct TwoRequests {
    /// The answers for the first items.
    pub early: Vec<Answer>,
    later: std::sync::mpsc::Sender<Vec<Item>>,
    handle: Option<std::thread::JoinHandle<(Vec<Answer>, Vec<PathBuf>)>>,
}

impl TwoRequests {
    /// The answers for `items`, and every path all the answers were
    /// worked out from.
    pub(crate) fn finish(mut self, items: Vec<Item>) -> (Vec<Answer>, Vec<PathBuf>) {
        let first = self.early.len();
        let _ = self.later.send(items);
        let (mut answers, inputs) = self
            .handle
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        (answers.split_off(first.min(answers.len())), inputs)
    }
}

impl Drop for TwoRequests {
    /// A run that ends early names no further items and waits for Node,
    /// which it would otherwise leave running.
    fn drop(&mut self) {
        let _ = self.later.send(Vec::new());
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// [`TwoRequests`] before the first items' answers are in: Node is
/// still loading the configs.
pub(crate) struct Loading {
    early: std::sync::mpsc::Receiver<Vec<Answer>>,
    rest: Option<(std::sync::mpsc::Sender<Vec<Item>>, Option<Worker>)>,
}

/// The thread talking to Node: every answer, and the paths they were
/// worked out from.
type Worker = std::thread::JoinHandle<(Vec<Answer>, Vec<PathBuf>)>;

impl Loading {
    /// Wait for the first items' answers. Every config has loaded by
    /// then.
    pub(crate) fn wait(mut self) -> TwoRequests {
        // Nothing arrives when the thread could not start or stopped.
        let early = self.early.recv().unwrap_or_default();
        let (later, handle) = match self.rest.take() {
            Some(rest) => rest,
            None => (std::sync::mpsc::channel().0, None),
        };
        TwoRequests {
            early,
            later,
            handle,
        }
    }
}

impl Drop for Loading {
    /// As [`TwoRequests`]' own: a run that ends early waits for Node.
    fn drop(&mut self) {
        if let Some((later, handle)) = self.rest.take() {
            let _ = later.send(Vec::new());
            if let Some(handle) = handle {
                let _ = handle.join();
            }
        }
    }
}

/// Start on `items`. [`Loading::wait`] returns once their config facts
/// are known.
pub(crate) fn start_two_requests(
    workspace: &Path,
    explicit: Option<(PathBuf, PathBuf)>,
    items: Vec<Item>,
) -> Loading {
    let workspace = workspace.to_path_buf();
    let (early_sender, early) = std::sync::mpsc::channel::<Vec<Answer>>();
    let (later, later_items) = std::sync::mpsc::channel::<Vec<Item>>();
    let handle = std::thread::Builder::new()
        .name("svn-style-preprocess".into())
        .spawn(move || {
            let explicit = explicit
                .as_ref()
                .map(|(config, root)| (config.as_path(), root.as_path()));
            let mut ask = |answers: &[Answer]| {
                let _ = early_sender.send(answers.to_vec());
                later_items.recv().unwrap_or_default()
            };
            answers_and_inputs(&workspace, explicit, items, None, Some(&mut ask))
        })
        .ok();
    Loading {
        early,
        rest: Some((later, handle)),
    }
}

/// The config files the language server's search looks for in a
/// directory.
const CONFIGS: &[&str] = &[
    "vite.config.js",
    "vite.config.mjs",
    "vite.config.ts",
    "vite.config.cjs",
    "vite.config.mts",
    "vite.config.cts",
    "svelte.config.js",
    "svelte.config.cjs",
    "svelte.config.mjs",
    "svelte.config.ts",
    "svelte.config.mts",
];

/// What, besides the component, decides what the preprocessors make of
/// it: each config file the search from `directory` can reach (the
/// search goes on above a `vite.config` without the Svelte plugin), the
/// files beside them that configure the tools they run, and the
/// lockfile nearest to them (the tools' versions).
fn environment_hash(
    directory: &Path,
    explicit: Option<(&Path, &Path)>,
    hashes: &FileHashes,
    probes: &Probes,
) -> blake3::Hash {
    const BESIDE: &[&str] = &[
        "package.json",
        "postcss.config.js",
        "postcss.config.cjs",
        "postcss.config.mjs",
        "postcss.config.ts",
        "postcss.config.cts",
        "postcss.config.mts",
        ".postcssrc",
        ".postcssrc.json",
        ".postcssrc.js",
        ".postcssrc.cjs",
        ".postcssrc.mjs",
        ".postcssrc.yaml",
        ".postcssrc.yml",
        "tailwind.config.js",
        "tailwind.config.cjs",
        "tailwind.config.mjs",
        "tailwind.config.ts",
    ];
    const LOCKFILES: &[&str] = &[
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
    ];
    let mut hasher = blake3::Hasher::new();
    // Each file read once per run, however many directories reach it.
    let mut add = |path: &Path| {
        hasher.update(path.to_string_lossy().as_bytes());
        hasher.update(&[0]);
        if let Some(hash) = hashes.of(path) {
            hasher.update(hash.as_bytes());
        }
        hasher.update(&[0]);
    };
    let beside = |dir: &Path, add: &mut dyn FnMut(&Path)| {
        for name in BESIDE {
            let path = dir.join(name);
            if probes.is_file(&path) {
                add(&path);
            }
        }
    };
    if let Some((config, root)) = explicit
        && directory.starts_with(root)
    {
        add(config);
        if let Some(dir) = config.parent() {
            beside(dir, &mut add);
        }
    }
    let mut lockfile_found = false;
    for dir in directory.ancestors() {
        let mut has_config = false;
        for name in CONFIGS {
            let path = dir.join(name);
            if probes.is_file(&path) {
                add(&path);
                has_config = true;
            }
        }
        if has_config {
            beside(dir, &mut add);
        }
        if !lockfile_found
            && let Some(path) = LOCKFILES
                .iter()
                .map(|name| dir.join(name))
                .find(|path| probes.is_file(path))
        {
            add(&path);
            lockfile_found = true;
        }
    }
    hasher.finalize()
}

/// What a component was linted from, kept so a later pass (the
/// bidirectional-text one) can lint it again the same way.
#[derive(Default)]
pub(crate) struct LintedFrom {
    /// The text its preprocessing hands the compiler.
    pub pre: Option<Preprocessed>,
    /// Its `<style lang>` is the CSS the compiler reads.
    pub styles_as_written: bool,
    /// Node's answer to whether the config sets a `preprocess`, where the
    /// static reading of the config differs.
    pub preprocess_configured: Option<bool>,
}

/// Lint again each component the answers change: its CSS reads
/// differently from how the first pass read it, Node finds the config
/// sets a `preprocess` where the static reading did not (or the other
/// way round), a preprocessor threw, or (with `config_errors`) the
/// config failed to load. `statically_configured` is the static
/// reading. Returns the new results, by item index, with what each was
/// linted from.
pub(crate) fn relint<L>(
    answers: Vec<Answer>,
    source_of: impl Fn(usize) -> (PathBuf, Arc<str>) + Sync,
    statically_configured: impl Fn(&Path) -> bool + Sync,
    config_errors: bool,
    lint: L,
) -> Vec<(usize, NativeFileDiagnostics, LintedFrom)>
where
    L: Fn(usize, &Path, &str, &LintedFrom) -> Option<NativeFileDiagnostics> + Sync,
{
    let only = |path: &Path, diag| NativeFileDiagnostics {
        path: path.to_path_buf(),
        diags: vec![diag],
        broken: false,
        warnings: Vec::new(),
        needs_real_transpile: false,
        bidi: svn_lint::BidiTrace::Untouched,
        unread: false,
    };
    answers
        .into_par_iter()
        .filter_map(|answer| {
            let idx = answer.idx;
            let (path, source) = source_of(idx);
            // svelte-check reports the config's error in place of
            // everything the compile would say.
            if config_errors
                && let Some(message) = answer.facts.as_ref().and_then(|f| f.error.as_deref())
            {
                return Some((
                    idx,
                    only(&path, crate::ts7_check::config_load_error(&path, message)),
                    LintedFrom::default(),
                ));
            }
            let preprocess_configured = answer
                .facts
                .as_ref()
                .map(|f| f.configured)
                .filter(|&configured| configured != statically_configured(&path));
            let relint = |from: LintedFrom| {
                let result = lint(idx, &path, &source, &from)?;
                Some((idx, result, from))
            };
            match answer.preprocess {
                StylePreprocess::Changed { code, mappings } => relint(LintedFrom {
                    pre: Some(Preprocessed::from_styles(code, &mappings)?),
                    styles_as_written: false,
                    preprocess_configured,
                }),
                // The preprocessors leave the component as it is: a
                // `<style lang>` the first pass skipped is the CSS the
                // compiler reads.
                StylePreprocess::Unchanged
                    if has_style_lang(&source) || preprocess_configured.is_some() =>
                {
                    relint(LintedFrom {
                        pre: None,
                        styles_as_written: true,
                        preprocess_configured,
                    })
                }
                // svelte-check never compiles the component: the error
                // is all it reports of it.
                StylePreprocess::Threw(error) => Some((
                    idx,
                    only(&path, error_diagnostic(&path, &source, &error)),
                    LintedFrom::default(),
                )),
                StylePreprocess::NotRun if preprocess_configured.is_some() => relint(LintedFrom {
                    pre: None,
                    styles_as_written: false,
                    preprocess_configured,
                }),
                StylePreprocess::Unchanged | StylePreprocess::NotRun => None,
            }
        })
        .collect()
}

/// The preprocessing running beside the type check (default mode).
pub(crate) struct Running {
    handle: Option<std::thread::JoinHandle<(Vec<Answer>, Vec<PathBuf>)>>,
    /// Disconnected once Node has loaded every config, or won't.
    configs_loaded: std::sync::mpsc::Receiver<()>,
}

impl Running {
    /// Wait until no config is still loading. Loading one runs the
    /// project's code (a Vite config's plugins), which may write files
    /// the program imports; the compiler must not read them half-written.
    /// svelte-check loads the config before it type-checks.
    pub(crate) fn wait_for_configs(&self) {
        // Nothing is ever sent: this returns when the sender is dropped.
        let _ = self.configs_loaded.recv();
    }

    /// The answers and the paths they were worked out from (see
    /// [`answers_and_inputs`]), once the thread is done.
    pub(crate) fn join(mut self) -> (Vec<Answer>, Vec<PathBuf>) {
        self.handle
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default()
    }
}

impl Drop for Running {
    /// A run that ends early still waits for Node, which it would
    /// otherwise leave running.
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Start [`answers`] on a thread of its own.
pub(crate) fn start(
    workspace: &Path,
    explicit: Option<(PathBuf, PathBuf)>,
    items: Vec<Item>,
) -> Option<Running> {
    if items.is_empty() {
        return None;
    }
    let workspace = workspace.to_path_buf();
    let (loaded, configs_loaded) = std::sync::mpsc::channel();
    let handle = std::thread::Builder::new()
        .name("svn-style-preprocess".into())
        .spawn(move || {
            let explicit = explicit
                .as_ref()
                .map(|(config, root)| (config.as_path(), root.as_path()));
            answers_and_inputs(&workspace, explicit, items, Some(loaded), None)
        })
        .ok()?;
    Some(Running {
        handle: Some(handle),
        configs_loaded,
    })
}

/// The top-level `<style>` names a language other than CSS.
fn has_style_lang(source: &str) -> bool {
    let (doc, _) = svn_parser::parse_sections(source);
    doc.style.as_ref().is_some_and(|style| {
        svn_parser::document::language_attribute(&style.attrs)
            .map(|l| l.strip_prefix("text/").unwrap_or(l))
            .is_some_and(|l| !l.is_empty() && l != "css")
    })
}

/// The language server's diagnostic for an error a style preprocessor
/// threw (`getStyleErrorDiagnostics`, or `getOtherErrorDiagnostics`
/// when it finds no style tag).
fn error_diagnostic(
    path: &Path,
    source: &str,
    error: &svn_svelte_compiler::StyleError,
) -> svn_typecheck::CheckDiagnostic {
    const SCSS_NODE_RUNTIME_HINT: &str = "If you use SCSS, it may be necessary to add the path to your NODE runtime to the setting `svelte.language-server.runtime`, or use `sass` instead of `node-sass`. ";
    let missing_tool = |message: &str, what: &str, hint: &str| {
        format!(
            "{message}\n\nThe file cannot be parsed because {what} requires a preprocessor that \
             doesn't seem to be setup or failed during setup. Did you setup a `svelte.config.js` \
             or `vite.config.js`? {hint}\n\nSee \
             https://github.com/sveltejs/language-tools/tree/master/docs#using-with-preprocessors \
             for more info."
        )
    };
    let message = error.message.as_deref().unwrap_or("");
    let last_part = |p: &str| {
        p.replace('\\', "/")
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_string()
    };
    let (doc, errors) = svn_parser::parse_sections(source);
    let style_start = doc
        .style
        .as_ref()
        .map(|s| s.content_range.start)
        .or_else(|| {
            errors.iter().find_map(|e| match e {
                svn_parser::ParseError::UnterminatedTag {
                    tag_name: "style",
                    range,
                } => Some(range.end),
                _ => None,
            })
        })
        .or_else(|| unclosed_block_style_start(source));
    let diagnostic =
        |line: u32, character: u32, end: (u32, u32), severity, source, message: String| {
            svn_typecheck::CheckDiagnostic {
                source_path: path.to_path_buf(),
                line: line + 1,
                column: character + 1,
                end_line: end.0 + 1,
                end_column: end.1 + 1,
                severity,
                code: svn_typecheck::DiagnosticCode::Missing,
                message,
                source,
                code_description_url: None,
                position_unknown: false,
            }
        };
    let Some(style_start) = style_start else {
        let message = if error.cannot_find_modules {
            missing_tool(message, "it", "")
        } else if message.is_empty() {
            "Error. Transpilation failed.".to_string()
        } else {
            message.to_string()
        };
        return diagnostic(
            0,
            0,
            (0, 5),
            svn_typecheck::Severity::Warning,
            svn_typecheck::DiagnosticSource::Svelte,
            message,
        );
    };
    // The error may lie in another file the preprocessor mixed in.
    let other_file = error
        .file
        .as_deref()
        .is_some_and(|f| last_part(f) != last_part(&path.to_string_lossy()));
    let message = if error.cannot_find_modules {
        let hint = if message.contains("node-sass") {
            SCSS_NODE_RUNTIME_HINT
        } else {
            ""
        };
        missing_tool(message, "style", hint)
    } else {
        let text = [error.formatted.as_deref(), error.message.as_deref()]
            .into_iter()
            .flatten()
            .find(|t| !t.is_empty())
            .unwrap_or("Style error. Transpilation failed.");
        if other_file {
            format!("Error in referenced file\n\n{text}")
        } else {
            text.to_string()
        }
    };
    let start = svn_core::PositionMap::new(source).position_of(style_start);
    let (line, character) = match (error.line, error.column) {
        (Some(line), Some(column)) if !other_file => (
            (i64::from(start.line) + line - 1).max(0) as u32,
            column.max(0) as u32,
        ),
        _ => (start.line, start.character),
    };
    diagnostic(
        line,
        character,
        (line, character),
        svn_typecheck::Severity::Error,
        svn_typecheck::DiagnosticSource::SvelteStyle,
        message,
    )
}

/// Where the content of a `<style>` our section parser places inside a
/// block that never closes (`<div>{#if x}</div><style>`) starts. The
/// language server (`extractTags` in `lib/documents/utils.ts`) counts a
/// tag as inside `{#if}`, `{#each}` or `{#await}` only when a closing
/// `{/if}` (and so on) follows it before the next opening one; with none
/// after it, the tag is top-level.
fn unclosed_block_style_start(source: &str) -> Option<u32> {
    let closes_first = |after: &str, open: &str, close: &str| {
        let find = |needle: &str| {
            let mut from = 0;
            while let Some(at) = after[from..].find('{') {
                let at = from + at;
                let rest = after[at + 1..].trim_start();
                if rest.starts_with(needle) {
                    return Some(at);
                }
                from = at + 1;
            }
            None
        };
        let end = after.len();
        find(close).unwrap_or(end) < find(open).unwrap_or(end)
    };
    let mut from = 0;
    while let Some(at) = source[from..].find("<style") {
        let at = from + at;
        from = at + 1;
        let after_name = &source[at + "<style".len()..];
        if !after_name.starts_with(|c: char| c == '>' || c.is_ascii_whitespace()) {
            continue;
        }
        let Some(open_end) = after_name.find('>') else {
            continue;
        };
        let content_start = at + "<style".len() + open_end + 1;
        let after = &source[content_start..];
        let inside = [("#if", "/if"), ("#each", "/each"), ("#await", "/await")]
            .iter()
            .any(|(open, close)| closes_first(after, open, close));
        if !inside {
            return u32::try_from(content_start).ok();
        }
    }
    None
}
