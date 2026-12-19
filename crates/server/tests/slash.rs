mod common;
use common::{Client, TestServer, fake_agent};
use serde_json::{Value, json};
use std::{fs, time::Duration};
use zerohead_core::{AdapterKind, AgentId, CompanyId, ErrorCode, HarnessConnection};

async fn run(client: &mut Client, ctx: &Value, input: &str) -> Value {
    let mut p = ctx.clone();
    p["input"] = json!(input);
    client.ok("slash.execute", p).await["outcome"].clone()
}

async fn refused(client: &mut Client, ctx: &Value, input: &str) {
    let mut p = ctx.clone();
    p["input"] = json!(input);
    assert_eq!(
        client.call("slash.execute", p).await.unwrap_err().code,
        ErrorCode::Invalid,
        "{input}"
    );
}

async fn company(client: &mut Client, name: &str) -> Value {
    client.ok("companies.create", json!({"name":name})).await["company"]["id"].clone()
}

#[tokio::test]
async fn refresh_omits_empty_cli_versions() {
    let server = TestServer::start_unconnected().await;
    server
        .server
        .store()
        .set_harness_connection(&HarnessConnection {
            harness: AdapterKind::Codex,
            path: "codex".into(),
            version: String::new(),
            connected_at: 1,
            settings_file: None,
        })
        .unwrap();
    let mut client = server.client().await;
    let result = client
        .ok(
            "harness.commands",
            json!({"harness":"codex","refresh":true}),
        )
        .await;
    let catalog = &result["catalogs"][0];
    assert_eq!(catalog["harness"], "codex");
    assert!(catalog.get("cli_version").is_none());
    server.stop().await;
}

#[tokio::test]
async fn discovery_refreshes_only_changed_commands_and_merges_passive_observations() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let root = server.dir.path().join("home/.claude/commands");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("local.md"), "Check $ARGUMENTS").unwrap();
    let params = json!({"harness":"claude_code","refresh":true});
    let first = client.ok("harness.commands", params.clone()).await;
    assert!(!first.to_string().contains("Check $ARGUMENTS"));
    assert!(!first.to_string().contains(".claude"));
    assert_eq!(
        client.event_named("harness.commands_updated").await["data"]["harness"],
        "claude_code"
    );
    assert_eq!(first, client.ok("harness.commands", params.clone()).await);
    assert!(client.no_event_within(Duration::from_millis(100)).await);
    let id = company(&mut client, "Example").await;
    let agent = client.ok("agents.create",json!({"company_id":id,"name":"Tester","title":"Tester","adapter":"claude_code","adapter_config":fake_agent("claude_commands")})).await["agent"]["id"].clone();
    client
        .ok("agents.run_now", json!({"company_id":id,"agent_id":agent}))
        .await;
    client.event_named("harness.commands_updated").await;
    let ctx = json!({"surface":"tasks","company_id":id,"agent_id":agent});
    let cached = client.ok("harness.commands", params.clone()).await;
    let commands = cached["catalogs"][0]["commands"].as_array().unwrap();
    assert!(
        commands
            .iter()
            .any(|c| c["name"] == "remote-review" && c["source"] == "passive")
    );
    assert!(!cached.to_string().contains("login"));
    assert_eq!(commands.iter().filter(|c| c["name"] == "local").count(), 1);
    assert!(
        run(&mut client, &ctx, "/claude:local changes").await["expanded_prompt_preview"]
            .as_str()
            .unwrap()
            .contains("Check changes")
    );
    fs::remove_file(root.join("local.md")).unwrap();
    let changed = client.ok("harness.commands", params).await;
    assert!(
        changed["catalogs"][0]["commands"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "local" && c["source"] == "passive")
    );
    server.stop().await;
}

#[tokio::test]
async fn chat_allows_reasoning_blocks_native_writes_and_keeps_literal_slashes() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let create = client
        .ok("standalone_chat.create", json!({"adapter":"antigravity"}))
        .await;
    let ctx = json!({"surface":"chat","chat_id":create["chat"]["id"]});
    let catalog = client.ok("slash.catalog", ctx.clone()).await;
    for unsafe_name in ["goal", "learn", "boost", "schedule", "browser", "teamwork"] {
        assert!(
            !catalog["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["name"] == unsafe_name)
        );
        refused(&mut client, &ctx, &format!("/{unsafe_name}")).await;
        refused(&mut client, &ctx, &format!("/agy:{unsafe_name}")).await;
    }
    for input in ["/plan", "/agy:grill-me now"] {
        let outcome = run(&mut client, &ctx, input).await;
        assert_eq!(
            outcome["invocation"]["execution_mode"],
            "native_passthrough"
        );
        assert_eq!(
            outcome["expanded_prompt_preview"],
            input.replace("agy:", "")
        );
    }
    for input in ["/usr/local/bin/foo", "/", "/unknown foo", "ordinary text"] {
        let outcome = run(&mut client, &ctx, input).await;
        assert_eq!(outcome["expanded_prompt_preview"], input);
        assert!(outcome.get("invocation").is_none());
    }
    for input in [
        "/model invalid-id",
        "/m --help",
        "/thinking ultra",
        "/new extra",
        "/adapter process",
        "/claude:review",
    ] {
        refused(&mut client, &ctx, input).await;
    }
    assert_eq!(
        run(&mut client, &ctx, "/mode auto").await["kind"],
        "control_notice"
    );
    assert_eq!(
        run(&mut client, &ctx, "/company OFF").await["kind"],
        "control_notice"
    );
    let id = company(&mut client, "Other").await;
    refused(
        &mut client,
        &json!({"surface":"chat","chat_id":ctx["chat_id"],"company_id":id}),
        "/company:review",
    )
    .await;
    let chat = client
        .ok("standalone_chat.create", json!({"adapter":"claude_code"}))
        .await;
    let claude = json!({"surface":"chat","chat_id":chat["chat"]["id"]});
    for name in [
        "login",
        "config",
        "vim",
        "terminal-setup",
        "permissions",
        "mcp",
        "init",
    ] {
        refused(&mut client, &claude, &format!("/{name}")).await;
    }
    server.stop().await;
}

#[tokio::test]
async fn qualified_commands_preserve_scope_and_recheck_membership_and_frontmatter() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let id = company(&mut client, "Example").await;
    let other = company(&mut client, "Other").await;
    let agent = client.ok("agents.create",json!({"company_id":id,"name":"Tester","title":"Tester","adapter":"codex","paused":true})).await["agent"]["id"].clone();
    let team = client
        .ok(
            "teams.create",
            json!({"company_id":id,"name":"Quality Engineering"}),
        )
        .await["team"]["id"]
        .clone();
    client
        .ok(
            "agents.update",
            json!({"company_id":id,"agent_id":agent,"team_id":team}),
        )
        .await;
    let ctx = json!({"surface":"tasks","company_id":id,"agent_id":agent});
    let path = format!("teams/{}/skills/review.md", team.as_str().unwrap());
    for (path, body) in [
        (path.as_str(), "team"),
        ("skills/review.md", "company"),
        ("skills/note.md", "note"),
        ("skills/model.md", "model"),
    ] {
        client
            .ok(
                "skills.save",
                json!({"company_id":id,"path":path,"frontmatter":{},"body":body}),
            )
            .await;
    }
    client.ok("personal_skills.save",json!({"path":"skills/review.md","frontmatter":{"surfaces":["tasks"]},"body":"personal $1 $ARGUMENTS"})).await;
    for (method, source) in [
        ("skills.sources.add", "company"),
        ("personal_skills.sources.add", "personal"),
    ] {
        let folder = server.dir.path().join(source);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("review.md"), format!("linked {source}")).unwrap();
        client
            .ok(
                method,
                json!({"company_id":id,"name":"Shared","path":folder}),
            )
            .await;
    }
    let listed = client.ok("slash.catalog", ctx.clone()).await;
    let review: Vec<_> = listed["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["name"] == "review")
        .collect();
    assert_eq!(
        review
            .iter()
            .map(|e| e["qualified_name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [
            "team:quality-engineering:review",
            "company:review",
            "personal:review",
            "ext:shared:review",
            "ext:shared:review:2",
            "codex:review"
        ]
    );
    assert_eq!(review[0]["requires_qualification"], false);
    assert!(
        review[1..]
            .iter()
            .all(|e| e["requires_qualification"] == true)
    );
    for (input, expected) in [
        ("/review", "team"),
        ("/company:review", "company"),
        ("/personal:review $2", "personal $2 $2"),
        ("/ext:shared:review", "linked company"),
        ("/ext:shared:review:2", "linked personal"),
        ("/codex:review", "Review the changes"),
    ] {
        let outcome = run(&mut client, &ctx, input).await;
        let text = outcome["expanded_prompt_preview"].as_str().unwrap();
        assert!(
            text.contains(expected)
                && text.contains("## Invoked skill")
                && text.contains("bypass approvals"),
            "{text}"
        );
    }
    assert_eq!(run(&mut client, &ctx, "/m").await["kind"], "control_notice");
    assert_eq!(
        run(&mut client, &ctx, "/company:model").await["invocation"]["kind"],
        "skill"
    );
    let bridge = json!({"surface":"bridge","company_id":id});
    assert_eq!(
        run(&mut client, &bridge, "/note buy milk").await["invocation"]["execution_mode"],
        "control_plane"
    );
    assert_eq!(
        run(&mut client, &bridge, "/company:note").await["invocation"]["skill_scope"],
        "company"
    );
    refused(&mut client, &bridge, "/personal:review").await;
    refused(&mut client, &bridge, "/codex:review").await;
    refused(&mut client, &json!({"surface":"chat"}), "/personal:review").await;
    assert_eq!(
        run(
            &mut client,
            &json!({"surface":"home_dock"}),
            "/personal:review test"
        )
        .await["invocation"]["skill_scope"],
        "personal"
    );
    assert!(
        client
            .call(
                "slash.execute",
                json!({"surface":"tasks","company_id":other,"agent_id":agent,"input":"/review"})
            )
            .await
            .is_err()
    );
    client
        .ok(
            "agents.update",
            json!({"company_id":id,"agent_id":agent,"team_id":null}),
        )
        .await;
    refused(&mut client, &ctx, "/team:quality-engineering:review").await;
    client.ok("skills.save",json!({"company_id":id,"path":"skills/review.md","frontmatter":{"applies_to":{"teams":[team]}},"body":"restricted"})).await;
    refused(&mut client, &ctx, "/company:review").await;
    client.ok("personal_skills.save",json!({"path":"skills/review.md","frontmatter":{"user_invocable":false},"body":"disabled"})).await;
    refused(&mut client, &ctx, "/personal:review").await;
    refused(
        &mut client,
        &json!({"surface":"tasks","skill_path":"skills/review.md"}),
        "/review",
    )
    .await;
    server.stop().await;
}

#[tokio::test]
async fn model_change_accepts_legacy_agent_secrets_without_exposing_them() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let id = company(&mut client, "Example").await;
    let created = client
        .ok(
            "agents.create",
            json!({
                "company_id":id, "name":"Tester", "title":"Tester", "adapter":"claude_code",
                "paused":true, "adapter_config":{"model":"opus"}
            }),
        )
        .await;
    let agent = &created["agent"]["id"];
    let db = server
        .server
        .store()
        .company(&CompanyId::from(id.as_str().unwrap()))
        .unwrap();
    let mut stored = db
        .get_agent(&AgentId::from(agent.as_str().unwrap()))
        .unwrap();
    stored.adapter_config["secrets"] = json!(["legacy-test-value"]);
    db.save_agent(&stored).unwrap();

    let ctx = json!({"surface":"assistants","company_id":id,"agent_id":agent});
    let outcome = run(&mut client, &ctx, "/model sonnet").await;
    assert_eq!(outcome["kind"], "confirm_required");
    assert!(!outcome.to_string().contains("legacy-test-value"));
    let confirmed = client
        .ok("slash.execute", outcome["action_payload"].clone())
        .await;
    assert_eq!(confirmed["outcome"]["kind"], "control_notice");
    assert!(!confirmed.to_string().contains("legacy-test-value"));
    assert_eq!(
        db.get_agent(&stored.id).unwrap().adapter_config["model"],
        json!("sonnet")
    );
    let fetched = client
        .ok("agents.get", json!({"company_id":id,"agent_id":agent}))
        .await;
    assert_eq!(fetched["agent"]["adapter_config"]["model"], json!("sonnet"));
    assert!(!fetched.to_string().contains("legacy-test-value"));
    server.stop().await;
}

#[tokio::test]
async fn task_reads_overrides_and_requires_confirmation_before_dispatching_agent_changes() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let id = company(&mut client, "Example").await;
    let agent = client.ok("agents.create",json!({"company_id":id,"name":"Tester","title":"Tester","adapter":"claude_code","paused":true,"adapter_config":{"model":"opus"}})).await["agent"]["id"].clone();
    let task = client.ok("tasks.create",json!({"company_id":id,"title":"Test","assignee_agent_id":agent,"model_override":"sonnet","effort_override":"low"})).await["task"]["id"].clone();
    let ctx = json!({"surface":"tasks","company_id":id,"task_id":task});
    for (input, expected) in [("/model", "sonnet"), ("/effort", "low")] {
        assert!(
            run(&mut client, &ctx, input).await["notice"]
                .as_str()
                .unwrap()
                .contains(expected)
        );
    }
    for input in ["/m sonnet", "/thinking high", "/mode plan"] {
        let outcome = run(&mut client, &ctx, input).await;
        assert_eq!(outcome["kind"], "confirm_required");
        assert_eq!(outcome["action_payload"]["agent_id"], agent);
        let confirmed = client
            .ok("slash.execute", outcome["action_payload"].clone())
            .await;
        assert_eq!(confirmed["outcome"]["kind"], "control_notice");
    }
    for input in [
        "/model invalid-id",
        "/effort bad",
        "/mode bypassPermissions",
    ] {
        refused(&mut client, &ctx, input).await;
    }
    let stored = client
        .ok("agents.get", json!({"company_id":id,"agent_id":agent}))
        .await;
    assert_eq!(stored["agent"]["adapter_config"]["model"], json!("sonnet"));
    assert_eq!(stored["agent"]["adapter_config"]["effort"], json!("high"));
    assert_eq!(
        stored["agent"]["adapter_config"]["permission_mode"],
        json!("plan")
    );
    let stored_task = client
        .ok("tasks.get", json!({"company_id":id,"task_id":task}))
        .await;
    assert_eq!(stored_task["task"]["model_override"], json!("sonnet"));
    assert_eq!(stored_task["task"]["effort_override"], json!("low"));
    server.stop().await;
}

#[tokio::test]
async fn independent_agent_uses_own_memory_and_truncates_expansion_on_a_character_boundary() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let id = company(&mut client, "Example").await;
    let agent = client.ok("agents.create",json!({"company_id":id,"name":"Tester","title":"Tester","adapter":"codex","independent":true,"paused":true})).await["agent"]["id"].clone();
    let ctx = json!({"surface":"assistants","company_id":id,"agent_id":agent});
    client.ok("skills.save",json!({"company_id":id,"agent_id":agent,"path":"skills/check.md","frontmatter":{},"body":"$1 ".repeat(10000)})).await;
    client
        .ok(
            "skills.save",
            json!({"company_id":id,"path":"skills/check.md","frontmatter":{},"body":"company"}),
        )
        .await;
    client
        .ok(
            "personal_skills.save",
            json!({"path":"skills/check.md","frontmatter":{},"body":"personal"}),
        )
        .await;
    let out = run(&mut client, &ctx, "/check 🧭").await;
    assert_eq!(out["invocation"]["skill_scope"], "agent");
    let expanded = out["expanded_prompt_preview"].as_str().unwrap();
    assert!(
        expanded.contains("🧭") && expanded.contains("truncated") && expanded.len() < 17 * 1024
    );
    refused(&mut client, &ctx, "/company:check").await;
    assert_eq!(
        run(&mut client, &ctx, "/personal:check").await["invocation"]["skill_scope"],
        "personal"
    );
    server.stop().await;
}

async fn wait_for_standalone_done(client: &mut Client, chat_id: &str) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let frame = tokio::time::timeout(remaining, client.frame())
            .await
            .expect("timed out waiting for standalone_chat.updated")
            .expect("socket closed");
        if frame["event"] == "standalone_chat.updated"
            && frame["data"]["chat"]["id"] == chat_id
            && let Some(msg) = frame["data"].get("message")
            && msg["role"] == "assistant"
            && msg["status"] != "running"
        {
            return msg.clone();
        }
    }
}

#[tokio::test]
async fn standalone_chat_control_commands_persist_notices_and_reset_context() {
    assert_eq!(zerohead_core::SLASH_DISPATCH_API_LEVEL, 56);
    const { assert!(zerohead_core::API_LEVEL >= zerohead_core::SLASH_DISPATCH_API_LEVEL) };

    let server = TestServer::start().await;
    let mut client = server.client().await;
    let co_id = company(&mut client, "Acme").await;
    let created = client
        .ok("standalone_chat.create", json!({"adapter":"claude_code"}))
        .await;
    let chat_id = created["chat"]["id"].as_str().unwrap().to_owned();
    let ctx = json!({"surface":"chat","chat_id":chat_id});

    // Save a personal skill so /skills finds it.
    client
        .ok(
            "personal_skills.save",
            json!({"path":"skills/hello.md","frontmatter":{"name":"Hello skill","description":"Say hi"},"body":"Greet $ARGUMENTS"}),
        )
        .await;

    // /model via slash.execute
    let out = run(&mut client, &ctx, "/model sonnet").await;
    assert_eq!(out["kind"], "control_notice");
    assert_eq!(out["updated_chat"]["model"], "sonnet");
    assert_eq!(out["message"]["role"], "assistant");
    assert_eq!(out["message"]["status"], "complete");
    assert!(out["message"]["adapter"].is_null());
    assert_eq!(out["message"]["message_kind"], "command_notice");
    assert_eq!(out["message"]["invocation"]["command"], "/model");

    // /effort via standalone_chat.send behaves identically
    let sent = client
        .ok(
            "standalone_chat.send",
            json!({"chat_id":chat_id,"content":"/effort high"}),
        )
        .await;
    assert_eq!(sent["assistant_message"]["message_kind"], "command_notice");
    assert_eq!(sent["user_message"]["id"], sent["assistant_message"]["id"]);

    // /company attach & detach
    let out = run(&mut client, &ctx, "/company Acme").await;
    assert_eq!(out["kind"], "control_notice");
    assert_eq!(out["updated_chat"]["company_id"], co_id);
    let out = run(&mut client, &ctx, "/company off").await;
    assert_eq!(out["kind"], "control_notice");
    assert!(out["updated_chat"]["company_id"].is_null());

    // /cost, /skills, /stop (idle), /harness
    assert!(
        run(&mut client, &ctx, "/cost").await["notice"]
            .as_str()
            .unwrap()
            .contains("Tokens:")
    );
    assert!(
        run(&mut client, &ctx, "/skills").await["notice"]
            .as_str()
            .unwrap()
            .contains("/hello")
    );
    assert!(
        run(&mut client, &ctx, "/stop").await["notice"]
            .as_str()
            .unwrap()
            .contains("No reply")
    );
    let out = run(&mut client, &ctx, "/harness codex").await;
    assert_eq!(out["kind"], "control_notice");
    assert_eq!(out["updated_chat"]["adapter"], "codex");
    // Model/effort cleared on harness switch.
    assert!(out["updated_chat"]["model"].is_null());
    assert!(out["updated_chat"]["effort"].is_null());

    // /new clears session and sets context_reset_before_message_id
    let cid = zerohead_core::StandaloneChatId::from(chat_id.clone());
    server
        .server
        .store()
        .set_standalone_chat_session(&cid, Some("sess-old"))
        .unwrap();
    let out = run(&mut client, &ctx, "/new").await;
    assert_eq!(out["kind"], "control_notice");
    let stored = server
        .server
        .store()
        .get_standalone_chat_internal(&cid)
        .unwrap();
    assert!(stored.harness_session_id.is_none());
    assert!(stored.context_reset_before_message_id.is_some());

    // Command notices are excluded from prompt history loading.
    let (_s, u, a, _) = server
        .server
        .store()
        .begin_standalone_chat_turn(&cid, "After reset", None)
        .unwrap();
    let prior = server
        .server
        .store()
        .recent_standalone_chat_messages(&cid, &u.id, 50)
        .unwrap();
    assert!(
        prior.is_empty(),
        "expected empty prior after /new, got {prior:?}"
    );

    // /stop while a turn is running does not collide with the partial unique index.
    let stop_out = run(&mut client, &ctx, "/stop").await;
    assert_eq!(stop_out["kind"], "control_notice");
    assert_eq!(stop_out["message"]["message_kind"], "command_notice");
    let _ = server.server.store().finish_standalone_chat_turn(
        &cid,
        &a.id,
        zerohead_store::StandaloneChatFinish {
            content: String::new(),
            status: zerohead_core::StandaloneChatMessageStatus::Cancelled,
            error: None,
            input_tokens: None,
            output_tokens: None,
            cost_e7: None,
        },
    );

    server.stop().await;
}

#[tokio::test]
async fn standalone_chat_compact_and_skill_expansion_and_literal_slash() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let created = client
        .ok("standalone_chat.create", json!({"adapter":"claude_code"}))
        .await;
    let chat_id = created["chat"]["id"].as_str().unwrap().to_owned();
    let cid = zerohead_core::StandaloneChatId::from(chat_id.clone());
    let ctx = json!({"surface":"chat","chat_id":chat_id});

    // Empty chat /compact short-circuits synchronously.
    let empty_compact = run(&mut client, &ctx, "/compact").await;
    assert_eq!(empty_compact["kind"], "control_notice");
    assert!(
        empty_compact["notice"]
            .as_str()
            .unwrap()
            .contains("Nothing to compact")
    );

    // Save a personal skill and invoke it via standalone_chat.send.
    client
        .ok(
            "personal_skills.save",
            json!({
                "path":"skills/greet.md",
                "frontmatter":{"name":"Greet","description":"Greeting"},
                "body":"SUPER_SECRET_SKILL_BODY_MARKER for $ARGUMENTS"
            }),
        )
        .await;
    let sent = client
        .ok(
            "standalone_chat.send",
            json!({"chat_id":chat_id,"content":"/greet Alice"}),
        )
        .await;
    // Visible user bubble stores compact text, NOT raw skill Markdown.
    assert_eq!(sent["user_message"]["content"], "/greet Alice");
    assert!(
        !sent["user_message"]["content"]
            .as_str()
            .unwrap()
            .contains("SUPER_SECRET_SKILL_BODY_MARKER")
    );
    assert_eq!(sent["user_message"]["invocation"]["kind"], "skill");
    assert_eq!(
        sent["user_message"]["invocation"]["skill_scope"],
        "personal"
    );
    let done = wait_for_standalone_done(&mut client, &chat_id).await;
    assert_eq!(done["status"], "complete");
    // Normal assistant replies never carry invocation or command_notice.
    assert!(done.get("invocation").is_none());
    assert!(done.get("message_kind").is_none());

    // Personal skill use was logged.
    let stats = server.server.store().personal_skill_stats_map().unwrap();
    assert_eq!(stats.get("skills/greet.md").map(|s| s.uses), Some(1));

    // Literal slash passes through verbatim with no invocation.
    let lit = client
        .ok(
            "standalone_chat.send",
            json!({"chat_id":chat_id,"content":"/usr/local/bin/foo"}),
        )
        .await;
    assert_eq!(lit["user_message"]["content"], "/usr/local/bin/foo");
    assert!(lit["user_message"].get("invocation").is_none());
    let _ = wait_for_standalone_done(&mut client, &chat_id).await;

    // Now /compact runs a single compaction turn and stores compaction_summary.
    server
        .server
        .store()
        .set_standalone_chat_session(&cid, Some("sess-before-compact"))
        .unwrap();
    let comp = run(&mut client, &ctx, "/compact focus on greeting").await;
    assert_eq!(comp["kind"], "control_notice");
    assert_eq!(comp["message"]["status"], "running");
    let comp_done = wait_for_standalone_done(&mut client, &chat_id).await;
    assert_eq!(comp_done["status"], "complete");
    assert_eq!(comp_done["message_kind"], "command_notice");
    assert!(comp_done["adapter"].is_null());
    assert!(comp_done["content"].as_str().unwrap().contains("Compacted"));
    let stored = server
        .server
        .store()
        .get_standalone_chat_internal(&cid)
        .unwrap();
    assert!(
        stored
            .compaction_summary
            .as_deref()
            .is_some_and(|s| !s.is_empty())
    );
    assert!(stored.compacted_up_to_message_id.is_some());
    assert!(stored.harness_session_id.is_none());

    server.stop().await;
}

#[tokio::test]
async fn assistants_and_tasks_inject_invoked_skill_and_log_uses_and_controls() {
    let mut specs = None;
    let server = TestServer::start_with(|config| {
        specs = Some(common::HoldingAdapter::install(config));
    })
    .await;
    let mut specs = specs.unwrap();
    let mut client = server.client().await;

    let co_id = company(&mut client, "Example").await;
    let cid = CompanyId::from(co_id.as_str().unwrap());
    let team_id = client
        .ok("teams.create", json!({"company_id":co_id,"name":"Core"}))
        .await["team"]["id"]
        .clone();
    let worker_id = client
        .ok(
            "agents.create",
            json!({
                "company_id":co_id,"name":"Worker","title":"Dev",
                "adapter":"antigravity","adapter_config":{}
            }),
        )
        .await["agent"]["id"]
        .clone();
    let assistant_id = client
        .ok(
            "agents.create",
            json!({
                "company_id":co_id,"name":"Helper","title":"Assistant",
                "adapter":"claude_code","independent":true,"adapter_config":{}
            }),
        )
        .await["agent"]["id"]
        .clone();

    client
        .ok(
            "skills.save",
            json!({
                "company_id":co_id,"path":"skills/review.md",
                "frontmatter":{"name":"Review","description":"Code review"},
                "body":"REVIEW_PLAYBOOK_BODY target=$ARGUMENTS"
            }),
        )
        .await;
    let team_skill_path = format!("teams/{}/skills/secret.md", team_id.as_str().unwrap());
    client
        .ok(
            "skills.save",
            json!({
                "company_id":co_id,"path":team_skill_path,
                "frontmatter":{"name":"Secret"},
                "body":"TEAM_SECRET"
            }),
        )
        .await;
    client
        .ok(
            "personal_skills.save",
            json!({
                "path":"skills/my-personal.md",
                "frontmatter":{"name":"My personal"},
                "body":"PERSONAL_ONLY_BODY"
            }),
        )
        .await;

    // Unauthorized scope crossing on tasks.create is rejected.
    let err = client
        .call(
            "tasks.create",
            json!({
                "company_id":co_id,"title":"/team:core:secret check",
                "assignee_agent_id":worker_id
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);

    // Control command on tasks.create is rejected.
    let err = client
        .call(
            "tasks.create",
            json!({
                "company_id":co_id,"title":"/model sonnet",
                "assignee_agent_id":worker_id
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);

    // Plain task does NOT get personal skill in passive catalog.
    client
        .ok(
            "tasks.create",
            json!({"company_id":co_id,"title":"Plain task","assignee_agent_id":worker_id}),
        )
        .await;
    let plain_spec = common::next_run(&mut specs).await;
    assert!(!plain_spec.prompt.contains("PERSONAL_ONLY_BODY"));
    assert!(!plain_spec.prompt.contains("## Invoked skill"));
    // Cancel the held run using /stop!
    let stop_out = run(
        &mut client,
        &json!({"surface":"tasks","company_id":co_id,"agent_id":worker_id}),
        "/stop",
    )
    .await;
    assert_eq!(stop_out["kind"], "control_notice");
    assert!(stop_out["notice"].as_str().unwrap().contains("Stopped"));

    // Task created with /review injects ## Invoked skill, SKILLS_NOTICE, disable_slash_commands, and logs skill_uses.
    let task_res = client
        .ok(
            "tasks.create",
            json!({
                "company_id":co_id,"title":"/review auth.rs",
                "assignee_agent_id":worker_id
            }),
        )
        .await;
    assert_eq!(task_res["task"]["invoked_skill_path"], "skills/review.md");
    assert_eq!(task_res["task"]["invocation"]["command"], "/review");
    let review_spec = common::next_run(&mut specs).await;
    assert!(review_spec.prompt.contains("## Invoked skill: Review"));
    assert!(
        review_spec
            .prompt
            .contains("REVIEW_PLAYBOOK_BODY target=auth.rs")
    );
    assert!(review_spec.prompt.contains("bypass approvals"));
    assert_eq!(review_spec.config["disable_slash_commands"], json!(true));
    let db = server.server.store().company(&cid).unwrap();
    let uses = db
        .list_skill_uses_for_run(&zerohead_core::RunId::from(review_spec.run_id.clone()))
        .unwrap();
    assert!(uses.iter().any(|u| u.skill_path == "skills/review.md"));

    // /cost and /skills on tasks surface
    assert!(
        run(
            &mut client,
            &json!({"surface":"tasks","company_id":co_id,"task_id":task_res["task"]["id"]}),
            "/cost"
        )
        .await["notice"]
            .as_str()
            .unwrap()
            .contains("Tokens:")
    );
    assert!(
        run(
            &mut client,
            &json!({"surface":"tasks","company_id":co_id,"agent_id":worker_id}),
            "/skills"
        )
        .await["notice"]
            .as_str()
            .unwrap()
            .contains("/review")
    );

    // /new on assistants creates a new empty thread with no wakeup.
    let new_out = run(
        &mut client,
        &json!({"surface":"assistants","company_id":co_id,"agent_id":assistant_id}),
        "/new",
    )
    .await;
    assert_eq!(new_out["kind"], "control_notice");
    let thread_id = new_out["created_thread_id"].as_str().unwrap().to_owned();

    // assistants.send_message with /personal:my-personal stores invocation and injects into prompt.
    let msg_res = client
        .ok(
            "assistants.send_message",
            json!({
                "company_id":co_id,"thread_id":thread_id,
                "body":"/personal:my-personal help"
            }),
        )
        .await;
    assert_eq!(msg_res["comment"]["invocation"]["skill_scope"], "personal");
    let asst_spec = common::next_run(&mut specs).await;
    assert!(asst_spec.prompt.contains("PERSONAL_ONLY_BODY"));
    assert!(asst_spec.prompt.contains("## Invoked skill: My personal"));
    let p_stats = server.server.store().personal_skill_stats_map().unwrap();
    assert!(
        p_stats
            .get("skills/my-personal.md")
            .is_some_and(|s| s.uses >= 1)
    );

    // ConfirmRequired returned as Conflict if sent directly to assistants.send_message.
    let err = client
        .call(
            "assistants.send_message",
            json!({
                "company_id":co_id,"thread_id":thread_id,
                "body":"/model sonnet"
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);

    server.stop().await;
}
