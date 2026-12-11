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
