//! Integration tests for `notes/`, `people/`, frontmatter indexing, and the 3-tier resolver.

use std::collections::BTreeMap;

use zerohead_memory::{
    Author, DEFAULT_MAX_CANDIDATES, MemoryRepo, NoteFrontmatter, PersonFrontmatter, PersonMeta,
    extract_mentions, format_utc_iso, parse_note_document, parse_person_document, parse_utc_iso_ms,
    render_note_document, render_person_document, resolve_mentions, resolve_person, validate_path,
};

fn author() -> Author {
    Author {
        name: "Owner".into(),
        id: "user".into(),
    }
}

fn person(
    slug: &str,
    name: &str,
    aliases: &[&str],
    email: Option<&str>,
    handles: &[(&str, &str)],
) -> PersonMeta {
    PersonMeta {
        path: format!("people/{slug}.md"),
        slug: slug.to_owned(),
        name: name.to_owned(),
        aliases: aliases.iter().map(|s| (*s).to_owned()).collect(),
        email: email.map(str::to_owned),
        phone: None,
        role: Some("Member".into()),
        handles: handles
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
    }
}

#[test]
fn validates_notes_and_people_paths() {
    assert!(validate_path("notes/2026-12-17-roadmap.md").is_ok());
    assert!(validate_path("people/sarah-chen.md").is_ok());
    assert!(validate_path("notes/../decisions/escape.md").is_err());
    assert!(validate_path("people/.hidden.md").is_err());
    assert!(validate_path("notes/no-extension.txt").is_err());
}

#[test]
fn resolver_exact_matches_and_multi_exact_ambiguity() {
    let people = vec![
        person(
            "sarah-chen",
            "Sarah Chen",
            &["Sarah C", "SC"],
            Some("sarah@example.com"),
            &[("slack", "@sarah")],
        ),
        person(
            "sarah-lee",
            "Sarah Lee",
            &["SC"],
            Some("slee@example.com"),
            &[],
        ),
    ];

    // Full name exact (case-insensitive, trimmed).
    let res = resolve_person(&people, "  sarah chen  ", DEFAULT_MAX_CANDIDATES);
    assert_eq!(res.candidates.len(), 1);
    assert_eq!(res.candidates[0].slug, "sarah-chen");
    assert_eq!(res.candidates[0].tier, "exact");
    assert!((res.candidates[0].confidence - 1.0).abs() < f64::EPSILON);
    assert!(!res.requires_disambiguation);

    // Alias exact.
    let res = resolve_person(&people, "sarah c", DEFAULT_MAX_CANDIDATES);
    assert_eq!(res.candidates.len(), 1);
    assert_eq!(res.candidates[0].matched_field, "alias");
    assert!(!res.requires_disambiguation);

    // Email exact.
    let res = resolve_person(&people, "SARAH@EXAMPLE.COM", DEFAULT_MAX_CANDIDATES);
    assert_eq!(res.candidates.len(), 1);
    assert_eq!(res.candidates[0].matched_field, "email");
    assert!(!res.requires_disambiguation);

    // Handle exact.
    let res = resolve_person(&people, "@SARAH", DEFAULT_MAX_CANDIDATES);
    assert_eq!(res.candidates.len(), 1);
    assert_eq!(res.candidates[0].matched_field, "handles.slack");
    assert!(!res.requires_disambiguation);

    // Multiple Tier 1 exact matches trigger disambiguation, sorted by slug.
    let res = resolve_person(&people, "sc", DEFAULT_MAX_CANDIDATES);
    assert_eq!(res.candidates.len(), 2);
    assert_eq!(res.candidates[0].slug, "sarah-chen");
    assert_eq!(res.candidates[1].slug, "sarah-lee");
    assert!(res.requires_disambiguation);
}

#[test]
fn resolver_trigram_similarity_and_close_candidate_guardrail() {
    let people = vec![
        person("alex-rivera", "Alexander Rivera", &[], None, &[]),
        person("alessandro-rossi", "Alessandro Rossi", &[], None, &[]),
        person("christopher-ng", "Christopher Ng", &[], None, &[]),
    ];

    // Word match on "Christopher" -> exact word trigram s = 1.0 -> confidence = 1.0, no ambiguity.
    let res = resolve_person(&people, "Christopher", DEFAULT_MAX_CANDIDATES);
    assert_eq!(res.candidates.len(), 1);
    assert_eq!(res.candidates[0].slug, "christopher-ng");
    assert_eq!(res.candidates[0].tier, "trigram");
    assert!((res.candidates[0].confidence - 1.0).abs() < f64::EPSILON);
    assert!(!res.requires_disambiguation);

    // Slight typo ("Christophr") stays above 0.60 trigram threshold.
    let res = resolve_person(&people, "Christophr", DEFAULT_MAX_CANDIDATES);
    assert_eq!(res.candidates[0].slug, "christopher-ng");
    assert_eq!(res.candidates[0].tier, "trigram");
    assert!(res.candidates[0].confidence >= 0.76);

    // Close candidates (two Alexanders) trigger disambiguation when gap < 0.08.
    let close_people = vec![
        person("john-a", "Jonathan Adams", &[], None, &[]),
        person("john-b", "Jonathan Baker", &[], None, &[]),
    ];
    let res = resolve_person(&close_people, "Jonathan", DEFAULT_MAX_CANDIDATES);
    assert_eq!(res.candidates.len(), 2);
    assert!(res.requires_disambiguation);
}

#[test]
fn resolver_double_metaphone_and_confidence_floor() {
    let people = vec![
        person("steven-park", "Steven Park", &[], None, &[]),
        person("sean-murphy", "Sean Murphy", &[], None, &[]),
        person("sara-kim", "Sara Kim", &[], None, &[]),
    ];

    // Stephen -> Steven (trigram < 0.60, phonetic primary-primary -> 0.80 < 0.85 -> disambiguate).
    let res = resolve_person(&people, "Stephen", DEFAULT_MAX_CANDIDATES);
    assert_eq!(res.candidates.len(), 1);
    assert_eq!(res.candidates[0].slug, "steven-park");
    assert_eq!(res.candidates[0].tier, "phonetic");
    assert!((res.candidates[0].confidence - 0.80).abs() < 1e-6);
    assert!(res.requires_disambiguation);

    // Sarah -> Sara (hits trigram or phonetic with confidence < 0.85 -> disambiguate).
    let res = resolve_person(&people, "Sarah", DEFAULT_MAX_CANDIDATES);
    assert_eq!(res.candidates[0].slug, "sara-kim");
    assert!(res.candidates[0].confidence < 0.85);
    assert!(res.requires_disambiguation);
}

#[test]
fn resolver_is_utf8_safe_and_extracts_mentions() {
    let people = vec![
        person(
            "jose-garcia",
            "José García",
            &["Jose"],
            None,
            &[("slack", "@jose")],
        ),
        person("tanaka", "田中太郎", &[], None, &[]),
    ];
    let res = resolve_person(&people, "José García", DEFAULT_MAX_CANDIDATES);
    assert_eq!(res.candidates.len(), 1);
    assert_eq!(res.candidates[0].slug, "jose-garcia");

    let res = resolve_person(&people, "田中太郎", DEFAULT_MAX_CANDIDATES);
    assert_eq!(res.candidates.len(), 1);
    assert_eq!(res.candidates[0].slug, "tanaka");

    let _ = resolve_person(&people, "🎯🔥", DEFAULT_MAX_CANDIDATES);

    let mentions = extract_mentions("Today follow up with @jose and Jose about Q1 roadmap.");
    assert!(mentions.iter().any(|m| m == "@jose"));
    let resolved = resolve_mentions(&people, "Follow up with Jose on the launch.", 5);
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].candidates[0].slug, "jose-garcia");
}

#[test]
fn note_and_person_frontmatter_indexing_collisions_and_summary_exclusion() {
    let dir = tempfile::tempdir().unwrap();
    let repo = MemoryRepo::open(dir.path()).unwrap();

    // Timestamp round-trip.
    let ts = parse_utc_iso_ms("2026-12-17T10:15:00Z").unwrap();
    assert_eq!(format_utc_iso(ts), "2026-12-17T10:15:00Z");

    // Render & parse round-trip.
    let mut handles = BTreeMap::new();
    handles.insert("slack".into(), "@sarah".into());
    let pfm = PersonFrontmatter {
        name: "Sarah Chen".into(),
        aliases: vec!["Sara".into(), "Sarah C".into()],
        email: Some("sarah@example.com".into()),
        phone: None,
        role: Some("Product Designer".into()),
        handles,
    };
    let rendered_person = render_person_document(&pfm, Some("Leads design systems."));
    let parsed_person = parse_person_document("people/sarah-chen.md", &rendered_person);
    assert_eq!(parsed_person.meta.name, "Sarah Chen");
    assert_eq!(parsed_person.meta.aliases, vec!["Sara", "Sarah C"]);
    assert_eq!(
        parsed_person.meta.handles.get("slack").map(String::as_str),
        Some("@sarah")
    );

    let nfm = NoteFrontmatter {
        captured_at: ts,
        source: "web_voice".into(),
        people: vec!["people/sarah-chen.md".into()],
        tags: vec!["roadmap".into()],
        audio_duration_s: Some(28),
        disambiguation_pending: true,
    };
    let rendered_note = render_note_document(&nfm, "Q1 Roadmap", "Check milestones with Sarah.");
    let parsed_note = parse_note_document("notes/2026-12-17-q1-roadmap.md", &rendered_note, 0);
    assert_eq!(parsed_note.meta.captured_at, ts);
    assert_eq!(parsed_note.meta.source, "web_voice");
    assert_eq!(parsed_note.meta.audio_duration_s, Some(28));
    assert!(parsed_note.meta.disambiguation_pending);
    assert_eq!(parsed_note.meta.tags, vec!["roadmap"]);

    // Write capture twice with the same title -> collision suffixing (-2.md).
    let first = repo
        .write_capture(
            &[(pfm.clone(), Some("Context note.".into()))],
            NoteFrontmatter {
                captured_at: ts,
                source: "web_voice".into(),
                people: vec![],
                tags: vec![],
                audio_duration_s: Some(12),
                disambiguation_pending: false,
            },
            "Follow up with Sarah",
            "Discussed xylophone launch milestone with Sarah.",
            &author(),
            "Quick capture 1",
        )
        .unwrap();
    assert_eq!(first.note_path, "notes/2026-12-17-follow-up-with-sarah.md");
    assert_eq!(first.created_people, vec!["people/sarah-chen.md"]);

    let second = repo
        .write_capture(
            &[],
            NoteFrontmatter {
                captured_at: ts + 1000,
                source: "web_text".into(),
                people: vec!["people/sarah-chen.md".into()],
                tags: vec![],
                audio_duration_s: None,
                disambiguation_pending: false,
            },
            "Follow up with Sarah",
            "Second xylophone note.",
            &author(),
            "Quick capture 2",
        )
        .unwrap();
    assert_eq!(
        second.note_path,
        "notes/2026-12-17-follow-up-with-sarah-2.md"
    );
    assert!(second.created_people.is_empty());

    // Metadata tables populated.
    let notes_meta = repo.list_notes_meta().unwrap();
    assert_eq!(notes_meta.len(), 2);
    assert_eq!(notes_meta[0].path, second.note_path);
    assert_eq!(notes_meta[1].people, vec!["people/sarah-chen.md"]);

    let people_meta = repo.list_people_meta().unwrap();
    assert_eq!(people_meta.len(), 1);
    assert_eq!(people_meta[0].slug, "sarah-chen");

    // Explicit search still finds `notes/`, while `summary_for_paths` excludes raw `notes/`
    // and keeps `people/`.
    let hits = repo.search("xylophone", 10).unwrap();
    assert_eq!(hits.len(), 2);

    let summary = repo
        .summary_for_paths("xylophone Sarah", 4000, &|_| true)
        .unwrap();
    assert!(
        !summary.contains("notes/2026-12-17-follow-up-with-sarah.md"),
        "raw notes must be excluded from summary: {summary}"
    );
    assert!(
        summary.contains("people/sarah-chen.md"),
        "people must remain in summary: {summary}"
    );
}

#[test]
fn resolver_keeps_distinct_nested_people_with_same_stem() {
    let people = vec![
        PersonMeta {
            path: "people/sales/alex.md".into(),
            slug: "alex".into(),
            name: "Alexander Wright".into(),
            aliases: vec![],
            email: None,
            phone: None,
            role: Some("Sales".into()),
            handles: BTreeMap::new(),
        },
        PersonMeta {
            path: "people/design/alex.md".into(),
            slug: "alex".into(),
            name: "Alexander Stone".into(),
            aliases: vec![],
            email: None,
            phone: None,
            role: Some("Design".into()),
            handles: BTreeMap::new(),
        },
    ];
    let res = resolve_person(&people, "Alexander", DEFAULT_MAX_CANDIDATES);
    assert_eq!(res.candidates.len(), 2);
    // Deterministically sorted by confidence desc, slug asc, path asc.
    assert_eq!(res.candidates[0].path, "people/design/alex.md");
    assert_eq!(res.candidates[1].path, "people/sales/alex.md");
    assert!(res.requires_disambiguation);
}

#[test]
fn frontmatter_roundtrips_multiline_delimiters_colons_and_validates_handle_keys() {
    let mut handles = BTreeMap::new();
    handles.insert("slack".into(), "@alex".into());
    let pfm = PersonFrontmatter {
        name: "Alex Chen".into(),
        aliases: vec!["line1\n---\nline2".into(), "role: lead".into()],
        email: Some("alex@example.com".into()),
        phone: None,
        role: Some("Design:\nPrincipal".into()),
        handles,
    };
    let rendered = render_person_document(&pfm, Some("Body text."));
    let parsed = parse_person_document("people/alex-chen.md", &rendered);
    assert_eq!(parsed.meta.aliases, vec!["line1\n---\nline2", "role: lead"]);
    assert_eq!(parsed.meta.role.as_deref(), Some("Design:\nPrincipal"));

    assert!(zerohead_memory::validate_handle_key("slack").is_ok());
    assert!(zerohead_memory::validate_handle_key("x_handle").is_ok());
    assert!(zerohead_memory::validate_handle_key("").is_err());
    assert!(zerohead_memory::validate_handle_key("bad:key").is_err());
    assert!(zerohead_memory::validate_handle_key("bad key").is_err());
    assert!(zerohead_memory::validate_handle_key("bad\nkey").is_err());
}

#[test]
fn timestamp_parser_rejects_invalid_calendar_dates_and_out_of_range_years() {
    assert!(parse_utc_iso_ms("2026-02-30T10:00:00Z").is_none());
    assert!(parse_utc_iso_ms("2025-02-29T10:00:00Z").is_none());
    assert!(parse_utc_iso_ms("2024-02-29T10:00:00Z").is_some());
    assert!(parse_utc_iso_ms("2026-04-31T00:00:00Z").is_none());
    assert!(parse_utc_iso_ms("1969-12-31T23:59:59Z").is_none());
    assert!(parse_utc_iso_ms("10000-01-01T00:00:00Z").is_none());
    assert!(parse_utc_iso_ms("2026-01-01T24:00:00Z").is_none());
    assert!(parse_utc_iso_ms("2026-01-01T00:60:00Z").is_none());
}

#[test]
fn multi_page_write_rolls_back_on_later_write_failure_and_git_commit_failure() {
    let dir = tempfile::tempdir().unwrap();
    let repo = MemoryRepo::open(dir.path()).unwrap();

    // 1. Later file write failure (destination is an existing directory) -> first file not left behind.
    std::fs::create_dir_all(repo.repo_path().join("knowledge/blocker.md")).unwrap();
    let err = repo.write_many(
        &[
            ("knowledge/new-sub/first.md".into(), "# First\n".into()),
            ("knowledge/blocker.md".into(), "# Blocker\n".into()),
        ],
        &author(),
        "Should fail in preflight",
    );
    assert!(err.is_err());
    assert!(!repo.repo_path().join("knowledge/new-sub/first.md").exists());
    assert!(!repo.repo_path().join("knowledge/new-sub").exists());
    std::fs::remove_dir(repo.repo_path().join("knowledge/blocker.md")).unwrap();

    // 2. Git staging/commit failure (`.git/index.lock` blocks `git add` after files are written).
    let index_lock = repo.repo_path().join(".git/index.lock");
    std::fs::write(&index_lock, b"locked").unwrap();
    let pfm = PersonFrontmatter {
        name: "Rollback Person".into(),
        ..Default::default()
    };
    let nfm = NoteFrontmatter {
        captured_at: parse_utc_iso_ms("2026-12-17T10:15:00Z").unwrap(),
        source: "web_text".into(),
        ..Default::default()
    };
    let err = repo.write_capture(
        &[(pfm, None)],
        nfm,
        "Rollback Note",
        "Must be removed on git failure.",
        &author(),
        "Should roll back",
    );
    assert!(err.is_err());
    std::fs::remove_file(&index_lock).unwrap();

    assert!(
        !repo.repo_path().join("people/rollback-person.md").exists(),
        "created person file must be removed on rollback"
    );
    assert!(
        !repo
            .repo_path()
            .join("notes/2026-12-17-rollback-note.md")
            .exists(),
        "created note file must be removed on rollback"
    );

    let status = std::process::Command::new("git")
        .current_dir(repo.repo_path())
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert!(
        status.stdout.is_empty(),
        "git status/index must be clean after rollback: {}",
        String::from_utf8_lossy(&status.stdout)
    );
}

#[test]
fn frontmatter_roundtrips_control_chars_and_rejects_bad_unicode_escapes() {
    let weird = "a\x01b\x1bc\x7fd\0e\nf\rg\th";
    let pfm = PersonFrontmatter {
        name: "Control Test".into(),
        aliases: vec![weird.to_owned()],
        ..Default::default()
    };
    let rendered = render_person_document(&pfm, None);
    let parsed = parse_person_document("people/control-test.md", &rendered);
    assert_eq!(parsed.meta.aliases, vec![weird]);

    // Lone surrogate and invalid hex in `\uXXXX` are rejected cleanly (gracefully ignored in parse).
    let bad_surrogate = "---\nname: \"\\ud800\"\n---\n\n# Fallback\n";
    let parsed_surrogate = parse_person_document("people/fallback.md", bad_surrogate);
    assert_eq!(parsed_surrogate.meta.name, "Fallback");

    let bad_hex = "---\nname: \"\\u12zz\"\n---\n\n# Fallback\n";
    let parsed_hex = parse_person_document("people/fallback.md", bad_hex);
    assert_eq!(parsed_hex.meta.name, "Fallback");
}

#[test]
fn rollback_preserves_post_commit_files_and_restores_overwritten_files_on_pre_commit_failure() {
    let dir = tempfile::tempdir().unwrap();
    let repo = MemoryRepo::open(dir.path()).unwrap();

    // Seed an existing page.
    repo.write(
        "knowledge/existing.md",
        "# Existing\nOriginal content\n",
        &author(),
        "Seed existing",
    )
    .unwrap();

    // 1. Pre-commit failure while overwriting existing file & creating a new file.
    let index_lock = repo.repo_path().join(".git/index.lock");
    std::fs::write(&index_lock, b"locked").unwrap();
    let err = repo.write_many(
        &[
            (
                "knowledge/existing.md".into(),
                "# Existing\nOverwritten\n".into(),
            ),
            ("knowledge/new-page.md".into(), "# New\n".into()),
        ],
        &author(),
        "Should restore existing and remove new",
    );
    assert!(err.is_err());
    std::fs::remove_file(&index_lock).unwrap();

    assert_eq!(
        std::fs::read_to_string(repo.repo_path().join("knowledge/existing.md")).unwrap(),
        "# Existing\nOriginal content\n"
    );
    assert!(!repo.repo_path().join("knowledge/new-page.md").exists());
    let status = std::process::Command::new("git")
        .current_dir(repo.repo_path())
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert!(
        status.stdout.is_empty(),
        "git index/worktree must be clean after rollback: {}",
        String::from_utf8_lossy(&status.stdout)
    );

    // 2. Post-commit indexing failure: replace memory-index.sqlite with a directory so
    //    `git commit` succeeds and advances HEAD, then `apply_change_to_index_locked` fails.
    let index_path = dir.path().join("memory-index.sqlite");
    std::fs::remove_file(&index_path).unwrap();
    std::fs::create_dir(&index_path).unwrap();

    let head_before = std::process::Command::new("git")
        .current_dir(repo.repo_path())
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let res = repo.write_capture(
        &[(
            PersonFrontmatter {
                name: "Committed Person".into(),
                ..Default::default()
            },
            None,
        )],
        NoteFrontmatter {
            captured_at: parse_utc_iso_ms("2026-12-17T12:00:00Z").unwrap(),
            source: "web_text".into(),
            ..Default::default()
        },
        "Committed Note",
        "Must stay intact after post-commit index failure.",
        &author(),
        "Post-commit index failure test",
    );
    assert!(
        res.is_ok(),
        "post-commit rebuildable index failure should still return Ok: {res:?}"
    );

    let head_after = std::process::Command::new("git")
        .current_dir(repo.repo_path())
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert_ne!(
        head_before.stdout, head_after.stdout,
        "HEAD must have advanced"
    );
    assert!(
        repo.repo_path().join("people/committed-person.md").exists(),
        "committed person file must remain on disk"
    );
    assert!(
        repo.repo_path()
            .join("notes/2026-12-17-committed-note.md")
            .exists(),
        "committed note file must remain on disk"
    );
    let status2 = std::process::Command::new("git")
        .current_dir(repo.repo_path())
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert!(
        status2.stdout.is_empty(),
        "committed files must remain clean in git: {}",
        String::from_utf8_lossy(&status2.stdout)
    );
}

#[cfg(unix)]
#[test]
fn rollback_unstages_files_on_pre_commit_partial_staging_failure() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let company_dir = dir.path().join("company");
    let fail_flag = dir.path().join("fail-commit");
    let git_wrapper = dir.path().join("git-wrapper");
    // Delegate all commands to real `git`, except fail `commit` when `fail_flag` exists so
    // `git add` actually stages files before `write_many` fails and invokes `rollback_batch`.
    let script = format!(
        "#!/bin/sh\nif [ -f '{}' ]; then\n  for arg in \"$@\"; do\n    if [ \"$arg\" = \"commit\" ]; then\n      echo 'injected commit failure' >&2\n      exit 1\n    fi\n  done\nfi\nexec git \"$@\"\n",
        fail_flag.display()
    );
    std::fs::write(&git_wrapper, script).unwrap();
    std::fs::set_permissions(&git_wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

    let repo = MemoryRepo::open_with_git(&company_dir, &git_wrapper).unwrap();
    repo.write(
        "knowledge/tracked.md",
        "# Tracked\nBefore\n",
        &author(),
        "Seed tracked",
    )
    .unwrap();

    std::fs::write(&fail_flag, b"1").unwrap();
    let err = repo.write_many(
        &[
            ("knowledge/tracked.md".into(), "# Tracked\nAfter\n".into()),
            ("knowledge/staged-new.md".into(), "# Staged New\n".into()),
        ],
        &author(),
        "Should fail after staging",
    );
    assert!(err.is_err(), "expected injected commit failure");
    std::fs::remove_file(&fail_flag).unwrap();

    assert_eq!(
        std::fs::read_to_string(repo.repo_path().join("knowledge/tracked.md")).unwrap(),
        "# Tracked\nBefore\n"
    );
    assert!(!repo.repo_path().join("knowledge/staged-new.md").exists());
    let status = std::process::Command::new("git")
        .current_dir(repo.repo_path())
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert!(
        status.stdout.is_empty(),
        "no staged or untracked entries may remain after rollback: {}",
        String::from_utf8_lossy(&status.stdout)
    );
}
