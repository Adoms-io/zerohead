//! Agent onboarding: creating an agent with an introduction task and `set_my_instructions`.

mod common;

use std::time::Duration;

use common::{Client, HoldingAdapter, TestServer, next_run, post};
use serde_json::{Value, json};
use zerohead_core::API_LEVEL;

async fn mcp_call(url: &str, token: &str, name: &str, arguments: Value) -> Result<String, String> {
    let (status, body) = post(
        url,
        Some(token),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments},
        }),
    )
    .await;
    assert_eq!(status, 200, "MCP tool call must return 200: {body}");
    let result = &body["result"];
    let text = result["content"][0]["text"]
        .as_str()
        .expect("tool text")
        .to_owned();
    if result["isError"] == true {
        Err(text)
    } else {
        Ok(text)
    }
}

async fn setup_company(client: &mut Client) -> String {
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    company_id
}

#[tokio::test]
async fn api_level_is_at_least_eight() {
    const { assert!(API_LEVEL >= 8) };
    let server = TestServer::start().await;
    let token = server.pair("Test").await;
    let mut client = server.connect().await;
    let login = client.ok("auth.login", json!({"token": token})).await;
    assert_eq!(login["server"]["api_level"], API_LEVEL);
    server.stop().await;
}

#[tokio::test]
async fn create_without_introduce_creates_no_task_and_no_run() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company_id = setup_company(&mut client).await;

    let created = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Engineer",
                "adapter": "claude_code",
            }),
        )
        .await;
    let agent_id = created["agent"]["id"].as_str().unwrap();

    // Also verify explicit introduce: false creates no task.
    client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Bo",
                "title": "Designer",
                "adapter": "claude_code",
                "introduce": false,
            }),
        )
        .await;

    tokio::time::sleep(Duration::from_millis(120)).await;
    let tasks = client
        .ok("tasks.list", json!({"company_id": company_id}))
        .await["tasks"]
        .as_array()
        .unwrap()
        .clone();
    assert!(tasks.is_empty(), "expected no tasks: {tasks:?}");

    let runs = client
        .ok(
            "runs.list",
            json!({"company_id": company_id, "agent_id": agent_id}),
        )
        .await["runs"]
        .as_array()
        .unwrap()
        .clone();
    assert!(runs.is_empty(), "expected no runs: {runs:?}");

    server.stop().await;
}

#[tokio::test]
async fn create_with_introduce_creates_task_wakes_once_and_runs_fake_agent() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company_id = setup_company(&mut client).await;

    let created = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Builds and tests backend code",
                "adapter": "claude_code",
                "adapter_config": {
                    "env": {
                        "ZEROHEAD_FAKE_SCENARIO": "introduce",
                        "ZEROHEAD_FAKE_INSTRUCTIONS": "Read company memory before coding.\nWrite small tests first.",
                    }
                },
                "introduce": true,
            }),
        )
        .await;
    let agent_id = created["agent"]["id"].as_str().unwrap().to_owned();

    // The introduction task exists and is assigned to Ada.
    let tasks = client
        .ok("tasks.list", json!({"company_id": company_id}))
        .await["tasks"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(tasks.len(), 1);
    let intro_task = &tasks[0];
    assert_eq!(
        intro_task["title"],
        "Get to know the company and write your instructions"
    );
    assert_eq!(intro_task["assignee_agent_id"], agent_id);
    let body = intro_task["description"].as_str().unwrap();
    for required_tool in [
        "memory_search",
        "memory_list",
        "memory_read",
        "task_comment",
        "set_my_instructions",
    ] {
        assert!(
            body.contains(required_tool),
            "intro task description must mention {required_tool}: {body}"
        );
    }

    // Wait for the one run to finish.
    let finished = client.event_named("run.finished").await;
    assert_eq!(finished["data"]["run"]["status"], "succeeded");
    assert_eq!(finished["data"]["run"]["task_id"], intro_task["id"]);

    // Wait several scheduler ticks and confirm nothing wakes Ada again.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let runs = client
        .ok(
            "runs.list",
            json!({"company_id": company_id, "agent_id": agent_id}),
        )
        .await["runs"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(runs.len(), 1, "expected exactly one run: {runs:?}");

    // Agent now has the instructions it wrote, attributed to itself.
    let agent = client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": agent_id}),
        )
        .await["agent"]
        .clone();
    assert_eq!(
        agent["instructions"],
        "Read company memory before coding.\nWrite small tests first."
    );
    assert_eq!(agent["instructions_author"], format!("agent:{agent_id}"));
    assert!(agent["instructions_updated_at"].as_i64().is_some());

    // Task was marked done by the fake agent.
    let task_after = client
        .ok(
            "tasks.get",
            json!({"company_id": company_id, "task_id": intro_task["id"]}),
        )
        .await["task"]
        .clone();
    assert_eq!(task_after["status"], "done");

    // Updating another field on the agent without touching instructions preserves the agent author.
    let unchanged_author = client
        .ok(
            "agents.update",
            json!({
                "company_id": company_id,
                "agent_id": agent_id,
                "heartbeat_interval_s": 3600,
                "instructions": agent["instructions"],
            }),
        )
        .await["agent"]
        .clone();
    assert_eq!(
        unchanged_author["instructions_author"],
        format!("agent:{agent_id}")
    );

    // Owner editing instructions switches the author to user.
    let owner_edited = client
        .ok(
            "agents.update",
            json!({
                "company_id": company_id,
                "agent_id": agent_id,
                "instructions": "Owner-edited instructions.",
            }),
        )
        .await["agent"]
        .clone();
    assert_eq!(owner_edited["instructions"], "Owner-edited instructions.");
    assert_eq!(owner_edited["instructions_author"], "user");

    server.stop().await;
}

#[tokio::test]
async fn set_my_instructions_sets_only_instructions_and_title_and_emits_event_and_activity() {
    let mut specs = None;
    let server = TestServer::start_with(|config| {
        specs = Some(HoldingAdapter::install(config));
        config.engine.max_runs = 4;
    })
    .await;
    let mut specs = specs.unwrap();
    let mut client = server.client().await;
    let company_id = setup_company(&mut client).await;

    let boss = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Boss",
                "title": "Lead",
                "adapter": "claude_code",
            }),
        )
        .await["agent"]
        .clone();

    let created = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Initial role",
                "reports_to": boss["id"],
                "adapter": "claude_code",
                "adapter_config": {"model": "sonnet"},
                "trust": "low",
                "heartbeat_interval_s": 600,
                "introduce": true,
            }),
        )
        .await["agent"]
        .clone();
    let agent_id = created["id"].as_str().unwrap().to_owned();

    let spec = next_run(&mut specs).await;
    let token = spec.mcp.unwrap().token;

    // Prompt describes set_my_instructions.
    assert!(
        spec.prompt.contains("set_my_instructions"),
        "prompt should mention set_my_instructions: {}",
        spec.prompt
    );

    // First call: set instructions with newline and tab, leaving title unchanged.
    let res = mcp_call(
        &server.url("/mcp"),
        &token,
        "set_my_instructions",
        json!({
            "instructions": "Step 1:\n\tCheck memory first.",
        }),
    )
    .await;
    assert!(res.is_ok(), "expected ok: {res:?}");

    // Wait for agent.updated event.
    let updated_ev = client.event_named("agent.updated").await;
    assert_eq!(updated_ev["data"]["agent"]["id"], agent_id);
    assert_eq!(
        updated_ev["data"]["agent"]["instructions"],
        "Step 1:\n\tCheck memory first."
    );
    assert_eq!(updated_ev["data"]["agent"]["title"], "Initial role");

    // Second call: also update title, and pass extra bogus fields that must be ignored.
    let res = mcp_call(
        &server.url("/mcp"),
        &token,
        "set_my_instructions",
        json!({
            "instructions": "Focus on Rust services.",
            "title": "Backend Engineer",
            "adapter": "process",
            "trust": "trusted",
            "status": "paused",
            "reports_to": null,
            "heartbeat_interval_s": 1,
            "agent_id": boss["id"],
        }),
    )
    .await;
    assert!(res.is_ok(), "expected ok: {res:?}");

    let agent_after = client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": agent_id}),
        )
        .await["agent"]
        .clone();
    assert_eq!(agent_after["instructions"], "Focus on Rust services.");
    assert_eq!(agent_after["title"], "Backend Engineer");
    assert_eq!(
        agent_after["instructions_author"],
        format!("agent:{agent_id}")
    );
    // Nothing else changed!
    assert_eq!(agent_after["adapter"], "claude_code");
    assert_eq!(agent_after["adapter_config"], json!({"model": "sonnet"}));
    assert_eq!(agent_after["trust"], "low");
    assert_eq!(agent_after["heartbeat_interval_s"], 600);
    assert_eq!(agent_after["status"], "active");
    assert_eq!(agent_after["reports_to"], boss["id"]);

    // Boss was untouched.
    let boss_after = client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": boss["id"]}),
        )
        .await["agent"]
        .clone();
    assert_eq!(boss_after["instructions"], "");
    assert_eq!(boss_after["title"], "Lead");

    // Activity log recorded the call with the agent as the actor.
    let activity = client
        .ok("activity.list", json!({"company_id": company_id}))
        .await["activity"]
        .as_array()
        .unwrap()
        .clone();
    let entry = activity
        .iter()
        .find(|row| row["action"] == "tool.set_my_instructions" && row["details"]["ok"] == true)
        .expect("tool.set_my_instructions activity entry");
    assert_eq!(entry["actor"], format!("agent:{agent_id}"));
    assert_eq!(entry["entity_type"], "agent");
    assert_eq!(entry["entity_id"], agent_id);

    server.stop().await;
}

#[tokio::test]
async fn set_my_instructions_is_refused_for_invalid_inputs_other_tasks_and_other_agents() {
    let mut specs = None;
    let server = TestServer::start_with(|config| {
        specs = Some(HoldingAdapter::install(config));
        config.engine.max_runs = 4;
    })
    .await;
    let mut specs = specs.unwrap();
    let mut client = server.client().await;
    let company_id = setup_company(&mut client).await;

    // Agent 1: Ada, created with introduce: true (holds intro run).
    let ada = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Engineer",
                "adapter": "claude_code",
                "introduce": true,
            }),
        )
        .await["agent"]
        .clone();
    let ada_id = ada["id"].as_str().unwrap().to_owned();
    let ada_intro_spec = next_run(&mut specs).await;
    let ada_intro_token = ada_intro_spec.mcp.unwrap().token;

    // Validation refusals during Ada's introduction run:
    // 1. Empty / whitespace-only instructions.
    assert!(
        mcp_call(
            &server.url("/mcp"),
            &ada_intro_token,
            "set_my_instructions",
            json!({"instructions": "   \n\t  "})
        )
        .await
        .is_err()
    );
    // 2. Instructions longer than 8000 characters.
    let too_long = "a".repeat(8001);
    assert!(
        mcp_call(
            &server.url("/mcp"),
            &ada_intro_token,
            "set_my_instructions",
            json!({"instructions": too_long})
        )
        .await
        .is_err()
    );
    // 3. Control characters other than newline and tab in instructions (e.g. NUL, BEL, CR, ESC).
    for bad in ["hi\0there", "hi\x07there", "hi\x1bthere", "hi\r\nthere"] {
        assert!(
            mcp_call(
                &server.url("/mcp"),
                &ada_intro_token,
                "set_my_instructions",
                json!({"instructions": bad})
            )
            .await
            .is_err(),
            "should refuse control char in {bad:?}"
        );
    }
    // 4. Title too long, empty, or with control characters.
    assert!(
        mcp_call(
            &server.url("/mcp"),
            &ada_intro_token,
            "set_my_instructions",
            json!({"instructions": "Valid.", "title": "t".repeat(201)})
        )
        .await
        .is_err()
    );
    assert!(
        mcp_call(
            &server.url("/mcp"),
            &ada_intro_token,
            "set_my_instructions",
            json!({"instructions": "Valid.", "title": "   "})
        )
        .await
        .is_err()
    );
    assert!(
        mcp_call(
            &server.url("/mcp"),
            &ada_intro_token,
            "set_my_instructions",
            json!({"instructions": "Valid.", "title": "Lead\x07Engineer"})
        )
        .await
        .is_err()
    );

    // None of those changed Ada.
    let ada_check = client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": ada_id}),
        )
        .await["agent"]
        .clone();
    assert_eq!(ada_check["instructions"], "");
    assert_eq!(ada_check["title"], "Engineer");

    // Exactly 8000 characters succeeds.
    let exact_8000 = "x".repeat(8000);
    assert!(
        mcp_call(
            &server.url("/mcp"),
            &ada_intro_token,
            "set_my_instructions",
            json!({"instructions": exact_8000})
        )
        .await
        .is_ok()
    );

    // Agent 2: Bo, created without introduce; runs a regular task -> refused.
    let bo = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Bo",
                "title": "Designer",
                "adapter": "claude_code",
            }),
        )
        .await["agent"]
        .clone();
    let bo_id = bo["id"].as_str().unwrap().to_owned();
    client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Regular task",
                "assignee_agent_id": bo_id,
            }),
        )
        .await;
    let bo_task_spec = next_run(&mut specs).await;
    let bo_task_token = bo_task_spec.mcp.unwrap().token;
    let err = mcp_call(
        &server.url("/mcp"),
        &bo_task_token,
        "set_my_instructions",
        json!({"instructions": "Trying on regular task."}),
    )
    .await
    .unwrap_err();
    assert!(
        err.to_lowercase().contains("introduction"),
        "expected plain introduction refusal: {err}"
    );

    // Agent 3: Cy, runs with NO task (manual run_now) -> refused.
    let cy = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Cy",
                "title": "Ops",
                "adapter": "claude_code",
            }),
        )
        .await["agent"]
        .clone();
    let cy_id = cy["id"].as_str().unwrap().to_owned();
    client
        .ok(
            "agents.run_now",
            json!({"company_id": company_id, "agent_id": cy_id}),
        )
        .await;
    let cy_spec = next_run(&mut specs).await;
    let cy_token = cy_spec.mcp.unwrap().token;
    assert!(
        mcp_call(
            &server.url("/mcp"),
            &cy_token,
            "set_my_instructions",
            json!({"instructions": "Trying without task."})
        )
        .await
        .is_err()
    );

    // Agent 4: Dan, given Ada's introduction task by reassignment -> STILL refused (not Dan's intro task).
    let dan = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Dan",
                "title": "QA",
                "adapter": "claude_code",
            }),
        )
        .await["agent"]
        .clone();
    let dan_id = dan["id"].as_str().unwrap().to_owned();
    let ada_intro_task_id = ada_intro_spec.task_id.unwrap();
    // Cancel Ada's run so the task checkout is released, then reassign to Dan.
    client
        .ok(
            "runs.cancel",
            json!({"company_id": company_id, "run_id": ada_intro_spec.run_id}),
        )
        .await;
    client.event_named("run.finished").await;
    client
        .ok(
            "tasks.update",
            json!({
                "company_id": company_id,
                "task_id": ada_intro_task_id,
                "assignee_agent_id": dan_id,
            }),
        )
        .await;
    let dan_spec = next_run(&mut specs).await;
    assert_eq!(dan_spec.agent_id, dan_id);
    assert_eq!(
        dan_spec.task_id.as_deref(),
        Some(ada_intro_task_id.as_str())
    );
    let dan_token = dan_spec.mcp.unwrap().token;
    assert!(
        mcp_call(
            &server.url("/mcp"),
            &dan_token,
            "set_my_instructions",
            json!({"instructions": "Dan hijacking Ada's intro task."})
        )
        .await
        .is_err()
    );

    // Bo, Cy, Dan all still have empty instructions.
    for id in [&bo_id, &cy_id, &dan_id] {
        let a = client
            .ok(
                "agents.get",
                json!({"company_id": company_id, "agent_id": id}),
            )
            .await["agent"]
            .clone();
        assert_eq!(a["instructions"], "");
    }

    server.stop().await;
}

#[tokio::test]
async fn failed_or_silent_introduction_run_is_never_retried() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company_id = setup_company(&mut client).await;

    // 1. Failing introduction run is never retried.
    let failing = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Failer",
                "title": "Engineer",
                "adapter": "claude_code",
                "adapter_config": {"env": {"ZEROHEAD_FAKE_SCENARIO": "fail"}},
                "introduce": true,
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let finished = client.event_named("run.finished").await;
    assert_eq!(finished["data"]["run"]["status"], "failed");

    // 2. Agent that finishes without calling set_my_instructions is never woken again.
    let silent = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Quiet",
                "title": "Engineer",
                "adapter": "claude_code",
                "adapter_config": {"env": {"ZEROHEAD_FAKE_SCENARIO": "text_only"}},
                "introduce": true,
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let finished = client.event_named("run.finished").await;
    assert_eq!(finished["data"]["run"]["status"], "succeeded");

    tokio::time::sleep(Duration::from_millis(200)).await;

    for id in [&failing, &silent] {
        let runs = client
            .ok(
                "runs.list",
                json!({"company_id": company_id, "agent_id": id}),
            )
            .await["runs"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(runs.len(), 1, "agent {id} must run only once: {runs:?}");
        let agent = client
            .ok(
                "agents.get",
                json!({"company_id": company_id, "agent_id": id}),
            )
            .await["agent"]
            .clone();
        assert_eq!(agent["instructions"], "");
    }

    server.stop().await;
}

#[tokio::test]
async fn introduction_respects_unconnected_harness() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;
    let company_id = setup_company(&mut client).await;

    let agent_id = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Engineer",
                "adapter": "claude_code",
                "introduce": true,
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    tokio::time::sleep(Duration::from_millis(120)).await;
    let runs = client
        .ok(
            "runs.list",
            json!({"company_id": company_id, "agent_id": agent_id}),
        )
        .await["runs"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        runs.is_empty(),
        "must not run while harness is disconnected"
    );

    server.stop().await;
}

/// What the run's log says, all of it, as one string.
async fn run_log_text(client: &mut Client, company_id: &str, run_id: &Value) -> String {
    client
        .ok(
            "runs.log",
            json!({"company_id": company_id, "run_id": run_id}),
        )
        .await["entries"]
        .to_string()
}

/// The New agent sheet sends `independent: true` with `introduce: true` when "Works on its own"
/// is on: the introduction runs once for such an agent, reads its own memory and not the
/// company's, and its instructions are its own.
#[tokio::test]
async fn an_agent_on_its_own_runs_its_introduction_once_and_writes_its_instructions() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company_id = setup_company(&mut client).await;
    // A page only company memory has: the introduction of an agent on its own never lists it.
    client
        .ok(
            "memory.write",
            json!({
                "company_id": company_id,
                "path": "decisions/aaa-company-only.md",
                "content": "# Company only\n\nOnly the team reads this.",
            }),
        )
        .await;

    let created = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Bo",
                "title": "Keeps my week in order",
                "adapter": "claude_code",
                "adapter_config": {
                    "env": {
                        "ZEROHEAD_FAKE_SCENARIO": "introduce",
                        "ZEROHEAD_FAKE_INSTRUCTIONS": "Ask the owner before booking anything.",
                    }
                },
                "independent": true,
                "introduce": true,
            }),
        )
        .await;
    let agent_id = created["agent"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["agent"]["independent"], true);

    // Independent agent's introduction is an opening chat thread, excluded from default tasks.list.
    let work_tasks = client
        .ok("tasks.list", json!({"company_id": company_id}))
        .await["tasks"]
        .as_array()
        .unwrap()
        .clone();
    assert!(work_tasks.is_empty(), "chat intro stays off the work board");

    let tasks = client
        .ok(
            "tasks.list",
            json!({"company_id": company_id, "kind": "chat"}),
        )
        .await["tasks"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(tasks.len(), 1);
    let intro_task = &tasks[0];
    assert_eq!(intro_task["title"], "Meet Bo");
    assert_eq!(intro_task["kind"], "chat");
    assert_eq!(intro_task["assignee_agent_id"], agent_id);
    // The app finds the introduction by this (`introductionUnderway` in `web/src/lib/team.ts`).
    assert_eq!(intro_task["created_at"], created["agent"]["created_at"]);
    assert_eq!(intro_task["created_by"], "user");

    let finished = client.event_named("run.finished").await;
    assert_eq!(finished["data"]["run"]["status"], "succeeded");
    assert_eq!(finished["data"]["run"]["task_id"], intro_task["id"]);
    let log = run_log_text(&mut client, &company_id, &finished["data"]["run"]["id"]).await;
    assert!(
        log.contains("memory_list"),
        "the introduction listed memory: {log}"
    );
    assert!(
        !log.contains("aaa-company-only"),
        "an agent on its own read company memory: {log}"
    );

    tokio::time::sleep(Duration::from_millis(200)).await;
    let runs = client
        .ok(
            "runs.list",
            json!({"company_id": company_id, "agent_id": agent_id}),
        )
        .await["runs"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(runs.len(), 1, "expected exactly one run: {runs:?}");

    let agent = client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": agent_id}),
        )
        .await["agent"]
        .clone();
    assert_eq!(
        agent["instructions"],
        "Ask the owner before booking anything."
    );
    assert_eq!(agent["instructions_author"], format!("agent:{agent_id}"));
    assert_eq!(agent["independent"], true);

    let task_after = client
        .ok(
            "tasks.get",
            json!({"company_id": company_id, "task_id": intro_task["id"]}),
        )
        .await["task"]
        .clone();
    assert_eq!(task_after["status"], "in_progress");

    // The control: a team agent's introduction does list the page, so the check above can fail.
    client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Engineer",
                "adapter": "claude_code",
                "adapter_config": {"env": {"ZEROHEAD_FAKE_SCENARIO": "introduce"}},
                "introduce": true,
            }),
        )
        .await;
    let finished = client.event_named("run.finished").await;
    assert_eq!(finished["data"]["run"]["status"], "succeeded");
    let log = run_log_text(&mut client, &company_id, &finished["data"]["run"]["id"]).await;
    assert!(
        log.contains("aaa-company-only"),
        "a team agent's introduction lists company memory: {log}"
    );

    server.stop().await;
}

/// "Wait before its first run" (`plan/16` §4): an agent created paused with its introduction has
/// its task and nothing else. No run starts until the owner resumes it, and then exactly one.
#[tokio::test]
async fn a_paused_agent_with_an_introduction_runs_only_after_resume_and_once() {
    const { assert!(API_LEVEL >= 14) };
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company_id = setup_company(&mut client).await;

    let created = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Builds and tests backend code",
                "adapter": "claude_code",
                "adapter_config": {
                    "env": {
                        "ZEROHEAD_FAKE_SCENARIO": "introduce",
                        "ZEROHEAD_FAKE_INSTRUCTIONS": "Read company memory before coding.",
                    }
                },
                "introduce": true,
                "paused": true,
            }),
        )
        .await;
    assert_eq!(created["agent"]["status"], "paused");
    let agent_id = created["agent"]["id"].as_str().unwrap().to_owned();
    let runs_of = json!({"company_id": company_id, "agent_id": agent_id});

    // The introduction task is there, assigned to Ada and still to do.
    let tasks = client
        .ok("tasks.list", json!({"company_id": company_id}))
        .await["tasks"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["assignee_agent_id"], agent_id);
    assert_eq!(tasks[0]["status"], "todo");

    // Many scheduler ticks later nothing has run, and Run now is refused for a paused agent.
    let run_now = json!({"company_id": company_id, "agent_id": agent_id});
    assert_eq!(client.fails("agents.run_now", run_now).await, "conflict");
    tokio::time::sleep(Duration::from_millis(400)).await;
    let runs = client.ok("runs.list", runs_of.clone()).await["runs"].clone();
    assert_eq!(runs, json!([]), "a paused agent must not run");
    let agent = client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": agent_id}),
        )
        .await["agent"]
        .clone();
    assert_eq!(agent["status"], "paused");
    assert_eq!(agent["instructions"], "");

    // Resume: the wakeup that waited starts the introduction.
    client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": agent_id, "status": "active"}),
        )
        .await;
    let finished = client.event_named("run.finished").await;
    assert_eq!(finished["data"]["run"]["status"], "succeeded");
    assert_eq!(finished["data"]["run"]["task_id"], tasks[0]["id"]);

    // And nothing wakes it a second time.
    tokio::time::sleep(Duration::from_millis(400)).await;
    let runs = client.ok("runs.list", runs_of).await["runs"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(runs.len(), 1, "expected exactly one run: {runs:?}");
    let agent = client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": agent_id}),
        )
        .await["agent"]
        .clone();
    assert_eq!(agent["instructions"], "Read company memory before coding.");

    server.stop().await;
}

/// `paused` without an introduction: the agent is made paused, with no task and no run.
#[tokio::test]
async fn a_paused_agent_without_an_introduction_is_paused_and_has_nothing_to_do() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company_id = setup_company(&mut client).await;

    let created = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Bo",
                "title": "Engineer",
                "adapter": "claude_code",
                "heartbeat_interval_s": 1,
                "paused": true,
            }),
        )
        .await;
    assert_eq!(created["agent"]["status"], "paused");
    let agent_id = created["agent"]["id"].as_str().unwrap();

    tokio::time::sleep(Duration::from_millis(400)).await;
    let tasks = client
        .ok("tasks.list", json!({"company_id": company_id}))
        .await["tasks"]
        .clone();
    assert_eq!(tasks, json!([]));
    let runs = client
        .ok(
            "runs.list",
            json!({"company_id": company_id, "agent_id": agent_id}),
        )
        .await["runs"]
        .clone();
    assert_eq!(runs, json!([]));

    server.stop().await;
}
