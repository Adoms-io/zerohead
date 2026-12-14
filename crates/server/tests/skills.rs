//! Company Skills, learning loop, external skill folders, and MCP hooks (`plan/33`, API level 34).

mod common;

use std::fs;

use common::{HoldingAdapter, TestServer, next_run, post};
use serde_json::{Value, json};

async fn mcp_tool(
    server: &TestServer,
    token: &str,
    name: &str,
    arguments: Value,
) -> Result<String, String> {
    let (status, body) = post(
        &server.url("/mcp"),
        Some(token),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        }),
    )
    .await;
    assert_eq!(status, 200, "unexpected MCP status {status}: {body}");
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    if body["result"]["isError"].as_bool() == Some(true) {
        Err(text)
    } else {
        Ok(text)
    }
}

#[tokio::test]
async fn skills_crud_external_sources_import_and_mcp_learning_loop() {
    let mut specs = None;
    let server = TestServer::start_with(|config| {
        specs = Some(HoldingAdapter::install(config));
        config.engine.max_runs = 4;
    })
    .await;
    let mut specs = specs.unwrap();
    let mut client = server.client().await;

    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();

    // 1. Save a structured company skill via skills.save
    let saved = client
        .ok(
            "skills.save",
            json!({
                "company_id": company_id,
                "path": "skills/cold-outreach.md",
                "frontmatter": {
                    "name": "Cold outreach follow-up",
                    "description": "Draft follow-ups for warm sponsors",
                    "when_to_use": "When drafting or sending sponsor outreach emails",
                    "triggers": ["sponsor outreach", "cold email"],
                    "applies_to": { "teams": [], "agents": [] },
                    "required_connectors": ["gmail"]
                },
                "body": "# Cold outreach follow-up\n\nKeep it under 120 words.\n",
                "message": "Create cold outreach skill"
            }),
        )
        .await;
    assert_eq!(saved["skill"]["summary"]["slug"], "cold-outreach");
    assert_eq!(saved["skill"]["summary"]["name"], "Cold outreach follow-up");
    assert_eq!(
        saved["skill"]["summary"]["connector_statuses"][0]["name"],
        "gmail"
    );
    assert_eq!(
        saved["skill"]["summary"]["connector_statuses"][0]["ready"],
        false
    );

    // 2. Link an external skill folder and also test scan + import
    let ext_dir = tempfile::tempdir().unwrap();
    fs::write(
        ext_dir.path().join("deploy.md"),
        "---\nname: Deploy checklist\nwhen_to_use: Before deploying to production\ntriggers: [deploy]\n---\n\nRun smoke tests.\n",
    )
    .unwrap();
    fs::create_dir_all(ext_dir.path().join("review")).unwrap();
    fs::write(
        ext_dir.path().join("review/SKILL.md"),
        "# PR review\n\nCheck tests and edge cases.\n",
    )
    .unwrap();
    fs::write(
        ext_dir.path().join("review/helper.sh"),
        "#!/bin/sh\necho nope\n",
    )
    .unwrap();

    let added_source = client
        .ok(
            "skills.sources.add",
            json!({
                "company_id": company_id,
                "name": "Repo Skills",
                "path": ext_dir.path().to_str().unwrap(),
            }),
        )
        .await;
    let source_id = added_source["source"]["id"].as_str().unwrap().to_owned();
    assert_eq!(added_source["source"]["slug"], "repo-skills");
    assert_eq!(added_source["source"]["skill_count"], 2);

    let listed = client
        .ok("skills.list", json!({"company_id": company_id}))
        .await;
    let paths: Vec<&str> = listed["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["path"].as_str().unwrap())
        .collect();
    assert!(paths.contains(&"skills/cold-outreach.md"), "{paths:?}");
    assert!(
        paths.contains(&"external/repo-skills/deploy.md"),
        "{paths:?}"
    );
    assert!(
        paths.contains(&"external/repo-skills/review.md"),
        "{paths:?}"
    );

    // Scan and import `review` into company skills/
    let scanned = client
        .ok(
            "skills.scan",
            json!({
                "company_id": company_id,
                "source_path": ext_dir.path().to_str().unwrap(),
            }),
        )
        .await;
    assert_eq!(scanned["entries"].as_array().unwrap().len(), 2);

    let imported = client
        .ok(
            "skills.import",
            json!({
                "company_id": company_id,
                "source_path": ext_dir.path().to_str().unwrap(),
                "slugs": ["review"],
                "overwrite": false,
            }),
        )
        .await;
    assert_eq!(imported["imported"], json!(["skills/review.md"]));
    assert_eq!(imported["skipped"], json!([]));

    // 3. Create a trusted agent and a low-trust agent, run a task, verify prompt progressive disclosure & MCP hooks
    let ada_id = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Engineer",
                "adapter": "claude_code",
                "trust": "trusted"
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let _task = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Follow up on Q2 sponsor outreach",
                "assignee_agent_id": ada_id,
            }),
        )
        .await;
    let spec = next_run(&mut specs).await;
    assert!(
        spec.prompt.contains("## Available skills"),
        "prompt missing skills section:\n{}",
        spec.prompt
    );
    assert!(
        spec.prompt
            .contains("Cold outreach follow-up (`skills/cold-outreach.md`)"),
        "{}",
        spec.prompt
    );
    assert!(
        spec.prompt
            .contains("Deploy checklist (`external/repo-skills/deploy.md`)"),
        "{}",
        spec.prompt
    );

    let token = spec.mcp.unwrap().token;
    let run_id = spec.run_id.to_string();

    // Agent reads both a native skill and an external linked skill -> skill_uses recorded
    let read_native = mcp_tool(
        &server,
        &token,
        "memory_read",
        json!({"path": "skills/cold-outreach.md"}),
    )
    .await
    .unwrap();
    assert!(read_native.contains("Keep it under 120 words."));
    let read_ext = mcp_tool(
        &server,
        &token,
        "memory_read",
        json!({"path": "external/repo-skills/deploy.md"}),
    )
    .await
    .unwrap();
    assert!(read_ext.contains("Run smoke tests."));

    // Writing to external/ is refused with the exact read-only message
    let write_ext_err = mcp_tool(
        &server,
        &token,
        "memory_write",
        json!({
            "path": "external/repo-skills/deploy.md",
            "content": "changed",
            "message": "try edit"
        }),
    )
    .await
    .unwrap_err();
    assert!(
        write_ext_err.contains("linked read-only from `Repo Skills`"),
        "{write_ext_err}"
    );

    // Malformed frontmatter on skill write is refused
    let bad_fm_err = mcp_tool(
        &server,
        &token,
        "memory_write",
        json!({
            "path": "skills/bad.md",
            "content": "---\ntriggers: not-a-list\n---\nBody",
            "message": "bad fm"
        }),
    )
    .await
    .unwrap_err();
    assert!(bad_fm_err.contains("triggers"), "{bad_fm_err}");

    // Turn on company_skills_need_approval -> trusted agent write to skills/ becomes a proposal + Inbox item
    let updated_settings = client
        .ok(
            "companies.update_settings",
            json!({
                "company_id": company_id,
                "company_skills_need_approval": true
            }),
        )
        .await;
    assert_eq!(
        updated_settings["settings"]["company_skills_need_approval"],
        true
    );

    let proposed_raw = mcp_tool(
        &server,
        &token,
        "memory_write",
        json!({
            "path": "skills/new-playbook.md",
            "content": "---\nname: New playbook\nwhen_to_use: Always\n---\n\nStep 1.\n",
            "message": "Propose new playbook"
        }),
    )
    .await
    .unwrap();
    let proposed: Value = serde_json::from_str(&proposed_raw).unwrap();
    assert_eq!(proposed["status"], "pending_approval");
    let proposal_id = proposed["proposal_id"].as_str().unwrap().to_owned();

    // Inbox now has a skill_proposal item under Needs you
    let inbox = client
        .ok("inbox.list", json!({"company_id": company_id}))
        .await;
    let proposal_item = inbox["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["proposal_id"].as_str() == Some(proposal_id.as_str()))
        .expect("skill_proposal inbox item");
    assert_eq!(proposal_item["kind"], "skill_proposal");
    assert_eq!(proposal_item["source"], "skill_proposal");
    assert_eq!(proposal_item["title"], "Update skills/new-playbook.md");
    assert!(proposal_item["done_at"].is_null());

    // Approving the proposal closes the Inbox item and commits the skill
    client
        .ok(
            "memory.approve",
            json!({
                "company_id": company_id,
                "proposal_id": proposal_id,
            }),
        )
        .await;
    let inbox_after = client
        .ok("inbox.list", json!({"company_id": company_id}))
        .await;
    let closed_item = inbox_after["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["proposal_id"].as_str() == Some(proposal_id.as_str()))
        .unwrap();
    assert!(!closed_item["done_at"].is_null());

    // 4. Record thumbs-up feedback on the run -> updates stats and never wakes any run
    let fb = client
        .ok(
            "skills.feedback",
            json!({
                "company_id": company_id,
                "run_id": run_id,
                "rating": "up",
                "note": "Great follow-up",
                "skill_path": "skills/cold-outreach.md",
            }),
        )
        .await;
    assert_eq!(fb["feedback"]["rating"], "up");

    let run_ctx = client
        .ok(
            "skills.run_context",
            json!({
                "company_id": company_id,
                "run_id": run_id,
            }),
        )
        .await;
    assert_eq!(run_ctx["feedback"]["rating"], "up");
    assert_eq!(run_ctx["used_skills"].as_array().unwrap().len(), 2);

    let detail = client
        .ok(
            "skills.get",
            json!({
                "company_id": company_id,
                "path": "skills/cold-outreach.md",
            }),
        )
        .await;
    assert_eq!(detail["skill"]["summary"]["stats"]["uses"], 1);
    assert_eq!(detail["skill"]["summary"]["stats"]["thumbs_up"], 1);

    // Sync & remove external source
    client
        .ok(
            "skills.sources.sync",
            json!({ "company_id": company_id, "source_id": source_id }),
        )
        .await;
    client
        .ok(
            "skills.sources.remove",
            json!({ "company_id": company_id, "source_id": source_id }),
        )
        .await;

    server.stop().await;
}
