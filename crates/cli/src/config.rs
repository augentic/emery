//! Resolves sources and the target from CLI arguments and `emery.toml`.

use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr as _;

use anyhow::Context;
use emery_engine::build::BuildInput;
use emery_engine::change::{Id, Plan, StoreRef};
use emery_engine::show::{Artifact, ChangeInput, ShowInput};
use emery_engine::sources::{Scope, SourceConfig, SourceContent, SourceRepository};
use emery_engine::vcs::TargetRef;
use emery_engine::{AdapterRef, Rank, preopen_join, preopen_path};
use omnia_sdk::{Error, bad_request};

// The config file a run naming no adapters looks for at the project root.
pub const CONFIG_FILE: &str = "emery.toml";

/// Returns the configured change store and its destination, defaulting to `local`.
///
/// The store is the `[change]` table of the file `config` names, else of the
/// project-root `emery.toml`, as the target is resolved. The result carries
/// no confirmation: only the operator's command line confirms a remote
/// destination.
///
/// # Errors
///
/// Returns an [`Error`] if the selected configuration cannot be read or decoded.
pub fn change_store(config: Option<&Path>) -> Result<StoreRef, Error> {
    Ok(ConfigFile::for_change(config)?.and_then(|file| file.change).map_or_else(
        StoreRef::local,
        |change| StoreRef {
            name: change.store,
            repository: change.repository,
            confirmation: None,
        },
    ))
}

// Positional sources, `--description` values, and an optional `--config` path.
//
// Each argv source is selected by an adapter reference or by the name of a
// `[[source]]` the file configures, whose adapter, digest, rank, and scope
// it takes with the argv content. The file's `[[source]]` tables are the
// base and the argv sources layer over them: an argv source takes the
// place of the file source of its name, whole, and is appended otherwise,
// in argv order. A run naming sources and no file takes no sources from
// the project-root file, which only resolves names; one naming neither
// discovers its sources there. The target is resolved as `target`
// resolves it.
pub struct SourceCarriers {
    pub positional: Vec<String>,
    pub descriptions: Vec<String>,
    pub config: Option<PathBuf>,
}

impl SourceCarriers {
    pub fn resolve(self) -> Result<(Vec<SourceConfig>, Option<TargetRef>), Error> {
        let Self {
            positional,
            descriptions,
            config,
        } = self;
        let file = ConfigFile::for_change(config.as_deref())?;
        let mut over = Vec::with_capacity(positional.len() + descriptions.len());
        for selector in positional {
            over.push(argv_source(
                &selector,
                SourceContent::Workspace(".".to_owned()),
                file.as_ref(),
            )?);
        }
        for entry in descriptions {
            let (selector, text) = description(&entry)?;
            over.push(argv_source(selector, SourceContent::Value(text.to_owned()), file.as_ref())?);
        }

        // an implicit file must deserialize, but its unselected sources need no workspace paths
        let (path, mut sources, target) = match file {
            Some(file) if config.is_none() && !over.is_empty() => {
                (None, Vec::new(), file.target.map(TargetEntry::into_ref))
            }
            Some(file) => {
                let (path, sources, target) = file.into_parts()?;
                (Some(path), sources, target)
            }
            None => (None, Vec::new(), None),
        };

        // the argv sources, each in the place of the file source of its name
        let held = sources.len();
        let mut replaced = vec![false; held];
        for source in over {
            if let Some(at) = (0..held).find(|&at| !replaced[at] && sources[at].name == source.name)
            {
                sources[at] = source;
                replaced[at] = true;
            } else {
                sources.push(source);
            }
        }

        tracing::debug!(
            carrier = %carrier_label(path.as_deref()),
            sources = sources.len(),
            target = target.as_ref().map_or("none", |target| target.name.as_str()),
            "sources decoded"
        );
        Ok((sources, target))
    }
}

// A selector spelled as a source name selects a configured source; any other
// is held to an adapter reference, which no name spells.
fn argv_source(
    selector: &str, content: SourceContent, file: Option<&ConfigFile>,
) -> Result<SourceConfig, Error> {
    if SourceConfig::is_name(selector) {
        if let Some(file) = file
            && let Some(source) = file.named_source(selector)?
        {
            return Ok(SourceConfig {
                content,
                repository: None,
                ..source
            });
        }
        return Err(Error::bad_request(
            "adapter-reference",
            format!("`{selector}` names no configured `[[source]]`"),
        ));
    }

    let adapter = AdapterRef::from_str(selector)?;
    Ok(SourceConfig {
        name: adapter.name().to_owned(),
        adapter,
        content,
        repository: None,
        digest: None,
        rank: None,
        scope: Scope::default(),
    })
}

fn description(entry: &str) -> Result<(&str, &str), Error> {
    entry.split_once('=').filter(|(reference, _)| !reference.is_empty()).ok_or_else(|| {
        bad_request!(
            "invalid argument --description: expected `<adapter|source>=<text>`, got `{entry}`"
        )
    })
}

fn carrier_label(path: Option<&Path>) -> impl fmt::Display {
    fmt::from_fn(move |f| match path {
        Some(path) => write!(f, "{}", path.display()),
        None => f.write_str("argv"),
    })
}

// Resolves `ShowInput` from the `[target]` table of `config` (or the
// discovered project-root file): the target's name and repository. With no
// table the input names no target, which `show` refuses.
pub fn show(artifact: Artifact, config: Option<&Path>) -> Result<ShowInput, Error> {
    let target = ConfigFile::load(config)?.and_then(|file| file.target).map(TargetEntry::into_ref);
    Ok(ShowInput::new(artifact, target))
}

// The target a change is for: the `[target]` table of `config`, or of the
// project-root file when a change file names none.
pub fn target(config: Option<&Path>) -> Result<Option<TargetRef>, Error> {
    let file = ConfigFile::for_change(config)?;
    Ok(file.and_then(|file| file.target).map(TargetEntry::into_ref))
}

// Resolves `ChangeInput` for change `change`: the target `target` resolves,
// the store `change_store` names, and the `[plan]` table, inherited the
// same way.
pub fn change(change: Id, config: Option<&Path>) -> Result<ChangeInput, Error> {
    Ok(ChangeInput {
        change,
        store: change_store(config)?,
        target: target(config)?,
        plan: ConfigFile::plan(config)?,
    })
}

// The `[plan]` table a change is divided by, inherited as a review inherits it.
pub fn plan(config: Option<&Path>) -> Result<Option<Plan>, Error> {
    ConfigFile::plan(config)
}

fn build_target_required(description: impl Into<String>) -> Error {
    Error::bad_request("build-target-required", description)
}

// A positional target adapter, a `--repository`, an optional `--config`
// path, and the change and approved proposal a build delivers.
//
// The file's `[target]` table is the base and the flags layer over it: an
// argv adapter takes the place of its `adapter`, dropping the `digest` that
// pinned the file's, under the file's `name` where it states one, and a
// `--repository` takes the place of its `repository`. A run naming an
// adapter and no file reads none; one naming no adapter discovers the
// project-root file. A change file naming no `[target]` inherits the
// project's, as authoring and review do, so a build reads the same change.
// The change store is the one `change_store` names, with the operator's
// `--confirm` of its destination.
pub struct TargetCarriers {
    pub adapter: Option<String>,
    pub repository: Option<String>,
    pub config: Option<PathBuf>,
    pub change: Id,
    pub proposal: String,
    pub confirm: Option<String>,
}

impl TargetCarriers {
    pub fn resolve(self) -> Result<BuildInput, Error> {
        let Self {
            adapter,
            repository,
            config,
            change,
            proposal,
            confirm,
        } = self;
        let store = StoreRef {
            confirmation: confirm,
            ..change_store(config.as_deref())?
        };

        // the file, named or discovered, and the target it states
        let (path, mut target) = if let (None, Some(reference)) = (&config, &adapter) {
            (None, TargetEntry::argv(reference)?)
        } else {
            let file = ConfigFile::for_change(config.as_deref())?
                .ok_or_else(|| build_target_required("no target adapter"))?;
            let (path, target) = file.require_target()?;
            (Some(path), target)
        };

        // the flags, each in the place of the file's key
        if let Some(reference) = &adapter {
            target.adapter = AdapterRef::from_str(reference)?;
            target.digest = None;
        }
        if repository.is_some() {
            target.repository = repository;
        }

        let input = target.into_input(change, proposal, store);
        tracing::debug!(
            carrier = %carrier_label(path.as_deref()),
            adapter = %input.adapter,
            "target decoded"
        );
        Ok(input)
    }
}

#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
struct ConfigFile {
    #[serde(skip)]
    path: PathBuf,
    source: Vec<SourceEntry>,
    target: Option<TargetEntry>,
    change: Option<ChangeEntry>,
    plan: Option<Plan>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeEntry {
    store: String,
    repository: Option<String>,
}

impl ConfigFile {
    // Authoring, review and build select the same target and change store.
    // A change file inherits the project's `[target]` and `[change]` tables,
    // each whole and only when it does not name its own; never its sources.
    fn for_change(config: Option<&Path>) -> Result<Option<Self>, Error> {
        let mut file = Self::load(config)?;
        if let Some(change) = &mut file
            && (change.target.is_none() || change.change.is_none())
            && change.path != Path::new(CONFIG_FILE)
            && let Some(project) = Self::load(None)?
        {
            change.target = change.target.take().or(project.target);
            change.change = change.change.take().or(project.change);
        }
        Ok(file)
    }

    // The `[plan]` table a review divides a change by: the file's, else the
    // project's, whole. Only review reads it, so authoring and build never
    // load the project file for it. Of the project file only `[plan]` is
    // decoded, so a table the review never uses cannot refuse it.
    fn plan(config: Option<&Path>) -> Result<Option<Plan>, Error> {
        let Some(file) = Self::load(config)? else { return Ok(None) };
        if file.plan.is_some() || file.path == Path::new(CONFIG_FILE) {
            return Ok(file.plan);
        }
        let Some(path) = discover()? else { return Ok(None) };
        let raw = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let refused = |err: &dyn fmt::Display| bad_request!("{}: {err}", path.display());
        let mut project: toml::Table = toml::from_str(&raw).map_err(|err| refused(&err))?;
        project
            .remove("plan")
            .map(|plan| plan.try_into::<Plan>().map_err(|err| refused(&format!("`[plan]`: {err}"))))
            .transpose()
    }

    fn load(config: Option<&Path>) -> Result<Option<Self>, Error> {
        let path = match config {
            Some(path) => Some(config_path(path)?),
            None => discover()?,
        };
        path.map(Self::read).transpose()
    }

    fn read(path: PathBuf) -> Result<Self, Error> {
        let raw = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let mut file: Self = toml::from_str(&raw).map_err(|err| {
            let path = path.display();
            bad_request!("{path}: {err}")
        })?;
        file.path = path;
        Ok(file)
    }

    // The directory the file's `path` keys are relative to.
    fn base(&self) -> &Path {
        self.path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
    }

    // The engine refuses a repeated name among the sources it is given. A
    // run that selects one entry gives it only that one, so a name two
    // entries share is refused here.
    fn named_source(&self, name: &str) -> Result<Option<SourceConfig>, Error> {
        let mut matches = self.source.iter().filter(|entry| entry.name() == name);
        let entry = matches.next();
        if matches.next().is_some() {
            return Err(bad_request!("source `{name}` appears twice"));
        }
        entry.cloned().map(|entry| entry.into_config(self.base())).transpose()
    }

    fn into_parts(self) -> Result<(PathBuf, Vec<SourceConfig>, Option<TargetRef>), Error> {
        let base = self.base().to_owned();
        let sources = self
            .source
            .into_iter()
            .map(|entry| entry.into_config(&base))
            .collect::<Result<_, _>>()?;
        Ok((self.path, sources, self.target.map(TargetEntry::into_ref)))
    }

    fn require_target(self) -> Result<(PathBuf, TargetEntry), Error> {
        let path = self.path;
        let target = self.target.ok_or_else(|| {
            build_target_required(format!("{} has no `[target]` table", path.display()))
        })?;
        Ok((path, target))
    }
}

fn config_path(path: &Path) -> Result<PathBuf, Error> {
    preopen_path(path).map_err(|err| {
        let description = err.description();
        bad_request!("invalid argument --config: {description}")
    })
}

fn discover() -> Result<Option<PathBuf>, Error> {
    let path = Path::new(CONFIG_FILE);
    let found = path.try_exists().with_context(|| format!("reading {CONFIG_FILE}"))?;
    Ok(found.then(|| path.to_owned()))
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct SourceEntry {
    // Omitted, the adapter's package name, as on the command line.
    name: Option<String>,
    adapter: AdapterRef,
    path: Option<PathBuf>,
    description: Option<String>,
    repository: Option<String>,
    revision: Option<String>,
    digest: Option<String>,
    rank: Option<Rank>,
    #[serde(default)]
    scope: Scope,
}

impl SourceEntry {
    fn name(&self) -> &str {
        self.name.as_deref().unwrap_or_else(|| self.adapter.name())
    }

    // `base` is the directory the file's `path` keys are relative to; with
    // a `repository`, `path` is relative to the clone instead.
    fn into_config(self, base: &Path) -> Result<SourceConfig, Error> {
        let name = self.name().to_owned();
        let adapter = self.adapter;

        let repository = match (self.repository, self.revision) {
            (Some(url), Some(revision)) => Some(SourceRepository { url, revision }),
            (Some(_), None) => {
                return Err(bad_request!(
                    "source `{name}` sets `repository` without `revision`; a repository is read \
                     at a label, tag, or commit"
                ));
            }
            (None, Some(_)) => {
                return Err(bad_request!("source `{name}` sets `revision` without `repository`"));
            }
            (None, None) => None,
        };

        let content = match (self.path, self.description) {
            (Some(_), Some(_)) => {
                return Err(bad_request!(
                    "source `{name}` sets both `path` and `description`; a source has one \
                     content key"
                ));
            }
            (_, Some(_)) if repository.is_some() => {
                return Err(bad_request!(
                    "source `{name}` sets both `repository` and `description`; a repository is \
                     read at a `path`"
                ));
            }
            (Some(relative), None) if repository.is_some() => {
                SourceContent::Workspace(relative.display().to_string())
            }
            (Some(relative), None) => {
                SourceContent::Workspace(preopen_join(base, &relative)?.display().to_string())
            }
            (None, Some(text)) => SourceContent::Value(text),
            (None, None) => SourceContent::Workspace(".".to_owned()),
        };

        Ok(SourceConfig {
            name,
            adapter,
            content,
            repository,
            digest: self.digest,
            rank: self.rank,
            scope: self.scope,
        })
    }
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct TargetEntry {
    // Omitted, the adapter's package name, as on the command line.
    name: Option<String>,
    adapter: AdapterRef,
    digest: Option<String>,
    repository: Option<String>,
}

impl TargetEntry {
    fn argv(reference: &str) -> Result<Self, Error> {
        Ok(Self {
            name: None,
            adapter: AdapterRef::from_str(reference)?,
            digest: None,
            repository: None,
        })
    }

    fn into_input(self, change: Id, proposal: String, store: StoreRef) -> BuildInput {
        let name = self.name.unwrap_or_else(|| self.adapter.name().to_owned());
        BuildInput {
            change,
            proposal,
            store,
            name,
            adapter: self.adapter,
            digest: self.digest,
            repository: self.repository,
        }
    }

    fn into_ref(self) -> TargetRef {
        TargetRef {
            name: self.name.unwrap_or_else(|| self.adapter.name().to_owned()),
            repository: self.repository,
        }
    }
}
