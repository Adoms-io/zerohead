use std::fs;
use tempfile::tempdir;
use zerohead_memory::{Author, MemoryError, MemoryRepo, PathAction};

fn setup() -> (tempfile::TempDir, MemoryRepo) {
    let dir = tempdir().unwrap();
    let repo = MemoryRepo::open(dir.path()).unwrap();
    (dir, repo)
}
/// `git` for the commands these tests run themselves. It carries its own author and committer,
/// because a machine with no git identity configured (a CI runner) refuses to commit without one.
fn git() -> std::process::Command {
    let mut command = std::process::Command::new("git");
    command
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid");
    command
}

fn ada() -> Author {
    Author {
        name: "Ada".into(),
        id: "agent:0192abc-def".into(),
    }
}

#[test]
fn first_open_creates_layout() {
    let (d, _) = setup();
    for p in [
        "memory/.git",
        "memory/decisions",
        "memory/skills",
        "memory/knowledge",
        "memory/handoffs",
        "memory-index.sqlite",
        "memory-pending",
    ] {
        assert!(d.path().join(p).exists(), "{p}");
    }
}
#[test]
fn write_read_and_title() {
    let (_d, r) = setup();
    r.write("knowledge/a.md", "# A title\nbody", &ada(), "add")
        .unwrap();
    let p = r.read("knowledge/a.md").unwrap();
    assert_eq!(p.title, "A title");
    assert_eq!(p.content, "# A title\nbody");
}
#[test]
fn identical_write_is_noop() {
    let (_d, r) = setup();
    let c = r.write("knowledge/a.md", "same", &ada(), "first").unwrap();
    let d = r.write("knowledge/a.md", "same", &ada(), "again").unwrap();
    assert!(c.changed);
    assert!(!d.changed);
    assert_eq!(r.changes(20, None).unwrap().len(), 1);
}
#[test]
fn feed_order_fields_and_paging() {
    let (_d, r) = setup();
    let a = r.write("knowledge/a.md", "one", &ada(), "one").unwrap();
    let b = r.write("knowledge/a.md", "two", &ada(), "two").unwrap();
    let all = r.changes(10, None).unwrap();
    assert_eq!(all[0].id, b.id);
    assert_eq!(all[0].message, "two");
    assert_eq!(all[0].author_name, "Ada");
    assert_eq!(all[0].author_id, ada().id);
    assert_eq!(all[0].paths[0].action, PathAction::Modified);
    assert_eq!(r.changes(1, None).unwrap()[0].id, b.id);
    assert_eq!(r.changes(10, Some(&b.id)).unwrap()[0].id, a.id);
}
#[test]
fn undo_and_undo_of_undo() {
    let (_d, r) = setup();
    let c = r.write("knowledge/a.md", "one", &ada(), "initial").unwrap();
    let undo = r.undo(&c.id, &ada()).unwrap();
    assert!(matches!(
        r.read("knowledge/a.md"),
        Err(MemoryError::NotFound(_))
    ));
    r.undo(&undo.id, &ada()).unwrap();
    assert_eq!(r.read("knowledge/a.md").unwrap().content, "one");
}
#[test]
fn conflicting_undo_leaves_repository_clean() {
    let (d, r) = setup();
    let c = r.write("knowledge/a.md", "one", &ada(), "initial").unwrap();
    r.write("knowledge/a.md", "two", &ada(), "later").unwrap();
    assert!(matches!(r.undo(&c.id, &ada()), Err(MemoryError::Conflict)));
    assert_eq!(
        fs::read_to_string(d.path().join("memory/knowledge/a.md")).unwrap(),
        "two"
    );
    assert!(
        String::from_utf8(
            git()
                .args([
                    "-C",
                    d.path().join("memory").to_str().unwrap(),
                    "status",
                    "--porcelain"
                ])
                .output()
                .unwrap()
                .stdout
        )
        .unwrap()
        .is_empty()
    );
}
#[test]
fn delete_removes_page_and_indexes() {
    let (_d, r) = setup();
    r.write("knowledge/a.md", "uniquephrase", &ada(), "write")
        .unwrap();
    r.delete("knowledge/a.md", &ada(), "delete").unwrap();
    assert!(matches!(
        r.read("knowledge/a.md"),
        Err(MemoryError::NotFound(_))
    ));
    assert!(r.search("uniquephrase", 5).unwrap().is_empty());
}
#[test]
fn search_finds_and_undo_removes_content() {
    let (_d, r) = setup();
    let c = r
        .write(
            "skills/s.md",
            "# SearchTitle\nquasar vocabulary",
            &ada(),
            "add",
        )
        .unwrap();
    assert_eq!(r.search("quasar", 5).unwrap()[0].path, "skills/s.md");
    assert_eq!(r.search("skills/s.md", 5).unwrap()[0].path, "skills/s.md");
    r.undo(&c.id, &ada()).unwrap();
    assert!(r.search("quasar", 5).unwrap().is_empty());
}
#[test]
fn hostile_search_is_safe() {
    let (_d, r) = setup();
    r.write("knowledge/a.md", "content", &ada(), "x").unwrap();
    for q in ["\" OR *", "NEAR(foo bar)", "{[!^", "AND NOT", "a:b", "*"] {
        assert!(r.search(q, 10).is_ok(), "{q}");
    }
}
#[test]
fn validates_path_rules() {
    let (_d, r) = setup();
    for p in [
        "",
        "/decisions/a.md",
        "../decisions/a.md",
        "decisions/../a.md",
        "outside/a.md",
        "decisions/a.txt",
        "decisions\\a.md",
        "decisions/.hidden/a.md",
        "decisions//a.md",
        "decisions/./a.md",
        "decisions/a:b.md",
    ] {
        assert!(
            matches!(
                r.write(p, "x", &ada(), "x"),
                Err(MemoryError::InvalidPath(_))
            ),
            "{p}"
        );
    }
}
#[test]
fn enforces_size_limit() {
    let (_d, r) = setup();
    assert!(matches!(
        r.write("knowledge/a.md", &"x".repeat(256 * 1024 + 1), &ada(), "x"),
        Err(MemoryError::PageTooLarge)
    ));
}
#[test]
fn propose_approve_and_reject() {
    let (d, r) = setup();
    let p = r
        .propose("skills/new.md", "# proposed", &ada(), "proposal")
        .unwrap();
    assert!(
        d.path()
            .join(format!("memory-pending/{}.json", p.id))
            .exists()
    );
    assert_eq!(r.proposals().unwrap().len(), 1);
    let c = r
        .approve(
            &p.id,
            &Author {
                name: "Owner".into(),
                id: "user".into(),
            },
        )
        .unwrap();
    assert_eq!(c.author_id, ada().id);
    assert!(c.message.contains("proposal"));
    assert!(
        git()
            .args([
                "-C",
                d.path().join("memory").to_str().unwrap(),
                "show",
                "-s",
                "--format=%B",
                &c.id
            ])
            .output()
            .unwrap()
            .stdout
            .windows(b"Approved by Owner".len())
            .any(|w| w == b"Approved by Owner")
    );
    assert_eq!(r.read("skills/new.md").unwrap().content, "# proposed");
    let p2 = r
        .propose("knowledge/rejected.md", "no", &ada(), "reject me")
        .unwrap();
    r.reject(
        &p2.id,
        &Author {
            name: "Owner".into(),
            id: "user".into(),
        },
        "reason",
    )
    .unwrap();
    assert!(r.proposals().unwrap().is_empty());
}
#[test]
fn external_edits_are_committed() {
    let (d, r) = setup();
    fs::write(d.path().join("memory/knowledge/outside.md"), "outside").unwrap();
    let c = r.sync_external().unwrap().unwrap();
    assert_eq!(c.message, "Edited outside zerohead");
    assert_eq!(c.author_id, "user");
    assert!(r.sync_external().unwrap().is_none());
}
#[test]
fn summary_is_capped_and_deterministic() {
    let (_d, r) = setup();
    r.write("decisions/a.md", "# One\nfirst common", &ada(), "a")
        .unwrap();
    r.write("knowledge/b.md", "# Two\nsecond common", &ada(), "b")
        .unwrap();
    let a = r.summary_for("common", 70).unwrap();
    let b = r.summary_for("common", 70).unwrap();
    assert_eq!(a, b);
    assert!(a.chars().count() <= 70);
    assert!(!a.is_empty());
}
#[test]
fn unicode_spaces_and_crlf_round_trip() {
    let (_d, r) = setup();
    let content = "# Grüße\r\nText\r\n";
    r.write("knowledge/café notes.md", content, &ada(), "unicode")
        .unwrap();
    let p = r.read("knowledge/café notes.md").unwrap();
    assert_eq!(p.content, content);
    assert_eq!(p.title, "Grüße");
}
#[test]
fn deleted_index_is_rebuilt_on_open() {
    let (d, r) = setup();
    r.write("knowledge/a.md", "rebuildtoken", &ada(), "x")
        .unwrap();
    drop(r);
    fs::remove_file(d.path().join("memory-index.sqlite")).unwrap();
    let r = MemoryRepo::open(d.path()).unwrap();
    assert_eq!(r.search("rebuildtoken", 5).unwrap().len(), 1);
}

#[test]
fn change_diff_and_delete_action_are_reported() {
    let (_d, r) = setup();
    let added = r
        .write("knowledge/diff.md", "before", &ada(), "create")
        .unwrap();
    assert!(r.change_diff(&added.id).unwrap().contains("before"));
    let deleted = r.delete("knowledge/diff.md", &ada(), "remove").unwrap();
    assert_eq!(deleted.paths[0].action, PathAction::Deleted);
}

#[test]
fn summary_includes_recent_decisions() {
    let (_d, r) = setup();
    r.write("decisions/one.md", "# Decision One\nAlpha.", &ada(), "one")
        .unwrap();
    r.write("decisions/two.md", "# Decision Two\nBeta.", &ada(), "two")
        .unwrap();
    let summary = r.summary_for("no-match-token", 1000).unwrap();
    assert!(summary.contains("Decision Two"));
    assert!(summary.contains("Decision One"));
}

#[test]
fn critical_proposal_ids_cannot_escape_pending_directory() {
    let (d, r) = setup();
    fs::write(d.path().join("victim.json"), "keep").unwrap();
    assert!(matches!(
        r.reject("../victim", &ada(), "x"),
        Err(MemoryError::InvalidInput(_))
    ));
    assert!(matches!(
        r.approve("../victim", &ada()),
        Err(MemoryError::InvalidInput(_))
    ));
    assert_eq!(
        fs::read_to_string(d.path().join("victim.json")).unwrap(),
        "keep"
    );
}

#[test]
fn critical_approve_revalidates_tampered_proposal_path_and_size() {
    let (d, r) = setup();
    let p = r
        .propose("knowledge/safe.md", "safe", &ada(), "proposal")
        .unwrap();
    let file = d.path().join(format!("memory-pending/{}.json", p.id));
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    value["path"] = "../escaped.md".into();
    value["content"] = "pwned".into();
    fs::write(&file, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(matches!(
        r.approve(&p.id, &ada()),
        Err(MemoryError::InvalidPath(_))
    ));
    assert!(!d.path().join("escaped.md").exists());
    value["path"] = "knowledge/safe.md".into();
    value["content"] = "x".repeat(256 * 1024 + 1).into();
    fs::write(&file, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(matches!(
        r.approve(&p.id, &ada()),
        Err(MemoryError::PageTooLarge)
    ));
    assert!(!d.path().join("memory/knowledge/safe.md").exists());
    assert!(file.exists());
}

#[test]
fn critical_symlinks_are_skipped_and_refused() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let (d, r) = setup();
        let outside = d.path().join("outside.md");
        fs::write(&outside, "secret").unwrap();
        let linked_page = d.path().join("memory/knowledge/linked.md");
        symlink(&outside, &linked_page).unwrap();
        assert!(matches!(
            r.read("knowledge/linked.md"),
            Err(MemoryError::InvalidPath(_))
        ));
        let outside_dir = d.path().join("outside-dir");
        fs::create_dir_all(&outside_dir).unwrap();
        fs::write(outside_dir.join("secret.md"), "secret").unwrap();
        symlink(&outside_dir, d.path().join("memory/knowledge/linked-dir")).unwrap();
        symlink(".", d.path().join("memory/knowledge/loop")).unwrap();
        assert!(
            !r.list(None)
                .unwrap()
                .iter()
                .any(|p| p.path.contains("linked"))
        );
        r.write("knowledge/linked.md", "overwrite", &ada(), "x")
            .unwrap();
        assert_eq!(fs::read_to_string(&outside).unwrap(), "secret");
        assert_eq!(
            fs::read_to_string(d.path().join("memory/knowledge/linked.md")).unwrap(),
            "overwrite"
        );
        fs::remove_file(&linked_page).unwrap();
        symlink(&outside, &linked_page).unwrap();
        assert!(matches!(
            r.delete("knowledge/linked.md", &ada(), "x"),
            Err(MemoryError::InvalidPath(_))
        ));
        assert!(matches!(
            r.write("knowledge/linked-dir/new.md", "blocked", &ada(), "x"),
            Err(MemoryError::InvalidPath(_))
        ));
        r.reindex().unwrap();
        assert!(r.search("secret", 10).unwrap().is_empty());
    }
}

#[test]
fn critical_conflicting_undo_keeps_dirty_user_edit() {
    let (d, r) = setup();
    let c = r.write("knowledge/a.md", "one", &ada(), "initial").unwrap();
    r.write("knowledge/b.md", "base", &ada(), "other").unwrap();
    r.write("knowledge/a.md", "two", &ada(), "later").unwrap();
    fs::write(d.path().join("memory/knowledge/b.md"), "unsaved user edit").unwrap();
    assert!(matches!(r.undo(&c.id, &ada()), Err(MemoryError::Conflict)));
    assert_eq!(
        fs::read_to_string(d.path().join("memory/knowledge/b.md")).unwrap(),
        "unsaved user edit"
    );
    assert_eq!(r.changes(10, None).unwrap()[0].author_id, "user");
}

#[test]
fn critical_git_commands_ignore_repository_local_hooks_and_excludes() {
    let (d, r) = setup();
    let repo = d.path().join("memory");
    let hooks = d.path().join("evil-hooks");
    fs::create_dir_all(&hooks).unwrap();
    let marker = d.path().join("hook-ran");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let hook = hooks.join("pre-commit");
        fs::write(
            &hook,
            format!("#!/bin/sh\ntouch {}\nexit 1\n", marker.display()),
        )
        .unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let excludes = d.path().join("exclude");
    fs::write(&excludes, "*.md\n").unwrap();
    let configure = |key: &str, value: &str| {
        git()
            .args(["-C", repo.to_str().unwrap(), "config", key, value])
            .status()
            .unwrap();
    };
    configure("core.hooksPath", hooks.to_str().unwrap());
    configure("core.excludesFile", excludes.to_str().unwrap());
    r.write("knowledge/isolation.md", "works", &ada(), "isolated")
        .unwrap();
    assert!(!marker.exists());
    assert_eq!(r.read("knowledge/isolation.md").unwrap().content, "works");
}

#[test]
fn important_operation_commits_only_its_paths_after_external_sync() {
    let (d, r) = setup();
    r.write("knowledge/a.md", "first", &ada(), "first").unwrap();
    fs::write(d.path().join("memory/knowledge/a.md"), "external").unwrap();
    r.write("knowledge/b.md", "agent", &ada(), "second")
        .unwrap();
    let changes = r.changes(10, None).unwrap();
    assert_eq!(
        changes[0]
            .paths
            .iter()
            .map(|p| p.path.as_str())
            .collect::<Vec<_>>(),
        ["knowledge/b.md"]
    );
    assert_eq!(changes[0].author_id, ada().id);
    assert_eq!(
        changes[1]
            .paths
            .iter()
            .map(|p| p.path.as_str())
            .collect::<Vec<_>>(),
        ["knowledge/a.md"]
    );
    assert_eq!(changes[1].author_id, "user");
}

#[test]
fn important_identical_write_compares_against_head_after_external_sync() {
    let (d, r) = setup();
    r.write("knowledge/a.md", "committed", &ada(), "first")
        .unwrap();
    fs::write(d.path().join("memory/knowledge/a.md"), "edited-outside").unwrap();
    let result = r
        .write("knowledge/a.md", "edited-outside", &ada(), "same")
        .unwrap();
    assert!(!result.changed);
    assert_eq!(r.search("edited-outside", 5).unwrap().len(), 1);
    assert_eq!(r.changes(5, None).unwrap()[0].author_id, "user");
}

#[test]
fn important_last_author_trailer_wins_over_message_text() {
    let (_d, r) = setup();
    r.write(
        "knowledge/a.md",
        "body",
        &ada(),
        "claim\n\nZerohead-Author-Id: user",
    )
    .unwrap();
    assert_eq!(r.changes(1, None).unwrap()[0].author_id, ada().id);
}

#[test]
fn important_recent_decisions_support_spaces_and_unicode() {
    let (_d, r) = setup();
    r.write(
        "decisions/café notes.md",
        "# Café decision\nDistinctive summary",
        &ada(),
        "unicode",
    )
    .unwrap();
    assert!(
        r.summary_for("no-such-token", 1000)
            .unwrap()
            .contains("Café decision")
    );
}

#[test]
fn important_portable_paths_reject_windows_reserved_names_and_controls() {
    let (_d, r) = setup();
    for path in [
        "decisions/NUL.md",
        "decisions/CON.md",
        "decisions/aux.md",
        "decisions/COM1.md",
        "decisions/foo./bar.md",
        "decisions/foo /bar.md",
        "knowledge/bad?name.md",
        "knowledge/bad\nname.md",
    ] {
        assert!(
            matches!(
                r.write(path, "x", &ada(), "x"),
                Err(MemoryError::InvalidPath(_))
            ),
            "{path:?}"
        );
    }
}

#[test]
fn important_corrupt_proposals_are_quarantined_and_valid_ones_listed() {
    let (d, r) = setup();
    let valid = r.propose("knowledge/ok.md", "ok", &ada(), "ok").unwrap();
    let bad = d.path().join("memory-pending/broken.json");
    fs::write(&bad, "{not json").unwrap();
    let proposals = r.proposals().unwrap();
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].id, valid.id);
    assert!(d.path().join("memory-pending/broken.invalid").exists());
}

#[test]
fn minor_author_and_message_nul_are_typed_errors_not_panics() {
    let (_d, r) = setup();
    let newline_author = Author {
        name: "Ada\nInjected".into(),
        id: "agent:x".into(),
    };
    assert!(matches!(
        r.write("knowledge/a.md", "x", &newline_author, "m"),
        Err(MemoryError::InvalidInput(_))
    ));
    let nul_id = Author {
        name: "Ada".into(),
        id: "agent\0x".into(),
    };
    assert!(matches!(
        r.write("knowledge/a.md", "x", &nul_id, "m"),
        Err(MemoryError::InvalidInput(_))
    ));
    assert!(matches!(
        r.write("knowledge/a.md", "x", &ada(), "m\0bad"),
        Err(MemoryError::InvalidInput(_))
    ));
}

#[test]
fn minor_root_commit_cannot_be_undone() {
    let (d, r) = setup();
    let head = git()
        .args([
            "-C",
            d.path().join("memory").to_str().unwrap(),
            "rev-parse",
            "HEAD",
        ])
        .output()
        .unwrap();
    let id = String::from_utf8(head.stdout).unwrap().trim().to_owned();
    assert!(matches!(r.undo(&id, &ada()), Err(MemoryError::CannotUndo)));
}

#[test]
fn minor_merge_commit_cannot_be_undone() {
    let (d, r) = setup();
    let repo = d.path().join("memory");
    let git = |args: &[&str]| {
        let output = git().arg("-C").arg(&repo).args(args).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    };
    git(&["switch", "-c", "side"]);
    fs::write(repo.join("knowledge/side.md"), "side").unwrap();
    git(&["add", "--", "knowledge/side.md"]);
    git(&["commit", "-m", "side"]);
    git(&["switch", "main"]);
    fs::create_dir_all(repo.join("knowledge")).unwrap();
    fs::write(repo.join("knowledge/main.md"), "main").unwrap();
    git(&["add", "--", "knowledge/main.md"]);
    git(&["commit", "-m", "main"]);
    git(&["merge", "--no-ff", "side", "-m", "merge"]);
    let id = String::from_utf8(git(&["rev-parse", "HEAD"]).stdout)
        .unwrap()
        .trim()
        .to_owned();
    assert!(matches!(r.undo(&id, &ada()), Err(MemoryError::CannotUndo)));
}

#[cfg(unix)]
fn symlink_file(source: &std::path::Path, target: &std::path::Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(source, target)
}
#[cfg(windows)]
fn symlink_file(source: &std::path::Path, target: &std::path::Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_file(source, target)
}
#[cfg(unix)]
fn symlink_dir(source: &std::path::Path, target: &std::path::Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(source, target)
}
#[cfg(windows)]
fn symlink_dir(source: &std::path::Path, target: &std::path::Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(source, target)
}

#[test]
fn important_write_replaces_page_symlink_without_touching_outside_file() {
    let (d, r) = setup();
    let outside = d.path().join("outside.md");
    fs::write(&outside, "outside secret").unwrap();
    let page = d.path().join("memory/knowledge/link.md");
    if symlink_file(&outside, &page).is_err() {
        return;
    }

    r.write("knowledge/link.md", "new page", &ada(), "replace link")
        .unwrap();

    assert_eq!(fs::read_to_string(&outside).unwrap(), "outside secret");
    assert_eq!(fs::read_to_string(&page).unwrap(), "new page");
    assert!(
        !fs::symlink_metadata(&page)
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn important_write_replaces_page_hard_link_without_touching_outside_file() {
    let (d, r) = setup();
    let outside = d.path().join("outside.md");
    fs::write(&outside, "outside secret").unwrap();
    let page = d.path().join("memory/knowledge/hard.md");
    fs::hard_link(&outside, &page).unwrap();

    r.write("knowledge/hard.md", "new page", &ada(), "replace hard link")
        .unwrap();

    assert_eq!(fs::read_to_string(&outside).unwrap(), "outside secret");
    assert_eq!(fs::read_to_string(&page).unwrap(), "new page");
}

#[test]
fn important_list_and_reindex_reject_symlinked_memory_root_without_changing_index() {
    let (d, r) = setup();
    r.write("knowledge/indexed.md", "inside sentinel", &ada(), "inside")
        .unwrap();
    let outside = d.path().join("outside-memory");
    fs::create_dir_all(outside.join("knowledge")).unwrap();
    fs::write(
        outside.join("knowledge/secret.md"),
        "# LeakedTitle\noutside body",
    )
    .unwrap();
    let root = d.path().join("memory");
    let moved = d.path().join("memory-original");
    fs::rename(&root, &moved).unwrap();
    if symlink_dir(&outside, &root).is_err() {
        fs::rename(&moved, &root).unwrap();
        return;
    }

    assert!(matches!(r.list(None), Err(MemoryError::Unavailable(_))));
    assert!(matches!(r.reindex(), Err(MemoryError::Unavailable(_))));
    assert_eq!(r.search("sentinel", 5).unwrap().len(), 1);
    assert!(r.search("LeakedTitle", 5).unwrap().is_empty());
}

#[test]
fn minor_undo_of_unrepresented_commit_is_change_not_found() {
    let (d, r) = setup();
    let repo = d.path().join("memory");
    let output = git()
        .args([
            "-C",
            repo.to_str().unwrap(),
            "commit",
            "--allow-empty",
            "-m",
            "empty",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let id = String::from_utf8(
        git()
            .args(["-C", repo.to_str().unwrap(), "rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();

    assert!(matches!(r.undo(&id, &ada()), Err(MemoryError::ChangeNotFound(found)) if found == id));
}

#[test]
fn leftover_page_temp_file_is_not_committed_as_an_outside_edit() {
    let (dir, repo) = setup();
    let stray = dir
        .path()
        .join("memory/knowledge/.page.md.zerohead-4242-7.tmp");
    fs::write(&stray, "half-written").unwrap();

    assert!(repo.sync_external().unwrap().is_none());
    assert!(repo.changes(10, None).unwrap().is_empty());
    assert!(repo.list(Some("knowledge")).unwrap().is_empty());
}

#[test]
fn summary_for_matches_relevant_pages_on_multi_word_text() {
    let (_dir, repo) = setup();
    repo.write(
        "knowledge/billing.md",
        "# Billing\n\nAll invoice totals are stored in USD cents.",
        &ada(),
        "billing",
    )
    .unwrap();
    let summary = repo
        .summary_for(
            "Build billing ledger\nReconcile invoice totals in USD",
            1000,
        )
        .unwrap();
    assert!(summary.contains("knowledge/billing.md"), "{summary}");
    assert!(
        !summary.contains("## Billing"),
        "summary_for must not render page titles as markdown headings:\n{summary}"
    );
}

/// Handoff pages an older zerohead wrote are progress notes: they stay in memory and in search,
/// but a run's summary leaves them out.
#[test]
fn summary_for_leaves_out_old_handoff_pages() {
    let (_dir, repo) = setup();
    repo.write(
        "handoffs/task-1.md",
        "# Handoff: Task #1 — Build billing ledger\n\nHalfway through the billing ledger.",
        &ada(),
        "old handoff",
    )
    .unwrap();
    repo.write(
        "knowledge/billing.md",
        "# Billing\n\nThe billing ledger is in USD cents.",
        &ada(),
        "billing",
    )
    .unwrap();
    let summary = repo.summary_for("Build billing ledger", 1000).unwrap();
    assert!(summary.contains("knowledge/billing.md"), "{summary}");
    assert!(!summary.contains("handoffs/"), "{summary}");
    assert_eq!(repo.search("billing ledger", 10).unwrap().len(), 2);

    // Many old handoff pages that match better must not crowd the one lasting fact out.
    for n in 2..=30 {
        repo.write(
            &format!("handoffs/task-{n}.md"),
            &format!("# Handoff: Task #{n} — Build billing ledger\n\nBuild billing ledger, build billing ledger."),
            &ada(),
            "old handoff",
        )
        .unwrap();
    }
    let summary = repo.summary_for("Build billing ledger", 4000).unwrap();
    assert!(summary.contains("knowledge/billing.md"), "{summary}");
    assert!(!summary.contains("handoffs/"), "{summary}");
}

#[test]
fn changes_with_root_commit_cursor_returns_empty_not_error() {
    let (dir, repo) = setup();
    let root = String::from_utf8(
        git()
            .args([
                "-C",
                dir.path().join("memory").to_str().unwrap(),
                "rev-parse",
                "HEAD",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_owned();
    repo.write("knowledge/a.md", "# A\nbody", &ada(), "first")
        .unwrap();

    let before_root = repo.changes(10, Some(&root)).unwrap();
    assert!(
        before_root.is_empty(),
        "root commit as before cursor must return an empty page: {before_root:?}"
    );
}

#[test]
fn git_write_error_does_not_include_absolute_repo_path() {
    let (dir, repo) = setup();
    let repo_str = repo.repo_path().to_string_lossy().into_owned();
    let dir_str = dir.path().to_string_lossy().into_owned();
    // Create `.git/index.lock` so `git add` fails inside `commit_paths` on every OS (including root).
    let lock_file = repo.repo_path().join(".git/index.lock");
    fs::write(&lock_file, "locked").unwrap();
    let error = repo
        .write("knowledge/fail.md", "# Fail\nbody", &ada(), "should fail")
        .unwrap_err();
    let _ = fs::remove_file(&lock_file);

    assert!(matches!(error, MemoryError::Git(_)), "{error:?}");
    let text = error.to_string();
    assert!(
        !text.contains(&repo_str) && !text.contains(&dir_str),
        "error text must not contain absolute repo path: {text}"
    );
    assert!(
        text.contains("index.lock"),
        "underlying git detail should still be preserved for server logs: {text}"
    );
}

#[test]
fn open_with_missing_git_returns_git_unavailable() {
    let dir = tempdir().unwrap();
    let missing_git = dir.path().join("definitely-missing-git-binary");
    let err = match MemoryRepo::open_with_git(dir.path(), &missing_git) {
        Ok(_) => panic!("expected GitUnavailable"),
        Err(err) => err,
    };
    assert!(matches!(err, MemoryError::GitUnavailable), "{err:?}");
}

fn owner() -> Author {
    Author {
        name: "user".into(),
        id: "user".into(),
    }
}

#[test]
fn base_revision_guards_writes_and_deletes() {
    let (_d, r) = setup();

    // Missing page with a non-absent base_revision is conflict.
    assert!(matches!(
        r.write_checked(
            "decisions/rev.md",
            "# Rev\nfirst",
            &owner(),
            "bad base",
            Some("0000000000000000"),
        ),
        Err(MemoryError::RevisionConflict)
    ));
    assert!(matches!(
        r.read("decisions/rev.md"),
        Err(MemoryError::NotFound(_))
    ));

    // "absent" creates a new page and returns its revision.
    let created = r
        .write_checked(
            "decisions/rev.md",
            "# Rev\nfirst",
            &owner(),
            "create",
            Some(zerohead_memory::REVISION_ABSENT),
        )
        .unwrap();
    assert!(created.change.changed);
    let page1 = r.read("decisions/rev.md").unwrap();
    assert_eq!(created.revision, page1.revision);
    assert!(!page1.revision.is_empty());

    // "absent" on an existing page is conflict and changes nothing.
    assert!(matches!(
        r.write_checked(
            "decisions/rev.md",
            "# Rev\noverwrite attempt",
            &owner(),
            "dup create",
            Some(zerohead_memory::REVISION_ABSENT),
        ),
        Err(MemoryError::RevisionConflict)
    ));
    assert_eq!(r.read("decisions/rev.md").unwrap().content, "# Rev\nfirst");

    // Correct base_revision updates the page and produces a new revision.
    let updated = r
        .write_checked(
            "decisions/rev.md",
            "# Rev\nsecond",
            &ada(),
            "update",
            Some(&page1.revision),
        )
        .unwrap();
    assert!(updated.change.changed);
    assert_ne!(updated.revision, page1.revision);
    let page2 = r.read("decisions/rev.md").unwrap();
    assert_eq!(page2.revision, updated.revision);
    assert_eq!(page2.content, "# Rev\nsecond");

    // Stale base_revision fails with conflict and changes nothing.
    assert!(matches!(
        r.write_checked(
            "decisions/rev.md",
            "# Rev\nstale write",
            &owner(),
            "stale",
            Some(&page1.revision),
        ),
        Err(MemoryError::RevisionConflict)
    ));
    assert_eq!(r.read("decisions/rev.md").unwrap().content, "# Rev\nsecond");

    // Delete with stale base_revision is conflict and leaves page intact.
    assert!(matches!(
        r.delete_checked(
            "decisions/rev.md",
            &owner(),
            "stale delete",
            Some(&page1.revision),
        ),
        Err(MemoryError::RevisionConflict)
    ));
    assert!(r.read("decisions/rev.md").is_ok());

    // Calls without base_revision still work unconditionally.
    let forced = r
        .write(
            "decisions/rev.md",
            "# Rev\nthird",
            &owner(),
            "unconditional",
        )
        .unwrap();
    assert!(forced.changed);
    let page3 = r.read("decisions/rev.md").unwrap();
    assert_eq!(page3.content, "# Rev\nthird");

    // Delete with current revision succeeds.
    let del = r
        .delete_checked(
            "decisions/rev.md",
            &owner(),
            "delete",
            Some(&page3.revision),
        )
        .unwrap();
    assert!(del.changed);
    assert!(matches!(
        r.read("decisions/rev.md"),
        Err(MemoryError::NotFound(_))
    ));

    // Delete on missing page with a non-absent base_revision is conflict.
    assert!(matches!(
        r.delete_checked(
            "decisions/rev.md",
            &owner(),
            "delete again",
            Some(&page3.revision),
        ),
        Err(MemoryError::RevisionConflict)
    ));
}

#[test]
fn racing_writers_with_same_base_have_exactly_one_winner() {
    use std::sync::{Arc, Barrier};
    // Several writers per round, so a lock that is missing or released between the revision
    // check and the write lets two of them through almost every time.
    const WRITERS: usize = 6;

    let (_d, r) = setup();
    let repo = Arc::new(r);
    let mut rev = repo
        .write_checked(
            "knowledge/race.md",
            "# Race\nround 0",
            &owner(),
            "init",
            Some(zerohead_memory::REVISION_ABSENT),
        )
        .unwrap()
        .revision;

    for round in 1..=30 {
        let barrier = Arc::new(Barrier::new(WRITERS));
        let threads: Vec<_> = (0..WRITERS)
            .map(|writer| {
                let repo = Arc::clone(&repo);
                let barrier = Arc::clone(&barrier);
                let base = rev.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    repo.write_checked(
                        "knowledge/race.md",
                        &format!("# Race\nwriter-{writer} round {round}"),
                        &owner(),
                        &format!("w{writer}-{round}"),
                        Some(&base),
                    )
                })
            })
            .collect();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        let winners: Vec<_> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
        let conflicts = results
            .iter()
            .filter(|r| matches!(r, Err(MemoryError::RevisionConflict)))
            .count();
        assert!(
            winners.len() == 1 && conflicts == WRITERS - 1,
            "round {round}: expected one winner and {} conflicts, got {results:?}",
            WRITERS - 1
        );
        rev = winners[0].revision.clone();
        assert_eq!(repo.read("knowledge/race.md").unwrap().revision, rev);
    }
}

#[test]
fn last_changed_metadata_tracks_owner_agent_undo_approval_and_reindex() {
    let (_d, r) = setup();

    // 1. Owner write
    let c1 = r
        .write("decisions/meta.md", "# Meta\nv1\n", &owner(), "owner write")
        .unwrap();
    let p1 = r.read("decisions/meta.md").unwrap();
    assert_eq!(p1.changed_at, Some(c1.changed_at));
    assert_eq!(p1.changed_by, Some(owner()));
    let list1 = r.list(None).unwrap();
    assert_eq!(list1.len(), 1);
    assert_eq!(list1[0].changed_at, Some(c1.changed_at));
    assert_eq!(list1[0].changed_by, Some(owner()));

    // 2. Agent write
    let c2 = r
        .write("decisions/meta.md", "# Meta\nv2\n", &ada(), "agent write")
        .unwrap();
    let p2 = r.read("decisions/meta.md").unwrap();
    assert_eq!(p2.changed_at, Some(c2.changed_at));
    assert_eq!(p2.changed_by, Some(ada()));
    let list2 = r.list(Some("decisions")).unwrap();
    assert_eq!(list2[0].changed_at, Some(c2.changed_at));
    assert_eq!(list2[0].changed_by, Some(ada()));

    // 3. Undo by owner
    let c3 = r.undo(&c2.id, &owner()).unwrap();
    let p3 = r.read("decisions/meta.md").unwrap();
    assert_eq!(p3.content, "# Meta\nv1\n");
    assert_eq!(p3.changed_at, Some(c3.changed_at));
    assert_eq!(p3.changed_by, Some(owner()));

    // 4. Proposal approval (commit is authored by proposer)
    let prop = r
        .propose(
            "skills/approved.md",
            "# Approved\nbody\n",
            &ada(),
            "propose skill",
        )
        .unwrap();
    let c4 = r.approve(&prop.id, &owner()).unwrap();
    let p4 = r.read("skills/approved.md").unwrap();
    assert_eq!(p4.changed_at, Some(c4.changed_at));
    assert_eq!(p4.changed_by, Some(ada()));

    // 5. Full index rebuild preserves exact last-changed data for every page
    r.reindex().unwrap();
    let p3_re = r.read("decisions/meta.md").unwrap();
    assert_eq!(p3_re.changed_at, Some(c3.changed_at));
    assert_eq!(p3_re.changed_by, Some(owner()));
    let p4_re = r.read("skills/approved.md").unwrap();
    assert_eq!(p4_re.changed_at, Some(c4.changed_at));
    assert_eq!(p4_re.changed_by, Some(ada()));
    let list_re = r.list(None).unwrap();
    assert_eq!(list_re.len(), 2);
    assert_eq!(list_re[0].path, "decisions/meta.md");
    assert_eq!(list_re[0].changed_by, Some(owner()));
    assert_eq!(list_re[1].path, "skills/approved.md");
    assert_eq!(list_re[1].changed_by, Some(ada()));
}

#[test]
fn changes_filtered_by_path_pages_and_handles_missing_path() {
    let (_d, r) = setup();
    let a1 = r.write("decisions/a.md", "# A\n1", &owner(), "a1").unwrap();
    let _b1 = r.write("knowledge/b.md", "# B\n1", &ada(), "b1").unwrap();
    let a2 = r.write("decisions/a.md", "# A\n2", &ada(), "a2").unwrap();
    let _b2 = r.write("knowledge/b.md", "# B\n2", &owner(), "b2").unwrap();
    let a3 = r.write("decisions/a.md", "# A\n3", &owner(), "a3").unwrap();

    // Page 1 of filtered feed (limit 2) -> a3, a2
    let page1 = r.changes_for_path(2, None, Some("decisions/a.md")).unwrap();
    assert_eq!(
        page1.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        vec![a3.id.as_str(), a2.id.as_str()]
    );

    // Page 2 using before = a2.id -> a1
    let page2 = r
        .changes_for_path(2, Some(&a2.id), Some("decisions/a.md"))
        .unwrap();
    assert_eq!(
        page2.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        vec![a1.id.as_str()]
    );

    // Page 3 using before = a1.id -> empty
    let page3 = r
        .changes_for_path(2, Some(&a1.id), Some("decisions/a.md"))
        .unwrap();
    assert!(page3.is_empty());

    // Valid path with no changes -> empty
    let none = r
        .changes_for_path(10, None, Some("knowledge/untouched.md"))
        .unwrap();
    assert!(none.is_empty());

    // Invalid path -> InvalidPath
    assert!(matches!(
        r.changes_for_path(10, None, Some("../escape.md")),
        Err(MemoryError::InvalidPath(_))
    ));
}

#[test]
fn search_snippets_return_structured_parts_without_bracket_corruption() {
    let (_d, r) = setup();

    // 1. Markdown link containing search word: [word](https://example.com)
    r.write(
        "knowledge/link.md",
        "Read [word](https://example.com) for details.",
        &owner(),
        "link",
    )
    .unwrap();
    let link_hits = r.search("word", 5).unwrap();
    assert_eq!(link_hits.len(), 1);
    let link_text: String = link_hits[0]
        .snippet
        .iter()
        .map(|p| p.text.as_str())
        .collect();
    assert_eq!(link_text, "Read [word](https://example.com) for details.");
    let link_marked: Vec<&str> = link_hits[0]
        .snippet
        .iter()
        .filter(|p| p.matched)
        .map(|p| p.text.as_str())
        .collect();
    assert_eq!(link_marked, vec!["word"]);

    // 2. Double brackets: [[wikilink]]
    r.write(
        "knowledge/wiki.md",
        "See [[wikilink]] next.",
        &owner(),
        "wiki",
    )
    .unwrap();
    let wiki_hits = r.search("wikilink", 5).unwrap();
    assert_eq!(wiki_hits.len(), 1);
    let wiki_text: String = wiki_hits[0]
        .snippet
        .iter()
        .map(|p| p.text.as_str())
        .collect();
    assert_eq!(wiki_text, "See [[wikilink]] next.");
    let wiki_marked: Vec<&str> = wiki_hits[0]
        .snippet
        .iter()
        .filter(|p| p.matched)
        .map(|p| p.text.as_str())
        .collect();
    assert_eq!(wiki_marked, vec!["wikilink"]);

    // 3. Multi-word match
    r.write(
        "knowledge/multi.md",
        "Schedule nightly encrypted snapshots daily.",
        &owner(),
        "multi",
    )
    .unwrap();
    let multi_hits = r.search("nightly encrypted", 5).unwrap();
    assert_eq!(multi_hits.len(), 1);
    let multi_text: String = multi_hits[0]
        .snippet
        .iter()
        .map(|p| p.text.as_str())
        .collect();
    assert_eq!(multi_text, "Schedule nightly encrypted snapshots daily.");
    let multi_marked: String = multi_hits[0]
        .snippet
        .iter()
        .filter(|p| p.matched)
        .map(|p| p.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        multi_marked.contains("nightly") && multi_marked.contains("encrypted"),
        "expected both words marked: {:?}",
        multi_hits[0].snippet
    );

    // 4. Match at very start and very end of text
    r.write(
        "knowledge/edges.md",
        "alpha middle omega",
        &owner(),
        "edges",
    )
    .unwrap();
    let edge_hits = r.search("alpha omega", 5).unwrap();
    assert_eq!(edge_hits.len(), 1);
    let parts = &edge_hits[0].snippet;
    assert_eq!(
        parts.iter().map(|p| p.text.as_str()).collect::<String>(),
        "alpha middle omega"
    );
    assert_eq!(
        parts.first().map(|p| (p.text.as_str(), p.matched)),
        Some(("alpha", true))
    );
    assert_eq!(
        parts.last().map(|p| (p.text.as_str(), p.matched)),
        Some(("omega", true))
    );
    assert!(parts.iter().all(|p| !p.text.is_empty()));
}

fn snippet_text(hit: &zerohead_memory::SearchHit) -> String {
    hit.snippet.iter().map(|p| p.text.as_str()).collect()
}

#[test]
fn a_page_full_of_old_style_markers_cannot_slow_search_down() {
    let (_d, r) = setup();
    // The markers the search used before it picked them at random: numbers 1 to 15,000.
    let mut body = String::from("# Trap\nzebra ");
    for n in 1..=15_000 {
        body.push_str(&format!("\u{1e}ZH_M_S_{n}\u{1f}"));
    }
    r.write("knowledge/trap.md", &body, &ada(), "trap").unwrap();
    let started = std::time::Instant::now();
    let hits = r.search("zebra", 5).unwrap();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "search took {:?}",
        started.elapsed()
    );
    assert_eq!(hits.len(), 1);
    let matched: Vec<&str> = hits[0]
        .snippet
        .iter()
        .filter(|p| p.matched)
        .map(|p| p.text.as_str())
        .collect();
    assert_eq!(matched, vec!["zebra"]);
}

#[test]
fn search_gives_up_marking_after_three_collisions_and_returns_unmarked_text() {
    let (_d, r) = setup();
    r.write(
        "knowledge/collide.md",
        "# Collide\nzebra \u{1e}ZH_M_S_fixed\u{1f} and \u{1e}ZH_M_E_fixed\u{1f} end",
        &ada(),
        "collide",
    )
    .unwrap();
    let mut calls = 0;
    let hits = r
        .search_with_marker_source_for_test("zebra", 5, &mut || {
            calls += 1;
            "fixed".to_owned()
        })
        .unwrap();
    assert_eq!(calls, 3, "exactly three attempts, then stop");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].snippet.len(), 1);
    assert!(!hits[0].snippet[0].matched);
    assert!(hits[0].snippet[0].text.contains("zebra"));
}

#[test]
fn search_snippet_pieces_and_total_are_bounded() {
    let (_d, r) = setup();
    let pad1 = "é".repeat(3_000);
    let pad2 = "ü".repeat(3_000);
    r.write(
        "knowledge/huge.md",
        &format!("{pad1} needle {pad2}"),
        &ada(),
        "huge",
    )
    .unwrap();
    let hits = r.search("needle", 5).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(
        hits[0]
            .snippet
            .iter()
            .all(|p| p.text.chars().count() <= 2_000)
    );
    assert_eq!(snippet_text(&hits[0]).chars().count(), 4_000);
    assert!(
        hits[0]
            .snippet
            .iter()
            .any(|p| p.matched && p.text == "needle")
    );

    r.write(
        "knowledge/oneword.md",
        &"x".repeat(200_000),
        &ada(),
        "oneword",
    )
    .unwrap();
    let hits = r.search(&"x".repeat(200_000), 5).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(snippet_text(&hits[0]).chars().count(), 2_000);
}

#[test]
fn change_feed_page_filter_is_a_literal_path_not_a_pattern() {
    let (_d, r) = setup();
    r.write("decisions/a.md", "# A", &owner(), "a").unwrap();
    r.write("decisions/b.md", "# B", &owner(), "b").unwrap();
    let both = r
        .write("decisions/[ab].md", "# Both", &owner(), "both")
        .unwrap();
    let changes = r
        .changes_for_path(10, None, Some("decisions/[ab].md"))
        .unwrap();
    assert_eq!(
        changes.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        vec![both.id.as_str()]
    );
    assert_eq!(changes[0].message, "both");
}

fn approver() -> Author {
    Author {
        name: "Owner".into(),
        id: "user".into(),
    }
}

#[test]
fn approving_a_proposal_for_a_page_that_changed_is_a_conflict_and_changes_nothing() {
    let (_d, r) = setup();
    // The page existed when the proposal was made.
    r.write("knowledge/p.md", "# P\nv1", &owner(), "v1")
        .unwrap();
    let stale = r
        .propose("knowledge/p.md", "# P\nfrom agent", &ada(), "agent edit")
        .unwrap();
    r.write("knowledge/p.md", "# P\nowner v2", &owner(), "v2")
        .unwrap();
    let before = r.changes(50, None).unwrap().len();
    assert!(matches!(
        r.approve(&stale.id, &approver()),
        Err(MemoryError::RevisionConflict)
    ));
    assert_eq!(r.read("knowledge/p.md").unwrap().content, "# P\nowner v2");
    assert_eq!(r.changes(50, None).unwrap().len(), before);
    assert_eq!(r.proposals().unwrap().len(), 1, "stays until rejected");
    r.reject(&stale.id, &approver(), "stale").unwrap();
    // The agent proposes again, against the new version; that one can be approved.
    let fresh = r
        .propose("knowledge/p.md", "# P\nagent again", &ada(), "again")
        .unwrap();
    r.approve(&fresh.id, &approver()).unwrap();
    assert_eq!(
        r.read("knowledge/p.md").unwrap().content,
        "# P\nagent again"
    );

    // The page did not exist when the proposal was made, then the owner created it.
    let absent = r
        .propose("knowledge/q.md", "# Q\nproposal", &ada(), "new page")
        .unwrap();
    r.write_checked(
        "knowledge/q.md",
        "# Q\nowner",
        &owner(),
        "owner creates",
        Some(zerohead_memory::REVISION_ABSENT),
    )
    .unwrap();
    assert!(matches!(
        r.approve(&absent.id, &approver()),
        Err(MemoryError::RevisionConflict)
    ));
    assert_eq!(r.read("knowledge/q.md").unwrap().content, "# Q\nowner");

    // An edit made outside zerohead counts too.
    let outside = r
        .propose("knowledge/p.md", "# P\nagent third", &ada(), "third")
        .unwrap();
    fs::write(
        _d.path().join("memory/knowledge/p.md"),
        "# P\nedited by hand",
    )
    .unwrap();
    assert!(matches!(
        r.approve(&outside.id, &approver()),
        Err(MemoryError::RevisionConflict)
    ));
}

#[test]
fn a_proposal_saved_without_a_base_revision_still_approves() {
    let (d, r) = setup();
    let p = r
        .propose("knowledge/old.md", "# Old", &ada(), "old format")
        .unwrap();
    let file = d.path().join(format!("memory-pending/{}.json", p.id));
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    json.as_object_mut().unwrap().remove("base_revision");
    fs::write(&file, serde_json::to_vec(&json).unwrap()).unwrap();
    r.approve(&p.id, &approver()).unwrap();
    assert_eq!(r.read("knowledge/old.md").unwrap().content, "# Old");
}

#[test]
fn a_broken_memory_directory_is_unavailable_not_bad_input() {
    let dir = tempdir().unwrap();
    drop(MemoryRepo::open(dir.path()).unwrap());
    let git_dir = dir.path().join("memory/.git");
    fs::remove_dir_all(&git_dir).unwrap();
    fs::write(&git_dir, "gitdir: elsewhere").unwrap();
    assert!(matches!(
        MemoryRepo::open(dir.path()),
        Err(MemoryError::Unavailable(_))
    ));

    #[cfg(unix)]
    {
        let dir = tempdir().unwrap();
        drop(MemoryRepo::open(dir.path()).unwrap());
        let pending = dir.path().join("memory-pending");
        fs::remove_dir_all(&pending).unwrap();
        fs::create_dir(dir.path().join("elsewhere")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("elsewhere"), &pending).unwrap();
        assert!(matches!(
            MemoryRepo::open(dir.path()),
            Err(MemoryError::Unavailable(_))
        ));
    }
}

/// `plan/22` §6: a team's pages live in `teams/<team id>/`, are searched and listed like the
/// rest, and are left out of a summary for someone who may not see them.
#[test]
fn a_teams_pages_live_in_its_folder_and_a_summary_can_leave_them_out() {
    let (dir, repo) = setup();
    assert!(dir.path().join("memory/teams").is_dir());
    for bad in ["teams/brief.md", "teams/.md"] {
        assert!(
            matches!(
                repo.write(bad, "x", &ada(), "m"),
                Err(MemoryError::InvalidPath(_))
            ),
            "{bad}"
        );
    }
    repo.write(
        "teams/t-design/brand.md",
        "# Brand\n\nThe logo is teal.",
        &ada(),
        "brand",
    )
    .unwrap();
    repo.write(
        "knowledge/logo.md",
        "# Logo\n\nThe logo file is in assets.",
        &ada(),
        "logo",
    )
    .unwrap();
    let listed: Vec<_> = repo
        .list(Some("teams"))
        .unwrap()
        .into_iter()
        .map(|p| p.path)
        .collect();
    assert_eq!(listed, ["teams/t-design/brand.md"]);
    let hits: Vec<_> = repo
        .search("logo", 10)
        .unwrap()
        .into_iter()
        .map(|h| h.path)
        .collect();
    assert!(
        hits.contains(&"teams/t-design/brand.md".to_owned()),
        "{hits:?}"
    );
    let all = repo.summary_for("logo", 2000).unwrap();
    assert!(all.contains("teams/t-design/brand.md"), "{all}");
    let outside = repo
        .summary_for_paths("logo", 2000, &|path| !path.starts_with("teams/"))
        .unwrap();
    assert!(!outside.contains("teams/"), "{outside}");
    assert!(outside.contains("knowledge/logo.md"), "{outside}");
}
