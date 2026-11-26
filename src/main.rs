use clap::{Args, Parser, Subcommand, ValueEnum};
use foundry_meta::{Annotation, AnnotationSource, Error, Repository, Revision, Search};
use serde_json::Value;
use std::process::ExitCode;

#[derive(Parser)]
#[command(version, about = "Version file metadata with Git")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Manage per-user tags that are excluded from Git transport.
    Local {
        #[command(subcommand)]
        action: LocalAction,
    },
    /// Extract syntax metadata for one or all staged files.
    Scan { path: Option<String> },
    /// Generate private candidate commits and report their old and new object IDs.
    Prepare { remote: String },
    /// Push a validated commit to a configured Git remote.
    Push {
        remote: String,
        branch: String,
        #[arg(long)]
        prepare: bool,
    },
    /// Clone a Git repository and enable private metadata drafts.
    Clone { source: String, destination: String },
    /// Report metadata freshness and orphaned records.
    Status {
        #[arg(long)]
        rev: Option<String>,
    },
    /// Check the repository and native projection support.
    Doctor,
    /// Enable private drafts in this worktree.
    Init,
    /// Stage local drafts in the Git index.
    Sync,
    /// Validate branch tips from Git pre-push stdin.
    CheckPush,
    /// Manage opt-in Git lifecycle integration.
    Hooks {
        #[command(subcommand)]
        action: HookAction,
    },
    /// Incrementally hydrate snapshots from the current Git commit.
    Hydrate,
    /// Restore a native attribute when source bytes match the staged snapshot.
    Reconcile { path: Option<String> },
    /// Extract syntax metadata from a staged file.
    Refresh { path: String },
    /// Search local metadata without emitting source files.
    Search {
        query: String,
        #[command(flatten)]
        filters: SearchOptions,
    },
    /// Return metadata references bounded by an estimated token budget.
    Context {
        #[arg(long)]
        query: String,
        #[command(flatten)]
        filters: SearchOptions,
    },
    /// List metadata by exact tag equality.
    Query {
        #[command(flatten)]
        filters: SearchOptions,
    },
    /// Return a fresh syntax symbol range.
    Symbol {
        path: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        rev: Option<String>,
        #[arg(long)]
        snippet: bool,
    },
    /// Read the recorded contract for a symbol.
    Contract {
        path: String,
        #[arg(long)]
        symbol: String,
        #[arg(long)]
        rev: Option<String>,
    },
    /// Report supported lookup, parsing and transport capabilities.
    Capabilities {
        #[arg(long)]
        json: bool,
    },
    /// Read metadata and compare it with the staged blob or a selected commit.
    Get {
        path: String,
        #[arg(long)]
        rev: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long, value_delimiter = ',')]
        fields: Vec<String>,
        #[arg(long)]
        fresh: bool,
    },
    /// Write or clear a description or contract with a staged hash precondition.
    Annotate {
        path: String,
        #[arg(long)]
        expected_sha256: String,
        #[arg(long)]
        symbol: Option<String>,
        #[arg(long, required_unless_present = "clear", conflicts_with = "clear")]
        value: Option<String>,
        #[arg(long)]
        clear: bool,
        #[arg(long, requires = "confidence")]
        inferred_by: Option<String>,
        #[arg(long, requires = "inferred_by")]
        confidence: Option<f64>,
    },
    /// Write a manual tag for the staged version. VALUE is JSON.
    Set {
        path: String,
        key: String,
        value: String,
    },
    /// Remove a manual tag.
    Unset { path: String, key: String },
    /// Read metadata as recorded in a commit.
    History {
        path: String,
        #[arg(long, default_value = "HEAD")]
        rev: String,
    },
}

#[derive(Subcommand)]
enum LocalAction {
    Get {
        path: std::path::PathBuf,
    },
    Set {
        path: std::path::PathBuf,
        key: String,
        value: String,
    },
    Unset {
        path: std::path::PathBuf,
        key: String,
    },
}

fn local(action: LocalAction) -> Result<(), Error> {
    let store = foundry_meta::LocalTags::open()?;
    match action {
        LocalAction::Get { path } => json(&store.get(&path)?),
        LocalAction::Set { path, key, value } => {
            let value =
                serde_json::from_str(&value).map_err(|error| Error::Invalid(error.to_string()))?;
            store.set(&path, &key, Some(value))
        }
        LocalAction::Unset { path, key } => store.set(&path, &key, None),
    }
}
#[derive(Subcommand)]
enum HookAction {
    Install,
    Uninstall,
}
#[derive(Clone, Copy, ValueEnum)]
enum SearchMode {
    Auto,
    Lexical,
}

#[derive(Args)]
struct SearchOptions {
    #[arg(long, value_enum, default_value = "auto")]
    mode: SearchMode,
    #[arg(long)]
    json: bool,
    #[arg(long)]
    tag: Option<String>,
    #[arg(long)]
    language: Option<String>,
    #[arg(long)]
    prefix: Option<String>,
    #[arg(long)]
    rev: Option<String>,
    #[arg(long, default_value_t = 8)]
    limit: usize,
    #[arg(long, default_value_t = 2000)]
    budget: usize,
    #[arg(long, default_value_t = 8000)]
    bytes: usize,
    #[arg(long, default_value_t = 0)]
    cursor: usize,
}

fn json(value: &impl serde::Serialize) -> Result<(), Error> {
    println!("{}", serde_json::to_string(value)?);
    Ok(())
}

fn lookup(repo: &Repository, query: &str, filters: SearchOptions) -> Result<(), Error> {
    let tag = filters
        .tag
        .as_deref()
        .map(|tag| {
            let (key, raw) = tag
                .split_once('=')
                .filter(|(key, _)| !key.is_empty())
                .ok_or_else(|| Error::Invalid("Expected KEY=VALUE for --tag".into()))?;
            let value =
                serde_json::from_str::<Value>(raw).unwrap_or_else(|_| Value::String(raw.into()));
            Ok::<_, Error>((key, value))
        })
        .transpose()?;
    let page = repo.search(Search {
        query,
        tag: tag.as_ref().map(|(key, value)| (*key, value)),
        language: filters.language.as_deref(),
        prefix: filters.prefix.as_deref(),
        revision: filters.rev.as_deref(),
        limit: filters.limit,
        bytes: filters.bytes.min(filters.budget.saturating_mul(4)),
        offset: filters.cursor,
    })?;
    if filters.json {
        return json(&page);
    }
    for item in &page.items {
        println!(
            "{}\t{}\t{}",
            serde_json::to_string(&item.path)?,
            item.status,
            item.score
        );
    }
    if let Some(cursor) = page.next_cursor {
        println!("next cursor {cursor}");
    } else if page.truncated {
        println!("truncated");
    }
    Ok(())
}

fn revision(reference: Option<&str>) -> Revision<'_> {
    reference.map_or(Revision::Index, Revision::Commit)
}

fn require_fresh(record: &foundry_meta::Record) -> Result<(), Error> {
    match record.status.as_str() {
        "fresh" => Ok(()),
        "missing" => Err(Error::Unavailable("Metadata unavailable".into())),
        _ => Err(Error::Conflict(
            "Metadata does not match the selected source".into(),
        )),
    }
}
fn run(command: Command) -> Result<(), Error> {
    if let Command::Local { action } = command {
        return local(action);
    }
    if let Command::Capabilities { json: structured } = command {
        if structured {
            return json(&serde_json::json!({
                "schema_version": 1,
                "search": ["lexical", "tag"],
                "parsers": ["rust", "javascript", "typescript", "python"],
                "embeddings": false,
                "transport": "git"
            }));
        }
        println!(
            "Git snapshots, lexical and tag search, Rust, JavaScript, TypeScript and Python syntax"
        );
        return Ok(());
    }
    let directory = std::env::current_dir()?;
    if let Command::Clone {
        source,
        destination,
    } = &command
    {
        let repository = foundry_meta::clone_repository(&directory, source, destination)?;
        return json(&repository.status(None)?);
    }
    let repo = Repository::open(directory)?;
    match command {
        Command::Capabilities { .. } | Command::Clone { .. } | Command::Local { .. } => {
            unreachable!()
        }
        Command::Hydrate => json(&repo.hydrate()?)?,
        Command::CheckPush => repo.check_push(std::io::stdin().lock())?,
        Command::Prepare { remote } => json(&repo.prepare(&remote)?)?,
        Command::Push {
            remote,
            branch,
            prepare: true,
        } => repo.push_prepared(&remote, &branch)?,
        Command::Push {
            remote,
            branch,
            prepare: false,
        } => repo.push(&remote, &branch)?,
        Command::Scan { path: Some(path) } => json(&repo.refresh(&path)?)?,
        Command::Scan { path: None } => json(&repo.scan()?)?,
        Command::Status { rev } => json(&repo.status(rev.as_deref())?)?,
        Command::Doctor => json(&repo.doctor()?)?,
        Command::Search { query, filters } | Command::Context { query, filters } => {
            lookup(&repo, &query, filters)?
        }
        Command::Query { filters } => {
            if filters.tag.is_none() {
                return Err(Error::Invalid("Query requires --tag".into()));
            }
            lookup(&repo, "", filters)?;
        }
        Command::Symbol {
            path,
            name,
            rev,
            snippet,
        } => json(&repo.symbol(&path, &name, revision(rev.as_deref()), snippet)?)?,
        Command::Contract { path, symbol, rev } => {
            let record = repo.get(&path, revision(rev.as_deref()))?;
            require_fresh(&record)?;
            let contract = record
                .contracts
                .get(&symbol)
                .ok_or_else(|| Error::Unavailable("Contract unavailable".into()))?;
            json(contract)?;
        }
        Command::Refresh { path } => println!("{}", serde_json::to_string(&repo.refresh(&path)?)?),
        Command::Reconcile { path: Some(path) } => println!("{}", repo.reconcile(&path)?),
        Command::Reconcile { path: None } => json(&repo.reconcile_all()?)?,
        Command::Hooks { action } => {
            let changed = match action {
                HookAction::Install => repo.manage_hooks(true)?,
                HookAction::Uninstall => repo.manage_hooks(false)?,
            };
            json(&serde_json::json!({"changed": changed}))?;
        }
        Command::Init => repo.init()?,
        Command::Sync => println!("{}", repo.sync()?),
        Command::Get {
            path,
            rev,
            json: structured,
            fields,
            fresh,
        } => {
            let record = repo.get(&path, revision(rev.as_deref()))?;
            if fresh {
                require_fresh(&record)?;
            }
            if !fields.is_empty() {
                let values = serde_json::to_value(&record)?;
                let mut selected = serde_json::Map::new();
                for field in fields {
                    let value = values.get(&field).ok_or_else(|| {
                        Error::Invalid(format!("Unknown metadata field {field:?}"))
                    })?;
                    selected.insert(field, value.clone());
                }
                json(&selected)?;
            } else if structured {
                json(&record)?;
            } else {
                println!(
                    "{} ({}) {}",
                    serde_json::to_string(&record.path)?,
                    record.status,
                    serde_json::to_string(&record.tags)?
                );
            }
        }
        Command::Annotate {
            path,
            expected_sha256,
            symbol,
            value,
            clear: _,
            inferred_by,
            confidence,
        } => {
            let source =
                if let (Some(version), Some(confidence)) = (inferred_by.as_deref(), confidence) {
                    AnnotationSource::Inferred {
                        extractor_version: version,
                        confidence,
                    }
                } else {
                    AnnotationSource::Manual
                };
            match symbol.as_deref() {
                Some(symbol) => {
                    let value = value
                        .as_deref()
                        .map(serde_json::from_str::<Value>)
                        .transpose()
                        .map_err(|error| Error::Invalid(error.to_string()))?;
                    repo.annotate(
                        &path,
                        &expected_sha256,
                        Annotation::Contract {
                            symbol,
                            value: value.as_ref(),
                        },
                        source,
                    )?;
                }
                None => repo.annotate(
                    &path,
                    &expected_sha256,
                    Annotation::Description(value.as_deref()),
                    source,
                )?,
            }
        }
        Command::Set { path, key, value } => {
            let value = serde_json::from_str::<Value>(&value)
                .map_err(|error| Error::Invalid(error.to_string()))?;
            repo.set(&path, &key, Some(value))?;
        }
        Command::Unset { path, key } => repo.set(&path, &key, None)?,
        Command::History { path, rev } => {
            println!(
                "{}",
                serde_json::to_string(&repo.get(&path, Revision::Commit(&rev))?)?
            );
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(error.code())
        }
    }
}
