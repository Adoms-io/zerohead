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
