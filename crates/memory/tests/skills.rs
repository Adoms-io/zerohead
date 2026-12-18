use std::fs;

use zerohead_memory::{
    Author, MemoryRepo, SkillAppliesTo, SkillFrontmatter, render_skill_document,
};

fn user() -> Author {
    Author {
        name: "Owner".into(),
        id: "user".into(),
    }
}

#[test]
fn indexes_company_team_and_skill_md_skills_and_excludes_from_summary() {
    let dir = tempfile::tempdir().unwrap();
    let repo = MemoryRepo::open(dir.path()).unwrap();

    let company_skill = render_skill_document(
        &SkillFrontmatter {
            name: Some("Cold outreach follow-up".into()),
            description: Some("Draft follow-up emails for warm sponsors".into()),
            when_to_use: Some("When drafting or sending sponsor outreach emails".into()),
            triggers: vec!["cold email".into(), "sponsor outreach".into()],
            applies_to: SkillAppliesTo::All,
            required_connectors: vec!["gmail".into()],
            ..Default::default()
        },
        "# Cold outreach follow-up\n\nKeep the first follow-up under 120 words.\n",
    )
    .unwrap();

    repo.write(
        "skills/cold-outreach.md",
        &company_skill,
        &user(),
        "Add cold outreach skill",
    )
    .unwrap();

    // Also add a `.agents/skills/<slug>/SKILL.md` style skill under a team folder.
    repo.write(
        "teams/t_eng/skills/release-check/SKILL.md",
        "Run the test suite before tagging a release. Never skip clippy.\n",
        &user(),
        "Add team release skill",
    )
    .unwrap();

    // And a normal knowledge page that mentions sponsors.
    repo.write(
        "knowledge/sponsors.md",
        "# Sponsors\n\nWarm sponsor leads live in the Q2 tracker.\n",
        &user(),
        "Add sponsors knowledge",
    )
    .unwrap();

    let skills = repo.list_skills_meta().unwrap();
    assert_eq!(skills.len(), 2);

    let cold = skills
        .iter()
        .find(|s| s.path == "skills/cold-outreach.md")
        .unwrap();
    assert_eq!(cold.slug, "cold-outreach");
    assert_eq!(cold.name, "Cold outreach follow-up");
    assert_eq!(
        cold.when_to_use,
        "When drafting or sending sponsor outreach emails"
    );
    assert_eq!(cold.triggers, vec!["cold email", "sponsor outreach"]);
    assert_eq!(cold.required_connectors, vec!["gmail"]);
    assert_eq!(cold.frontmatter_error, None);

    let rel = skills
        .iter()
        .find(|s| s.path == "teams/t_eng/skills/release-check/SKILL.md")
        .unwrap();
    assert_eq!(rel.slug, "release-check");
    assert_eq!(rel.name, "release-check");
    assert_eq!(
        rel.when_to_use,
        "Run the test suite before tagging a release."
    );
    assert_eq!(rel.frontmatter_error, None);

    // summary_for_paths must exclude skills/ and teams/*/skills/ so they don't eat memory summary budget.
    let summary = repo.summary_for("sponsor outreach release", 4_000).unwrap();
    assert!(summary.contains("knowledge/sponsors.md"), "{summary}");
    assert!(!summary.contains("skills/cold-outreach.md"), "{summary}");
    assert!(
        !summary.contains("teams/t_eng/skills/release-check/SKILL.md"),
        "{summary}"
    );

    // search_skills finds skill pages by BM25.
    let skill_hits = repo.search_skills("sponsor outreach", 10).unwrap();
    assert_eq!(skill_hits.len(), 1);
    assert_eq!(skill_hits[0].0, "skills/cold-outreach.md");

    // Deleting a skill removes it from skills_meta.
    repo.delete("skills/cold-outreach.md", &user(), "Remove skill")
        .unwrap();
    let skills_after = repo.list_skills_meta().unwrap();
    assert_eq!(skills_after.len(), 1);
    assert_eq!(
        skills_after[0].path,
        "teams/t_eng/skills/release-check/SKILL.md"
    );
}

#[test]
fn malformed_frontmatter_on_disk_does_not_break_open_or_indexing() {
    let dir = tempfile::tempdir().unwrap();
    let repo = MemoryRepo::open(dir.path()).unwrap();
    drop(repo);

    // Hand-edited broken frontmatter written directly to disk.
    let broken_path = dir.path().join("memory/skills/hand-edited.md");
    fs::write(
        &broken_path,
        "---\ntriggers: not-a-list\n---\n# Hand Edited\n\nBody text.\n",
    )
    .unwrap();

    // Reopening syncs external changes and indexes cleanly with frontmatter_error set.
    let reopened = MemoryRepo::open(dir.path()).unwrap();
    let skills = reopened.list_skills_meta().unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].path, "skills/hand-edited.md");
    assert_eq!(skills[0].slug, "hand-edited");
    assert!(skills[0].frontmatter_error.is_some());
}

#[test]
fn write_many_commits_all_skills_in_one_commit() {
    let dir = tempfile::tempdir().unwrap();
    let repo = MemoryRepo::open(dir.path()).unwrap();
    let change = repo
        .write_many(
            &[
                ("skills/one.md".into(), "# One\n\nFirst skill.\n".into()),
                ("skills/two.md".into(), "# Two\n\nSecond skill.\n".into()),
            ],
            &user(),
            "Import 2 skills",
        )
        .unwrap();
    assert!(change.changed);
    assert_eq!(change.paths.len(), 2);
    assert_eq!(repo.list_skills_meta().unwrap().len(), 2);
}

#[cfg(unix)]
#[test]
fn symlinked_skill_file_is_ignored_during_indexing_and_refused_on_read() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let repo = MemoryRepo::open(dir.path()).unwrap();
    drop(repo);

    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("secret.md");
    fs::write(&secret, "# Secret\n\nDo not read.\n").unwrap();
    symlink(&secret, dir.path().join("memory/skills/escape.md")).unwrap();

    let reopened = MemoryRepo::open(dir.path()).unwrap();
    assert!(reopened.list_skills_meta().unwrap().is_empty());
    assert!(reopened.read("skills/escape.md").is_err());
}

#[test]
fn invocation_fields_default_validate_and_round_trip() {
    use zerohead_memory::{parse_skill_document, validate_skill_document};
    for raw in ["Body", "---\nname: Help\n---\nBody"] {
        let skill = parse_skill_document("skills/help.md", raw);
        assert_eq!(skill.frontmatter.slash, None);
        assert!(skill.frontmatter.user_invocable);
        assert!(skill.meta.user_invocable);
        assert_eq!(skill.meta.slash, "help");
        assert_eq!(skill.meta.surfaces, ["all"]);
        assert!(skill.meta.arguments.is_empty());
        assert_eq!(skill.meta.frontmatter_error, None);
    }
    let fm: SkillFrontmatter = serde_json::from_str("{}").unwrap();
    assert!(fm.user_invocable && SkillFrontmatter::default().user_invocable);
    for (field, value) in [
        ("slash", "Bad name".into()),
        ("slash", "_x".into()),
        ("slash", "x".repeat(49)),
        ("argument_hint", "é".repeat(81)),
        ("argument_hint", r#""two\nlines""#.into()),
        ("arguments", "\n  - name: test".repeat(7)),
        ("arguments", "[{name: -test}]".into()),
        (
            "arguments",
            format!("[{{name: a, description: {}}}]", "x".repeat(121)),
        ),
        (
            "arguments",
            format!("[{{name: a, default: {}}}]", "x".repeat(121)),
        ),
        ("surfaces", "[chat, unknown]".into()),
        ("surfaces", "[all, tasks]".into()),
        ("user_invocable", "maybe".into()),
        ("default_effort", r#""a\nb""#.into()),
    ] {
        let doc = format!("---\n{field}: {value}\n---\nBody");
        assert!(validate_skill_document(&doc).is_err(), "{doc}");
        assert!(
            parse_skill_document("skills/x.md", &doc)
                .meta
                .frontmatter_error
                .is_some()
        );
    }
    let doc = "---\nslash: check_2\nargument_hint: target\nuser_invocable: false\narguments: [{name: pr, required: true}, {name: branch, description: Base, default: 'a: b'}]\nsurfaces:\n  - tasks\n  - bridge\ndefault_effort: high\ndefault_model: local\n---\nBody";
    let fm = validate_skill_document(doc).unwrap().unwrap();
    assert!(fm.arguments[0].required);
    assert_eq!(fm.arguments[1].default.as_deref(), Some("a: b"));
    assert!(!fm.user_invocable);
    assert_eq!(fm.surfaces, ["tasks", "bridge"]);
    let rendered = render_skill_document(&fm, "Body").unwrap();
    assert_eq!(validate_skill_document(&rendered).unwrap().unwrap(), fm);
}

#[test]
fn reserved_names_do_not_disable_legacy_skills() {
    use zerohead_memory::{is_reserved_bridge_command, is_reserved_slash_command};
    for name in "model m effort thinking harness adapter new clear reset compact compress mode company cost usage stop cancel skills help".split_whitespace() {
        assert!(is_reserved_slash_command(name) && is_reserved_bridge_command(name));
    }
    for name in "status inbox companies use pause resume pair note".split_whitespace() {
        assert!(!is_reserved_slash_command(name) && is_reserved_bridge_command(name));
    }
    assert!(!is_reserved_bridge_command("review"));
}

#[test]
fn only_complete_dollar_placeholders_consume_the_request() {
    use zerohead_memory::substitute_skill_arguments as sub;
    let body = "Cost is $10, $25, or $100. $1_foo $6bar $ARGUMENTS_COUNT $ARGUMENTS2";
    assert_eq!(
        sub(body, " main ", &[]),
        format!("{body}\n\n## User request\n\nmain")
    );
    assert_eq!(sub(body, "", &[]), body);
    assert_eq!(
        sub("$1/$2 $1. $1$2 $ARGUMENTS. $10 $2$6", "a b c d e f", &[]),
        "a/b a. ab a b c d e f. $10 bf"
    );
}

#[test]
fn model_and_effort_metadata_are_bounded_and_validated() {
    use zerohead_memory::{parse_skill_document, validate_skill_document};
    let model = "é".repeat(120);
    let valid = format!("---\ndefault_model: {model}\ndefault_effort: xhigh\n---\nBody");
    let fm = validate_skill_document(&valid).unwrap().unwrap();
    assert_eq!(fm.default_model.as_deref(), Some(model.as_str()));
    assert_eq!(fm.default_effort.as_deref(), Some("xhigh"));
    for (field, value, reason) in [
        ("default_model", format!("{model}x"), "120"),
        ("default_effort", "x".repeat(33), "32"),
        ("default_effort", "unknown".into(), "default_effort"),
        ("default_effort", "med".into(), "default_effort"),
    ] {
        let doc = format!("---\n{field}: {value}\n---\nBody");
        assert!(validate_skill_document(&doc).unwrap_err().contains(reason));
        let meta = parse_skill_document("skills/x.md", &doc).meta;
        assert!(meta.frontmatter_error.is_some());
        assert!(meta.default_model.is_none() && meta.default_effort.is_none());
    }
}

#[test]
fn empty_advisory_fields_are_omitted_on_parse_and_render() {
    use zerohead_memory::validate_skill_document;
    let doc = "---\nargument_hint:\ndefault_model: '   '\ndefault_effort: \"\"\n---\nBody";
    assert_eq!(
        validate_skill_document(doc).unwrap().unwrap(),
        SkillFrontmatter::default()
    );
    let fm = SkillFrontmatter {
        argument_hint: Some("  ".into()),
        default_model: Some(String::new()),
        default_effort: Some(" ".into()),
        ..Default::default()
    };
    assert_eq!(render_skill_document(&fm, "Body").unwrap(), "Body");
}

#[test]
fn duplicate_arguments_and_surfaces_are_invalid() {
    for yaml in [
        "arguments: [{name: branch}, {name: branch}]",
        "surfaces: [chat, tasks, chat]",
    ] {
        let doc = format!("---\n{yaml}\n---\nBody");
        assert!(
            zerohead_memory::validate_skill_document(&doc)
                .unwrap_err()
                .contains("duplicate")
        );
    }
}

#[test]
fn arguments_are_substituted_once_as_text() {
    use zerohead_memory::{SkillArgument, substitute_skill_arguments as sub};
    let defs = [
        SkillArgument {
            name: "name".into(),
            ..Default::default()
        },
        SkillArgument {
            name: "base".into(),
            default: Some("$1 {{name}}".into()),
            ..Default::default()
        },
    ];
    let raw = r#""a b" 'c d' 3 4 5 6"#;
    assert_eq!(
        sub("$1/$2/$3/$4/$5/$6/{{name}}/{{base}}", raw, &defs),
        "a b/c d/3/4/5/6/a b/c d"
    );
    assert_eq!(
        sub("[$ARGUMENTS]", "  $1 {{name}} $ARGUMENTS  ", &defs),
        "[$1 {{name}} $ARGUMENTS]"
    );
    assert_eq!(
        sub("$1 {{name}} {{base}} $2$6", "{{name}}", &defs),
        "{{name}} {{name}} $1 {{name}} "
    );
    assert_eq!(sub("{{name}}:$1:$6", "", &defs), "::");
    assert_eq!(
        sub("Old skill", "  a b  ", &defs),
        "Old skill\n\n## User request\n\na b"
    );
    assert_eq!(sub("Old skill", " ", &defs), "Old skill");
}

#[test]
fn old_index_is_rebuilt_even_when_git_head_is_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = "skills/review/SKILL.md";
    let doc = "---\nslash: check\nuser_invocable: false\narguments:\n  - name: target\n    required: true\nargument_hint: pr\nsurfaces: [tasks]\ndefault_model: local\ndefault_effort: low\n---\nBody";
    let repo = MemoryRepo::open(dir.path()).unwrap();
    repo.write(path, doc, &user(), "Add skill").unwrap();
    let expected = zerohead_memory::parse_skill_document(path, doc).meta;
    assert_eq!(expected.slash, "check");
    assert_eq!(
        repo.list_skills_meta().unwrap(),
        std::slice::from_ref(&expected)
    );
    drop(repo);
    let db = rusqlite::Connection::open(dir.path().join("memory-index.sqlite")).unwrap();
    db.execute_batch("UPDATE metadata SET value='5' WHERE key='index_version';
        DROP TABLE skills_meta; CREATE TABLE skills_meta(path TEXT PRIMARY KEY, slug TEXT NOT NULL);").unwrap();
    drop(db);
    let repo = MemoryRepo::open(dir.path()).unwrap();
    assert_eq!(repo.list_skills_meta().unwrap(), [expected]);
}

#[test]
fn personal_undo_is_limited_to_skill_commits() {
    let dir = tempfile::tempdir().unwrap();
    let repo = MemoryRepo::open_personal_skills(dir.path()).unwrap();
    let path = "skills/first.md";
    let change = repo
        .write(path, "First", &user(), "Add first skill")
        .unwrap();
    repo.undo(&change.id, &user()).unwrap();
    assert!(repo.list_skills_meta().unwrap().is_empty());
    let outside = repo.repo_path().join("other.md");
    fs::write(&outside, "Outside").unwrap();
    assert!(repo.sync_external().unwrap().is_none());
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(repo.repo_path())
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["add", "other.md"]);
    git(&["commit", "-m", "Outside"]);
    let id = git(&["rev-parse", "HEAD"]);
    assert!(matches!(
        repo.undo(id.trim(), &user()),
        Err(zerohead_memory::MemoryError::CannotUndo)
    ));
    assert_eq!(fs::read_to_string(outside).unwrap(), "Outside");
}
