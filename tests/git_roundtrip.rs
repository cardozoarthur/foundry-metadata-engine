use foundry_meta::{Repository, Revision};
use serde_json::json;
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn git(directory: &Path, args: &[&str]) {
    let result = Command::new("git")
        .current_dir(directory)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn publishes_metadata_with_staged_code_and_recovers_it_in_another_clone() {
    let root = tempdir().unwrap();
    let source = root.path().join("source");
    let remote = root.path().join("remote.git");
    let clone = root.path().join("clone");
    fs::create_dir(&source).unwrap();
    git(
        root.path(),
        &["init", "--bare", "--initial-branch=main", "remote.git"],
    );
    git(&source, &["init", "--initial-branch=main"]);
    git(&source, &["config", "user.name", "Metadata test"]);
    git(
        &source,
        &["config", "user.email", "metadata@example.invalid"],
    );
    git(&source, &["config", "commit.gpgSign", "false"]);
    git(&source, &["config", "core.autocrlf", "false"]);
    fs::write(source.join("a file.txt"), b"original").unwrap();
    fs::write(source.join("b.txt"), b"original").unwrap();
    git(&source, &["add", "--", "a file.txt", "b.txt"]);
    fs::write(source.join("a file.txt"), b"unstaged").unwrap();

    let repo = Repository::open(&source).unwrap();
    assert_eq!(
        repo.get("a file.txt", Revision::Index).unwrap().status,
        "missing"
    );
    repo.set("a file.txt", "group", Some(json!("first")))
        .unwrap();
    repo.set("b.txt", "group", Some(json!("second"))).unwrap();
    assert_eq!(fs::read(source.join("a file.txt")).unwrap(), b"unstaged");
    assert!(repo.set("../b.txt", "group", Some(json!(true))).is_err());

    git(&source, &["add", "--", ".metadata"]);
    git(&source, &["commit", "-m", "Code and metadata"]);
    assert_eq!(
        repo.get("a file.txt", Revision::Commit("HEAD"))
            .unwrap()
            .status,
        "fresh"
    );
    git(&source, &["add", "--", "a file.txt"]);
    assert_eq!(
        repo.get("a file.txt", Revision::Index).unwrap().status,
        "stale"
    );
    git(
        &source,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    repo.push("origin", "main").unwrap();
    git(
        root.path(),
        &["clone", remote.to_str().unwrap(), clone.to_str().unwrap()],
    );

    let cli = Command::new(env!("CARGO_BIN_EXE_foundry-meta"))
        .current_dir(&clone)
        .args(["get", "a file.txt", "--json"])
        .output()
        .unwrap();
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    let output: serde_json::Value = serde_json::from_slice(&cli.stdout).unwrap();
    assert_eq!(output["status"], "fresh");
    assert_eq!(output["tags"]["group"], "first");
    let restored = Repository::open(&clone).unwrap();
    assert_eq!(fs::read(clone.join("a file.txt")).unwrap(), b"original");
    let first = restored.get("a file.txt", Revision::Index).unwrap();
    let second = restored.get("b.txt", Revision::Index).unwrap();
    assert_eq!(first.git_blob_oid, second.git_blob_oid);
    assert_eq!(first.tags["group"], "first");
    assert_eq!(second.tags["group"], "second");
    assert_eq!(first.status, "fresh");
    assert_eq!(restored.hydrate().unwrap().len(), 2);
    assert!(restored.hydrate().unwrap().is_empty());
    git(&clone, &["config", "user.name", "Metadata test"]);
    git(
        &clone,
        &["config", "user.email", "metadata@example.invalid"],
    );
    git(&clone, &["config", "commit.gpgSign", "false"]);
    restored.set("a file.txt", "group", None).unwrap();
    assert!(
        restored
            .get("a file.txt", Revision::Index)
            .unwrap()
            .tags
            .is_empty()
    );
    assert_eq!(
        restored
            .get("a file.txt", Revision::Commit("HEAD"))
            .unwrap()
            .tags["group"],
        "first"
    );
    assert_eq!(restored.sync().unwrap(), 1);
    git(&clone, &["commit", "-m", "Remove one metadata tag"]);
    let projected = restored.hydrate().unwrap();
    assert_eq!(projected.len(), 1);
    assert!(projected.contains_key("a file.txt"));
}

#[test]
fn private_drafts_stage_together_and_reject_stale_code() {
    let root = tempdir().unwrap();
    git(root.path(), &["init"]);
    fs::write(root.path().join("a"), b"staged").unwrap();
    fs::write(root.path().join("b"), b"staged").unwrap();
    git(root.path(), &["add", "a", "b"]);
    let repo = Repository::open(root.path()).unwrap();
    repo.init().unwrap();
    repo.set("a", "tag", Some(json!(1))).unwrap();
    repo.set("b", "tag", Some(json!(2))).unwrap();
    assert!(!root.path().join(".metadata").exists());
    fs::write(root.path().join("b"), b"new").unwrap();
    git(root.path(), &["add", "b"]);
    assert!(matches!(repo.sync(), Err(foundry_meta::Error::Conflict(_))));
    let staged = Command::new("git")
        .current_dir(root.path())
        .args(["ls-files", "--", ".metadata"])
        .output()
        .unwrap();
    assert!(staged.stdout.is_empty());
    let lock = root.path().join(".git/index.lock");
    fs::write(&lock, b"other Git process").unwrap();
    assert!(matches!(repo.sync(), Err(foundry_meta::Error::Conflict(_))));
    assert_eq!(fs::read(&lock).unwrap(), b"other Git process");
    fs::remove_file(lock).unwrap();
    fs::write(root.path().join("b"), b"staged").unwrap();
    git(root.path(), &["add", "b"]);
    assert_eq!(repo.sync().unwrap(), 2);
    let worktree_diff = Command::new("git")
        .current_dir(root.path())
        .args(["diff", "--name-only", "--", ".metadata"])
        .output()
        .unwrap();
    assert!(worktree_diff.status.success());
    assert!(worktree_diff.stdout.is_empty());
    assert_eq!(repo.sync().unwrap(), 0);
    assert_eq!(repo.get("a", Revision::Index).unwrap().tags["tag"], 1);
    assert!(!root.path().join(".metadata").exists());
}

#[test]
fn extracts_staged_syntax_and_searches_with_a_bounded_response() {
    let root = tempdir().unwrap();
    git(root.path(), &["init"]);
    fs::write(
        root.path().join("auth.ts"),
        b"import { db } from './db';\nexport function validateSession() { return db; }\n",
    )
    .unwrap();
    fs::write(
        root.path().join("other.rs"),
        b"pub fn validate_session() {}\n",
    )
    .unwrap();
    git(root.path(), &["add", "auth.ts", "other.rs"]);
    let repo = Repository::open(root.path()).unwrap();
    repo.init().unwrap();
    repo.set("auth.ts", "scope", Some(json!("auth"))).unwrap();
    let typescript = repo.refresh("auth.ts").unwrap();
    assert_eq!(typescript.exports, [json!("validateSession")]);
    assert_eq!(typescript.imports, [json!("./db")]);
    assert_eq!(typescript.symbols[0]["start_line"], 2);
    assert_eq!(typescript.tags["scope"], "auth");
    let symbols = repo
        .symbol("auth.ts", "validateSession", Revision::Index, true)
        .unwrap();
    assert_eq!(
        symbols[0]["snippet"],
        "function validateSession() { return db; }"
    );
    assert_eq!(
        repo.refresh("other.rs").unwrap().exports,
        [json!("validate_session")]
    );
    let first = repo
        .search(foundry_meta::Search {
            query: "validate",
            limit: 1,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.next_cursor, Some(1));
    let second = repo
        .search(foundry_meta::Search {
            query: "validate",
            offset: 1,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(second.items.len(), 1);
    assert_ne!(first.items[0].path, second.items[0].path);
    let small = repo
        .search(foundry_meta::Search {
            query: "validate",
            bytes: 120,
            ..Default::default()
        })
        .unwrap();
    assert!(small.truncated);
    assert!(serde_json::to_vec(&small).unwrap().len() < 120);
    fs::write(
        root.path().join("auth.ts"),
        b"export const different = true;\n",
    )
    .unwrap();
    git(root.path(), &["add", "auth.ts"]);
    let stale = repo
        .search(foundry_meta::Search {
            query: "validateSession",
            ..Default::default()
        })
        .unwrap();
    assert!(stale.items.is_empty());
    assert_eq!(repo.reconcile("auth.ts").unwrap(), "skipped");
    repo.refresh("auth.ts").unwrap();
    assert_eq!(
        repo.get("auth.ts", Revision::Index).unwrap().tags["scope"],
        "auth"
    );
}

#[test]
fn hook_installation_preserves_foreign_hooks_and_is_idempotent() {
    let root = tempdir().unwrap();
    git(root.path(), &["init"]);
    let path = root.path().join(".git/hooks/pre-commit");
    let repo = Repository::open(root.path()).unwrap();
    fs::write(&path, b"foreign").unwrap();
    assert!(matches!(
        repo.install_hook(),
        Err(foundry_meta::Error::Conflict(_))
    ));
    assert!(matches!(
        repo.uninstall_hook(),
        Err(foundry_meta::Error::Conflict(_))
    ));
    assert_eq!(fs::read(&path).unwrap(), b"foreign");
    fs::remove_file(&path).unwrap();
    assert!(repo.install_hook().unwrap());
    assert!(!repo.install_hook().unwrap());
    assert!(repo.uninstall_hook().unwrap());
    assert!(!repo.uninstall_hook().unwrap());
    git(root.path(), &["config", "core.hooksPath", "managed"]);
    assert!(matches!(
        repo.install_hook(),
        Err(foundry_meta::Error::Conflict(_))
    ));
}

#[test]
fn native_projection_preserves_file_content_or_falls_back() {
    use foundry_meta::{NativeStorage, StorageBackend};
    let root = tempdir().unwrap();
    git(root.path(), &["init"]);
    let path = root.path().join("source");
    fs::write(&path, b"staged").unwrap();
    git(root.path(), &["add", "source"]);
    let repo = Repository::open(root.path()).unwrap();
    repo.init().unwrap();
    repo.set("source", "tag", Some(json!(true))).unwrap();
    match repo.reconcile("source").unwrap() {
        "projected" => {
            assert!(NativeStorage.get(&path).unwrap().is_some());
            NativeStorage.remove(&path).unwrap();
            assert!(NativeStorage.get(&path).unwrap().is_none());
        }
        "git-fallback" => assert_eq!(
            repo.get("source", Revision::Index).unwrap().tags["tag"],
            true
        ),
        unexpected => panic!("{unexpected}"),
    }
    assert_eq!(fs::read(path).unwrap(), b"staged");
}

#[test]
fn git_commit_runs_the_installed_hook_and_preserves_partial_staging() {
    let root = tempdir().unwrap();
    git(root.path(), &["init"]);
    git(root.path(), &["config", "user.name", "Metadata test"]);
    git(
        root.path(),
        &["config", "user.email", "metadata@example.invalid"],
    );
    git(root.path(), &["config", "commit.gpgSign", "false"]);
    fs::write(root.path().join("source"), b"staged").unwrap();
    git(root.path(), &["add", "source"]);
    let repo = Repository::open(root.path()).unwrap();
    repo.init().unwrap();
    assert_eq!(repo.manage_hooks(true).unwrap(), 6);
    repo.set("source", "gate", Some(json!(true))).unwrap();
    fs::write(root.path().join("source"), b"unstaged").unwrap();
    let binary = Path::new(env!("CARGO_BIN_EXE_foundry-meta"));
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(
        std::iter::once(binary.parent().unwrap().to_path_buf())
            .chain(std::env::split_paths(&inherited)),
    )
    .unwrap();
    let outcome = Command::new("git")
        .current_dir(root.path())
        .env("PATH", path)
        .args(["commit", "-m", "Capture staged metadata"])
        .output()
        .unwrap();
    assert!(
        outcome.status.success(),
        "{}",
        String::from_utf8_lossy(&outcome.stderr)
    );
    assert_eq!(
        repo.get("source", Revision::Commit("HEAD")).unwrap().tags["gate"],
        true
    );
    assert_eq!(fs::read(root.path().join("source")).unwrap(), b"unstaged");
}

fn git_text(directory: &Path, args: &[&str]) -> String {
    let result = Command::new("git")
        .current_dir(directory)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout)
        .unwrap()
        .trim_end()
        .to_owned()
}

#[test]
fn prepares_private_dag_without_touching_refs_or_partial_staging() {
    let root = tempdir().unwrap();
    let source = root.path().join("source");
    let remote = root.path().join("remote.git");
    fs::create_dir(&source).unwrap();
    git(
        root.path(),
        &["init", "--bare", "--initial-branch=main", "remote.git"],
    );
    git(&source, &["init", "--initial-branch=main"]);
    git(&source, &["config", "user.name", "Metadata test"]);
    git(
        &source,
        &["config", "user.email", "metadata@example.invalid"],
    );
    git(&source, &["config", "commit.gpgSign", "false"]);
    git(
        &source,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    fs::write(source.join("source"), b"published").unwrap();
    git(&source, &["add", "source"]);
    git(&source, &["commit", "-m", "Published base"]);
    git(&source, &["push", "origin", "main"]);
    let published = git_text(&source, &["rev-parse", "HEAD"]);
    fs::write(source.join("source"), b"private").unwrap();
    git(&source, &["add", "source"]);
    git(&source, &["commit", "-m", "Private parent"]);
    let parent = git_text(&source, &["rev-parse", "HEAD"]);

    fs::write(source.join("source"), b"private child").unwrap();
    git(&source, &["add", "source"]);
    git(&source, &["commit", "-m", "Private child"]);
    let old = git_text(&source, &["rev-parse", "HEAD"]);
    fs::write(source.join("source"), b"staged after commit").unwrap();
    git(&source, &["add", "source"]);
    let staged = git_text(&source, &["rev-parse", ":source"]);
    fs::write(source.join("source"), b"unstaged after commit").unwrap();

    let repo = Repository::open(&source).unwrap();
    git(&source, &["branch", "shared", &parent]);
    assert!(matches!(
        repo.prepare("origin"),
        Err(foundry_meta::Error::Conflict(_))
    ));
    git(&source, &["branch", "-D", "shared"]);

    let plan = repo.prepare("origin").unwrap();
    let candidate = plan["candidate_head"].as_str().unwrap();
    let candidate_parent = plan["replacements"][&parent].as_str().unwrap();
    assert_ne!(candidate, old);
    assert_eq!(plan["replacements"].as_object().unwrap().len(), 2);
    assert_eq!(
        git_text(&source, &["rev-parse", &format!("{candidate}^")]),
        candidate_parent
    );
    assert_eq!(
        git_text(&source, &["rev-parse", &format!("{candidate_parent}^")]),
        published
    );
    assert_eq!(
        git_text(&source, &["show", "-s", "--format=%B", candidate]),
        "Private child"
    );
    assert!(
        git_text(
            &source,
            &["diff", "--name-only", &old, candidate, "--", "source"]
        )
        .is_empty()
    );
    assert_eq!(
        repo.get("source", Revision::Commit(candidate))
            .unwrap()
            .status,
        "fresh"
    );
    assert_eq!(git_text(&source, &["rev-parse", "HEAD"]), old);
    assert_eq!(git_text(&source, &["rev-parse", ":source"]), staged);
    assert_eq!(
        fs::read(source.join("source")).unwrap(),
        b"unstaged after commit"
    );
    assert_eq!(git_text(&remote, &["rev-parse", "main"]), published);
    assert_eq!(repo.prepare("origin").unwrap(), plan);
    let rejected = format!("refs/heads/main {old} refs/heads/main {published}\n");
    assert!(matches!(
        repo.check_push(rejected.as_bytes()),
        Err(foundry_meta::Error::Conflict(_))
    ));
    let approved = format!("refs/heads/main {candidate} refs/heads/main {published}\n");
    repo.check_push(approved.as_bytes()).unwrap();
    git(&remote, &["config", "receive.maxInputSize", "1"]);
    assert!(matches!(
        repo.push_prepared("origin", "main"),
        Err(foundry_meta::Error::Unavailable(_))
    ));
    assert_eq!(git_text(&remote, &["rev-parse", "main"]), published);
    assert_eq!(git_text(&source, &["rev-parse", "HEAD"]), candidate);
    assert_eq!(git_text(&source, &["rev-parse", ":source"]), staged);
    assert!(source.join(".git/foundry/publication.json").exists());
    git(&remote, &["config", "--unset", "receive.maxInputSize"]);
    fs::write(
        source.join(".git/index.lock"),
        format!("foundry-meta publication {candidate}\n"),
    )
    .unwrap();
    repo.push_prepared("origin", "main").unwrap();
    assert_eq!(git_text(&remote, &["rev-parse", "main"]), candidate);
    assert_eq!(git_text(&source, &["rev-parse", "HEAD"]), candidate);
    assert_eq!(git_text(&source, &["rev-parse", ":source"]), staged);
    assert!(!source.join(".git/foundry/publication.json").exists());
}

#[test]
fn agent_annotations_require_the_expected_blob_and_invalidate_after_an_edit() {
    use foundry_meta::{Annotation, AnnotationSource, Error};
    let root = tempdir().unwrap();
    git(root.path(), &["init"]);
    fs::write(root.path().join("file.rs"), b"fn test() {}").unwrap();
    git(root.path(), &["add", "file.rs"]);
    let repo = Repository::open(root.path()).unwrap();
    repo.init().unwrap();
    let record = repo.refresh("file.rs").unwrap();
    let contract = json!({"effects": ["none"]});
    assert!(matches!(
        repo.annotate(
            "file.rs",
            "wrong",
            Annotation::Description(Some("danger")),
            AnnotationSource::Manual
        ),
        Err(Error::Conflict(_))
    ));
    repo.annotate(
        "file.rs",
        &record.content_sha256,
        Annotation::Contract {
            symbol: "test",
            value: Some(&contract),
        },
        AnnotationSource::Inferred {
            extractor_version: "test/1",
            confidence: 0.5,
        },
    )
    .unwrap();
    let saved = repo.get("file.rs", Revision::Index).unwrap();
    assert_eq!(saved.contracts["test"], contract);
    assert_eq!(saved.provenance["contracts/test"]["source"], "inferred");
    fs::write(root.path().join("file.rs"), b"fn changed() {}").unwrap();
    git(root.path(), &["add", "file.rs"]);
    assert_eq!(
        repo.get("file.rs", Revision::Index).unwrap().status,
        "stale"
    );
    assert!(matches!(repo.refresh("file.rs"), Err(Error::Conflict(_))));
    let blob = git_text(root.path(), &["show", ":file.rs"]);
    use sha2::{Digest, Sha256};
    let current = format!("{:x}", Sha256::digest(blob.as_bytes()));
    repo.annotate(
        "file.rs",
        &current,
        Annotation::Contract {
            symbol: "test",
            value: None,
        },
        AnnotationSource::Manual,
    )
    .unwrap();
    assert!(repo.refresh("file.rs").unwrap().contracts.is_empty());
}

#[test]
fn transports_a_byte_encoded_git_path_without_materializing_it() {
    use std::io::Write;
    use std::process::Stdio;
    let root = tempdir().unwrap();
    git(root.path(), &["init"]);
    git(root.path(), &["config", "user.name", "Metadata test"]);
    git(
        root.path(),
        &["config", "user.email", "metadata@example.invalid"],
    );
    git(root.path(), &["config", "commit.gpgSign", "false"]);
    fs::write(root.path().join("input"), b"code").unwrap();
    let blob = git_text(root.path(), &["hash-object", "-w", "input"]);
    let mut index = Command::new("git")
        .current_dir(root.path())
        .args(["update-index", "-z", "--index-info"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = index.stdin.take().unwrap();
    write!(input, "100644 {blob}\t").unwrap();
    input.write_all(b"raw-\xff\0").unwrap();
    drop(input);
    assert!(index.wait().unwrap().success());
    let repo = Repository::open(root.path()).unwrap();
    let name = "//git-bytes/7261772dff";
    repo.init().unwrap();
    repo.set(name, "name", Some(json!("byte path"))).unwrap();
    assert_eq!(repo.sync().unwrap(), 1);
    git(root.path(), &["commit", "-m", "Byte path"]);
    let stored = repo.get(name, Revision::Commit("HEAD")).unwrap();
    assert_eq!(stored.path, name);
    assert_eq!(stored.tags["name"], "byte path");
    assert_eq!(repo.reconcile(name).unwrap(), "skipped");
}

#[test]
fn local_cli_tags_work_without_git_and_leave_source_untouched() {
    let root = tempdir().unwrap();
    fs::write(root.path().join("source"), b"code").unwrap();
    let invoke = |arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_foundry-meta"))
            .current_dir(root.path())
            .env("LOCALAPPDATA", root.path().join("cache"))
            .env("XDG_CACHE_HOME", root.path().join("cache"))
            .env("HOME", root.path().join("home"))
            .args(arguments)
            .output()
            .unwrap()
    };
    let set = invoke(&["local", "set", "source", "hidden", "true"]);
    assert!(
        set.status.success(),
        "{}",
        String::from_utf8_lossy(&set.stderr)
    );
    let get = invoke(&["local", "get", "source"]);
    assert!(
        get.status.success(),
        "{}",
        String::from_utf8_lossy(&get.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&get.stdout).unwrap()["hidden"],
        true
    );
    assert!(
        invoke(&["local", "unset", "source", "hidden"])
            .status
            .success()
    );
    assert!(!root.path().join(".metadata").exists());
    assert_eq!(fs::read(root.path().join("source")).unwrap(), b"code");
}

#[test]
fn prepare_preserves_both_merge_parents_and_rejects_signed_reconstruction() {
    use std::io::Write;
    use std::process::Stdio;
    let root = tempdir().unwrap();
    let source = root.path().join("source");
    let remote = root.path().join("remote.git");
    fs::create_dir(&source).unwrap();
    git(
        root.path(),
        &["init", "--bare", "--initial-branch=main", "remote.git"],
    );
    git(&source, &["init", "--initial-branch=main"]);
    git(&source, &["config", "user.name", "Metadata test"]);
    git(
        &source,
        &["config", "user.email", "metadata@example.invalid"],
    );
    git(&source, &["config", "commit.gpgSign", "false"]);
    git(
        &source,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    fs::write(source.join("base"), b"base").unwrap();
    git(&source, &["add", "base"]);
    git(&source, &["commit", "-m", "Base"]);
    git(&source, &["push", "origin", "main"]);
    git(&source, &["checkout", "-b", "side"]);
    fs::write(source.join("side"), b"side").unwrap();
    git(&source, &["add", "side"]);
    git(&source, &["commit", "-m", "Side"]);
    git(&source, &["checkout", "main"]);
    fs::write(source.join("main"), b"main").unwrap();
    git(&source, &["add", "main"]);
    git(&source, &["commit", "-m", "Main"]);
    git(&source, &["merge", "--no-ff", "side", "-m", "Merge"]);
    git(&source, &["branch", "-d", "side"]);
    let repo = Repository::open(&source).unwrap();
    let merge = git_text(&source, &["rev-parse", "HEAD"]);
    let parents = git_text(&source, &["show", "-s", "--format=%P", &merge]);
    let plan = repo.prepare("origin").unwrap();
    let candidate = plan["candidate_head"].as_str().unwrap();
    let expected: Vec<_> = parents
        .split_ascii_whitespace()
        .map(|parent| plan["replacements"][parent].as_str().unwrap())
        .collect();
    assert_eq!(
        git_text(&source, &["show", "-s", "--format=%P", candidate]),
        expected.join(" ")
    );
    assert_eq!(
        git_text(
            &source,
            &["show", "-s", "--format=%an %ae %at %ct %B", candidate]
        ),
        git_text(
            &source,
            &["show", "-s", "--format=%an %ae %at %ct %B", &merge]
        )
    );

    let original = git_text(&source, &["cat-file", "commit", &merge]);
    let (header, message) = original.split_once("\n\n").unwrap();
    let input =
        format!("{header}\ngpgsig synthetic signature header\n continuation\n\n{message}\n");
    let mut hash = Command::new("git")
        .current_dir(&source)
        .args(["hash-object", "-w", "-t", "commit", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    hash.stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = hash.wait_with_output().unwrap();
    assert!(output.status.success());
    let signed = String::from_utf8(output.stdout).unwrap();
    git(
        &source,
        &["update-ref", "refs/heads/main", signed.trim(), &merge],
    );
    assert!(
        matches!(repo.prepare("origin"), Err(foundry_meta::Error::Conflict(message)) if message.contains("signed commit"))
    );
    assert_eq!(git_text(&source, &["rev-parse", "HEAD"]), signed.trim());
}

#[test]
fn checks_lfs_materialization_against_the_staged_pointer() {
    use sha2::{Digest, Sha256};
    let root = tempdir().unwrap();
    git(root.path(), &["init"]);
    let source = root.path().join("asset.ts");
    let content = b"materialized asset\n";
    let hash = format!("{:x}", Sha256::digest(content));
    fs::write(
        &source,
        format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{hash}\nsize {}\n",
            content.len()
        ),
    )
    .unwrap();
    git(root.path(), &["add", "asset.ts"]);
    fs::write(&source, content).unwrap();
    let repo = Repository::open(root.path()).unwrap();
    repo.init().unwrap();
    assert!(repo.refresh("asset.ts").unwrap().symbols.is_empty());
    assert!(matches!(
        repo.reconcile("asset.ts").unwrap(),
        "projected" | "git-fallback"
    ));
    fs::write(&source, b"dirty file").unwrap();
    assert_eq!(repo.reconcile("asset.ts").unwrap(), "skipped");
}

#[test]
fn extracts_python_from_staging_and_rejects_invalid_source() {
    let root = tempdir().unwrap();
    git(root.path(), &["init"]);
    let fixture = "from __future__ import annotations\nimport os, pkg.sub as sub\nfrom .helpers import helper as run\n\n@decorate\nasync def fetch():\n    return run()\n\nclass Client:\n    def close(self):\n        pass\n\ndef _internal():\n    pass\n";
    fs::write(root.path().join("service.py"), fixture).unwrap();
    fs::write(
        root.path().join("service.pyi"),
        b"def fetch() -> str: ...\n",
    )
    .unwrap();
    git(root.path(), &["add", "service.py", "service.pyi"]);
    fs::write(root.path().join("service.py"), b"def broken(\n").unwrap();

    let repo = Repository::open(root.path()).unwrap();
    repo.init().unwrap();
    let record = repo.refresh("service.py").unwrap();
    assert_eq!(record.language.as_deref(), Some("python"));
    assert_eq!(
        record.imports,
        [
            json!("__future__"),
            json!("os"),
            json!("pkg.sub"),
            json!(".helpers")
        ]
    );
    assert_eq!(record.exports, [json!("fetch"), json!("Client")]);
    assert!(
        record
            .symbols
            .iter()
            .any(|symbol| symbol["name"] == "close")
    );
    let symbols = repo
        .symbol("service.py", "fetch", Revision::Index, true)
        .unwrap();
    assert_eq!(symbols[0]["start_line"], 5);
    assert_eq!(
        symbols[0]["snippet"],
        "@decorate\nasync def fetch():\n    return run()"
    );
    assert_eq!(
        repo.refresh("service.pyi").unwrap().language.as_deref(),
        Some("python")
    );

    git(root.path(), &["add", "service.py"]);
    assert!(matches!(
        repo.refresh("service.py"),
        Err(foundry_meta::Error::Conflict(_))
    ));
    assert_eq!(
        repo.get("service.py", Revision::Index).unwrap().status,
        "stale"
    );
}
