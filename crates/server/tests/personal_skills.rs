mod common;

use common::TestServer;
use serde_json::json;
use std::fs;
use zerohead_core::ErrorCode;

#[tokio::test]
async fn personal_library_works_without_companies_and_respects_revisions() {
    assert_eq!(zerohead_core::PERSONAL_SKILLS_API_LEVEL, 54);
    const { assert!(zerohead_core::API_LEVEL >= zerohead_core::PERSONAL_SKILLS_API_LEVEL) };
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    assert_eq!(
        client.ok("personal_skills.list", json!({})).await,
        json!({"skills":[]})
    );
    let path = "skills/review/SKILL.md";
    let fm = json!({
        "name": "Review", "slash": "check", "user_invocable": false,
        "argument_hint": "target", "arguments": [{"name":"target","description":"Branch","required":true,"default":"main"}],
        "surfaces":["chat","bridge"],"default_model":"local","default_effort":"high"
    });
    let saved = client
        .ok(
            "personal_skills.save",
            json!({"path":path,"frontmatter":fm,"body":"Review $1."}),
        )
        .await;
    let event = client.event_named("personal_skills.changed").await;
    assert!(event.get("company_id").is_none());
    let root = server.server.store().root().join("skills");
    assert!(root.join(".git").is_dir() && root.join(path).is_file());
    assert_eq!(saved["skill"]["summary"]["scope"], "personal");
    assert_eq!(saved["skill"]["revision"], saved["revision"]);
    assert_eq!(
        client.ok("personal_skills.get", json!({"path":path})).await["skill"],
        saved["skill"]
    );
    server
        .server
        .store()
        .record_personal_skill_use(path, None, None)
        .unwrap();
    let listed = client.ok("personal_skills.list", json!({})).await;
    let row = &listed["skills"][0];
    assert_eq!(row["stats"]["uses"], 1);
    assert!(row["stats"]["last_used_at"].is_number());
    for (field, value) in fm.as_object().unwrap() {
        assert_eq!(&row[field], value, "{field}");
        assert_eq!(&saved["skill"]["frontmatter"][field], value, "{field}");
    }
    let update =
        json!({"path":path,"frontmatter":{},"body":"New body","base_revision":saved["revision"]});
    let edited = client.ok("personal_skills.save", update.clone()).await;
    assert_eq!(edited["skill"]["summary"]["slash"], "review");
    assert_eq!(edited["skill"]["summary"]["user_invocable"], true);
    assert_eq!(edited["skill"]["summary"]["surfaces"], json!(["all"]));
    assert_eq!(
        client
            .call("personal_skills.save", update)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert_eq!(
        client
            .call(
                "personal_skills.delete",
                json!({"path":path,"base_revision":saved["revision"]})
            )
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    let deleted = client
        .ok(
            "personal_skills.delete",
            json!({"path":path,"base_revision":edited["revision"]}),
        )
        .await;
    assert_eq!(
        client
            .call("personal_skills.get", json!({"path":path}))
            .await
            .unwrap_err()
            .code,
        ErrorCode::NotFound
    );
    client
        .ok(
            "personal_skills.undo",
            json!({"commit":deleted["change"]["id"]}),
        )
        .await;
    assert_eq!(
        client.ok("personal_skills.get", json!({"path":path})).await["skill"]["body"],
        "New body"
    );
    assert_eq!(
        client.ok("companies.list", json!({})).await["companies"],
        json!([])
    );
    server.stop().await;
}

#[tokio::test]
async fn personal_paths_are_confined_and_company_skills_stay_separate() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    for path in [
        "../skills/x.md",
        "skills/../notes/x.md",
        "skills/a/b.md",
        "skills/.git/x.md",
        "skills/a\\x.md",
        "skills/a.sh",
        "notes/x.md",
        "teams/t/skills/x.md",
        "external/s/x.md",
        "/skills/x.md",
        "personal-external/s/../x.md",
    ] {
        for method in ["get", "save", "delete"] {
            let error = client
                .call(
                    &format!("personal_skills.{method}"),
                    json!({"path":path,"body":"No","frontmatter":{}}),
                )
                .await
                .unwrap_err();
            assert_eq!(error.code, ErrorCode::Invalid, "{method} {path}");
        }
    }
    let path = "skills/help.md";
    for fm in [
        json!({"slash":"Not valid"}),
        json!({"surfaces":["unknown"]}),
    ] {
        assert_eq!(
            client
                .call(
                    "personal_skills.save",
                    json!({"path":path,"body":"no","frontmatter":fm})
                )
                .await
                .unwrap_err()
                .code,
            ErrorCode::Invalid
        );
    }
    client
        .ok(
            "personal_skills.save",
            json!({"path":path,"frontmatter":{},"body":"Private"}),
        )
        .await;
    let company = client
        .ok("companies.create", json!({"name":"Example"}))
        .await;
    let id = &company["company"]["id"];
    assert_eq!(
        client.ok("skills.list", json!({"company_id":id})).await["skills"],
        json!([])
    );
    client.ok("skills.save", json!({"company_id":id,"path":path,"frontmatter":{"slash":"review","arguments":[{"name":"branch"}]},"body":"Company"})).await;
    let listed = client.ok("skills.list", json!({"company_id":id})).await;
    assert_eq!(listed["skills"][0]["slash"], "review");
    assert_eq!(listed["skills"][0]["arguments"][0]["name"], "branch");
    assert_eq!(
        client.ok("personal_skills.get", json!({"path":path})).await["skill"]["body"],
        "Private"
    );
    server.stop().await;
}

#[tokio::test]
async fn safe_folder_scan_import_link_sync_and_remove() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("source");
    fs::create_dir_all(root.join(".hidden")).unwrap();
    fs::write(root.join(".hidden/SKILL.md"), "Hidden").unwrap();
    fs::write(root.join(".hidden.md"), "Hidden").unwrap();
    fs::write(root.join("large.md"), vec![b'x'; 256 * 1024 + 1]).unwrap();
    fs::write(root.join("script.sh"), "ignored").unwrap();
    fs::write(root.join("check.md"), "---\nslash: review\n---\nContent").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let outside = dir.path().join("outside.md");
        fs::write(&outside, "Outside").unwrap();
        symlink(outside, root.join("escape.md")).unwrap();
        symlink(root.join(".hidden"), root.join("visible")).unwrap();
        symlink(root.join("script.sh"), root.join("alias.md")).unwrap();
    }
    let scan = client
        .ok("personal_skills.scan", json!({"source_path":root}))
        .await;
    assert_eq!(scan["entries"].as_array().unwrap().len(), 1);
    assert_eq!(scan["entries"][0]["slug"], "check");
    let add = json!({"name":"Linked","path":root,"slug":"example"});
    let source = client.ok("personal_skills.sources.add", add.clone()).await;
    assert_eq!(source["source"]["skill_count"], 1);
    assert_eq!(
        source["source"]["path"],
        json!(root.canonicalize().unwrap())
    );
    assert_eq!(
        client
            .call("personal_skills.sources.add", add)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    let id = &source["source"]["id"];
    assert_eq!(
        client.ok("personal_skills.sources.list", json!({})).await["sources"][0]["id"],
        *id
    );
    assert_eq!(
        client
            .ok("personal_skills.list", json!({"include_external":false}))
            .await["skills"],
        json!([])
    );
    let list = client
        .ok("personal_skills.list", json!({"include_external":true}))
        .await;
    let path = "personal-external/example/check.md";
    let row = &list["skills"][0];
    assert_eq!(row["path"], path);
    assert_eq!(row["scope"], "personal_external");
    assert_eq!(row["read_only"], true);
    assert_eq!(row["slash"], "review");
    assert_eq!(
        client.ok("personal_skills.get", json!({"path":path})).await["skill"]["summary"],
        *row
    );
    for method in ["personal_skills.save", "personal_skills.delete"] {
        assert_eq!(
            client
                .call(method, json!({"path":path,"frontmatter":{},"body":"edit"}))
                .await
                .unwrap_err()
                .code,
            ErrorCode::Invalid
        );
    }
    let import =
        json!({"source_path":root,"slugs":["check","escape","script","large"],"overwrite":false});
    let copied = client.ok("personal_skills.import", import.clone()).await;
    assert_eq!(copied["imported"], json!(["skills/check.md"]));
    assert_eq!(
        client.ok("personal_skills.import", import).await["skipped"],
        json!(["check"])
    );
    assert_eq!(
        client
            .ok("personal_skills.scan", json!({"source_path":root}))
            .await["entries"][0]["exists"],
        true
    );
    let sync = client
        .ok("personal_skills.sources.sync", json!({"id":id}))
        .await;
    assert!(sync["sources"][0]["last_synced_at"].is_number());
    assert_eq!(sync["sources"][0]["skill_count"], 1);
    fs::rename(&root, dir.path().join("moved")).unwrap();
    #[cfg(unix)]
    {
        let replacement = dir.path().join("replacement");
        fs::create_dir(&replacement).unwrap();
        fs::write(replacement.join("check.md"), "Outside").unwrap();
        std::os::unix::fs::symlink(replacement, &root).unwrap();
        assert!(
            client
                .call("personal_skills.get", json!({"path":path}))
                .await
                .is_err()
        );
    }
    let sync = client
        .ok("personal_skills.sources.sync", json!({"id":id}))
        .await;
    assert!(sync["sources"][0]["last_error"].is_string());
    client
        .ok("personal_skills.sources.remove", json!({"id":id}))
        .await;
    assert_eq!(
        client.ok("personal_skills.sources.list", json!({})).await["sources"],
        json!([])
    );
    assert_eq!(
        client
            .ok("personal_skills.list", json!({"include_external":true}))
            .await["skills"][0]["scope"],
        "personal"
    );
    server.stop().await;
}
