//! Agents that work on their own (`plan/14`): the refusals that keep them outside the team, their
//! own memory through `memory.*` with `agent_id`, and the isolation of the four memory tools in
//! both directions. The isolation is a security property, so each memory holds the same path
//! with different words: a wrong route shows as the wrong words, not only as "not found".

mod common;

use common::{Client, HoldingAdapter, TestServer, next_run, post};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;
use zerohead_runner::RunSpec;

struct Setup {
    server: TestServer,
    client: Client,
    specs: UnboundedReceiver<RunSpec>,
    company_id: String,
}

async fn setup() -> Setup {
    let mut specs = None;
    let server = TestServer::start_with(|config| {
        specs = Some(HoldingAdapter::install(config));
        config.engine.max_runs = 4;
    })
    .await;
    let mut client = server.client().await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    Setup {
        server,
        client,
        specs: specs.unwrap(),
        company_id,
    }
}

impl Setup {
    async fn agent(&mut self, name: &str, extra: Value) -> Value {
        let mut params = json!({
            "company_id": self.company_id,
            "name": name,
            "title": "Assistant",
            "adapter": "claude_code",
        });
        params
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        self.client.ok("agents.create", params).await["agent"].clone()
    }

    /// Gives the agent a task, which starts a run that holds, and returns that run's tool token
    /// and prompt.
    async fn run(&mut self, agent: &Value) -> (String, String) {
        let task = json!({"company_id": self.company_id, "title": "Help", "assignee_agent_id": agent["id"]});
        self.client.ok("tasks.create", task).await;
        let spec = next_run(&mut self.specs).await;
        (spec.mcp.unwrap().token, spec.prompt)
    }

    async fn update(
        &mut self,
        agent: &Value,
        patch: Value,
    ) -> Result<Value, zerohead_core::RpcError> {
        let mut params = json!({"company_id": self.company_id, "agent_id": agent["id"]});
        params
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        self.client.call("agents.update", params).await
    }

    /// A `memory.*` call on company memory (`agent: None`) or on that agent's own.
    async fn memory(
        &mut self,
        method: &str,
        agent: Option<&Value>,
        params: Value,
    ) -> Result<Value, zerohead_core::RpcError> {
        let mut full = json!({"company_id": self.company_id});
        if let Some(agent) = agent {
            full["agent_id"] = agent["id"].clone();
        }
        full.as_object_mut()
            .unwrap()
            .extend(params.as_object().unwrap().clone());
        self.client.call(method, full).await
    }

    async fn write(&mut self, agent: Option<&Value>, path: &str, content: &str) {
        self.memory(
            "memory.write",
            agent,
            json!({"path": path, "content": content}),
        )
        .await
        .unwrap();
    }
}

/// Calls a tool with a run's token: `Ok(text)`, or `Err(text)` when the tool refused.
async fn tool(
    server: &TestServer,
    token: &str,
    name: &str,
    arguments: Value,
) -> Result<String, String> {
    let (status, body) = post(
        &server.url("/mcp"),
        Some(token),
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let result = &body["result"];
    let text = result["content"][0]["text"].as_str().unwrap().to_owned();
    if result["isError"] == true {
        Err(text)
    } else {
        Ok(text)
    }
}

/// The `memory.changed` event of a change to this page.
async fn changed(client: &mut Client, path: &str) -> Value {
    loop {
        let event = client.event_named("memory.changed").await;
        if event["data"]["change"]["paths"][0]["path"] == path {
            return event;
        }
    }
}

fn code(error: &zerohead_core::RpcError) -> String {
    zerohead_core::enum_str(&error.code)
}

#[tokio::test]
async fn an_agent_on_its_own_stays_outside_the_team() {
    let mut s = setup().await;
    let boss = s.agent("Boss", json!({})).await;
    let bo = s.agent("Bo", json!({"independent": true})).await;
    assert_eq!(bo["independent"], true);
    assert!(
        boss.get("independent").is_none(),
        "left out when false: {boss}"
    );

    // It cannot be created with a manager.
    let refused = s
        .client
        .call(
            "agents.create",
            json!({"company_id": s.company_id, "name": "Cy", "title": "Assistant",
                   "adapter": "claude_code", "independent": true, "reports_to": boss["id"]}),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&refused), "invalid");

    // It cannot be given a manager while it works on its own.
    let refused = s
        .update(&bo, json!({"reports_to": boss["id"]}))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), "invalid");
    assert_eq!(
        refused.message,
        "Bo works on its own. Turn that off before giving it a manager."
    );

    // Nobody can report to it, on create or on update.
    let refused = s
        .client
        .call(
            "agents.create",
            json!({"company_id": s.company_id, "name": "Dee", "title": "Assistant",
                   "adapter": "claude_code", "reports_to": bo["id"]}),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&refused), "invalid");
    assert!(
        refused.message.contains("Bo works on its own"),
        "{}",
        refused.message
    );
    let refused = s
        .update(&boss, json!({"reports_to": bo["id"]}))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), "invalid");

    // It cannot be turned on for an agent with a manager, or one with reports.
    let worker = s.agent("Worker", json!({"reports_to": boss["id"]})).await;
    let refused = s
        .update(&worker, json!({"independent": true}))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), "invalid");
    assert_eq!(
        refused.message,
        "Worker has a manager. Move it to report to you before it works on its own."
    );
    let refused = s
        .update(&boss, json!({"independent": true}))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), "invalid");
    assert!(
        refused.message.contains("reports to Boss"),
        "{}",
        refused.message
    );

    // The final state counts: no manager and on, in one call, is allowed.
    let moved = s
        .update(&worker, json!({"reports_to": null, "independent": true}))
        .await
        .unwrap();
    assert_eq!(moved["agent"]["independent"], true);
    assert!(moved["agent"]["reports_to"].is_null());
    // And off then a manager, in one call, too.
    let back = s
        .update(
            &worker,
            json!({"reports_to": boss["id"], "independent": false}),
        )
        .await
        .unwrap();
    assert!(back["agent"].get("independent").is_none());
    s.server.stop().await;
}

#[tokio::test]
async fn the_four_memory_tools_reach_only_the_callers_own_memory() {
    let mut s = setup().await;
    let bo = s.agent("Bo", json!({"independent": true})).await;
    let team = s.agent("Tess", json!({})).await;
    // The same path in both memories, with different words, and one page only in each.
    s.write(
        None,
        "knowledge/billing.md",
        "# Billing\n\nCompany: invoices in euros.",
    )
    .await;
    s.write(
        None,
        "knowledge/only-company.md",
        "# Roadmap\n\nCompany plans kumquat.",
    )
    .await;
    s.write(
        Some(&bo),
        "knowledge/billing.md",
        "# Billing\n\nBo: invoices in dollars.",
    )
    .await;
    s.write(
        Some(&bo),
        "knowledge/only-bo.md",
        "# Trip\n\nBo plans persimmon.",
    )
    .await;
    let (bo_token, bo_prompt) = s.run(&bo).await;
    let (team_token, team_prompt) = s.run(&team).await;
    assert!(
        bo_prompt.contains("working directly for the owner"),
        "{bo_prompt}"
    );
    assert!(
        team_prompt.contains("working at a company"),
        "{team_prompt}"
    );
    let server = &s.server;

    // memory_read
    let read = tool(
        server,
        &bo_token,
        "memory_read",
        json!({"path": "knowledge/billing.md"}),
    )
    .await
    .unwrap();
    assert!(
        read.contains("dollars") && !read.contains("euros"),
        "{read}"
    );
    let read = tool(
        server,
        &team_token,
        "memory_read",
        json!({"path": "knowledge/billing.md"}),
    )
    .await
    .unwrap();
    assert!(
        read.contains("euros") && !read.contains("dollars"),
        "{read}"
    );
    assert!(
        tool(
            server,
            &bo_token,
            "memory_read",
            json!({"path": "knowledge/only-company.md"})
        )
        .await
        .is_err()
    );
    assert!(
        tool(
            server,
            &team_token,
            "memory_read",
            json!({"path": "knowledge/only-bo.md"})
        )
        .await
        .is_err()
    );

    // memory_list
    let list = tool(server, &bo_token, "memory_list", json!({}))
        .await
        .unwrap();
    assert!(
        list.contains("only-bo") && !list.contains("only-company"),
        "{list}"
    );
    let list = tool(server, &team_token, "memory_list", json!({}))
        .await
        .unwrap();
    assert!(
        list.contains("only-company") && !list.contains("only-bo"),
        "{list}"
    );

    // memory_search
    let hits = tool(
        server,
        &bo_token,
        "memory_search",
        json!({"query": "kumquat"}),
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&hits).unwrap()["hits"],
        json!([]),
        "{hits}"
    );
    let hits = tool(
        server,
        &bo_token,
        "memory_search",
        json!({"query": "persimmon"}),
    )
    .await
    .unwrap();
    assert!(hits.contains("only-bo"), "{hits}");
    let hits = tool(
        server,
        &team_token,
        "memory_search",
        json!({"query": "persimmon"}),
    )
    .await
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&hits).unwrap()["hits"],
        json!([]),
        "{hits}"
    );
    let hits = tool(
        server,
        &team_token,
        "memory_search",
        json!({"query": "kumquat"}),
    )
    .await
    .unwrap();
    assert!(hits.contains("only-company"), "{hits}");

    // memory_write
    tool(
        server,
        &bo_token,
        "memory_write",
        json!({"path": "skills/bo.md", "content": "# Bo's skill", "message": "add"}),
    )
    .await
    .unwrap();
    tool(
        server,
        &team_token,
        "memory_write",
        json!({"path": "skills/tess.md", "content": "# Tess's skill", "message": "add"}),
    )
    .await
    .unwrap();
    let event = changed(&mut s.client, "skills/bo.md").await;
    assert_eq!(event["data"]["agent_id"], bo["id"], "{event}");
    let event = changed(&mut s.client, "skills/tess.md").await;
    assert!(event["data"].get("agent_id").is_none(), "{event}");
    assert!(
        s.memory("memory.read", Some(&bo), json!({"path": "skills/bo.md"}))
            .await
            .is_ok()
    );
    assert_eq!(
        code(
            &s.memory("memory.read", None, json!({"path": "skills/bo.md"}))
                .await
                .unwrap_err()
        ),
        "not_found"
    );
    assert!(
        s.memory("memory.read", None, json!({"path": "skills/tess.md"}))
            .await
            .is_ok()
    );
    assert_eq!(
        code(
            &s.memory("memory.read", Some(&bo), json!({"path": "skills/tess.md"}))
                .await
                .unwrap_err()
        ),
        "not_found"
    );

    // Switched off, the same run's next call uses company memory; its own memory is kept.
    s.update(&bo, json!({"independent": false})).await.unwrap();
    let read = tool(
        &s.server,
        &bo_token,
        "memory_read",
        json!({"path": "knowledge/billing.md"}),
    )
    .await
    .unwrap();
    assert!(read.contains("euros"), "{read}");
    let kept = s
        .memory(
            "memory.read",
            Some(&bo),
            json!({"path": "knowledge/only-bo.md"}),
        )
        .await
        .unwrap();
    assert!(
        kept["page"]["content"]
            .as_str()
            .unwrap()
            .contains("persimmon")
    );
    assert!(
        s.memory("memory.read", None, json!({"path": "knowledge/only-bo.md"}))
            .await
            .is_err(),
        "nothing is copied"
    );
    // Switched on again, its own memory is back.
    s.update(&bo, json!({"independent": true})).await.unwrap();
    let read = tool(
        &s.server,
        &bo_token,
        "memory_read",
        json!({"path": "knowledge/billing.md"}),
    )
    .await
    .unwrap();
    assert!(read.contains("dollars"), "{read}");
    s.server.stop().await;
}

#[tokio::test]
async fn a_low_trust_agent_on_its_own_proposes_to_its_own_memory() {
    let mut s = setup().await;
    let lo = s
        .agent("Lo", json!({"independent": true, "trust": "low"}))
        .await;
    let (token, _) = s.run(&lo).await;
    let proposed = tool(
        &s.server,
        &token,
        "memory_write",
        json!({"path": "knowledge/lo.md", "content": "# Lo's note", "message": "note"}),
    )
    .await
    .unwrap();
    let proposal_id = serde_json::from_str::<Value>(&proposed).unwrap()["proposal_id"].clone();
    let event = s.client.event_named("memory.proposal_created").await;
    assert_eq!(event["data"]["agent_id"], lo["id"], "{event}");

    let own = s
        .memory("memory.proposals", Some(&lo), json!({}))
        .await
        .unwrap();
    assert_eq!(own["proposals"].as_array().unwrap().len(), 1, "{own}");
    let company = s.memory("memory.proposals", None, json!({})).await.unwrap();
    assert_eq!(company["proposals"], json!([]), "{company}");
    let refused = s
        .memory("memory.approve", None, json!({"proposal_id": proposal_id}))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), "not_found");
    s.memory(
        "memory.approve",
        Some(&lo),
        json!({"proposal_id": proposal_id}),
    )
    .await
    .unwrap();
    let event = s.client.event_named("memory.proposal_resolved").await;
    assert_eq!(event["data"]["agent_id"], lo["id"], "{event}");
    assert!(
        s.memory("memory.read", Some(&lo), json!({"path": "knowledge/lo.md"}))
            .await
            .is_ok()
    );
    assert!(
        s.memory("memory.read", None, json!({"path": "knowledge/lo.md"}))
            .await
            .is_err()
    );
    s.server.stop().await;
}

#[tokio::test]
async fn memory_methods_take_an_agent_id() {
    let mut s = setup().await;
    let bo = s.agent("Bo", json!({"independent": true})).await;
    let team = s.agent("Tess", json!({})).await;

    // An agent in the team with no memory of its own: refused, and none is made.
    let refused = s
        .memory("memory.list", Some(&team), json!({}))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), "invalid");
    let refused = s
        .memory(
            "memory.write",
            Some(&team),
            json!({"path": "knowledge/x.md", "content": "x"}),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&refused), "invalid");
    let unknown = json!({"id": "no-such-agent"});
    let refused = s
        .memory("memory.list", Some(&unknown), json!({}))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), "not_found");
    let path_like = json!({"id": "../../memory"});
    assert!(
        s.memory("memory.list", Some(&path_like), json!({}))
            .await
            .is_err()
    );

    // Every method works on the agent's own memory.
    let listed = s.memory("memory.list", Some(&bo), json!({})).await.unwrap();
    assert_eq!(listed["pages"], json!([]), "empty at first: {listed}");
    let written = s
        .memory(
            "memory.write",
            Some(&bo),
            json!({"path": "knowledge/a.md", "content": "# A\n\napricot"}),
        )
        .await
        .unwrap();
    let event = s.client.event_named("memory.changed").await;
    assert_eq!(event["data"]["agent_id"], bo["id"], "{event}");
    let revision = written["revision"].clone();
    let hits = s
        .memory("memory.search", Some(&bo), json!({"query": "apricot"}))
        .await
        .unwrap();
    assert_eq!(hits["hits"].as_array().unwrap().len(), 1);
    assert_eq!(
        s.memory("memory.search", None, json!({"query": "apricot"}))
            .await
            .unwrap()["hits"],
        json!([])
    );
    let changes = s
        .memory("memory.changes", Some(&bo), json!({}))
        .await
        .unwrap();
    let change_id = changes["changes"][0]["id"].clone();
    let diff = s
        .memory(
            "memory.change_diff",
            Some(&bo),
            json!({"change_id": change_id}),
        )
        .await
        .unwrap();
    assert!(diff["diff"].as_str().unwrap().contains("apricot"));
    assert!(
        s.memory("memory.change_diff", None, json!({"change_id": change_id}))
            .await
            .is_err()
    );
    s.memory("memory.undo", Some(&bo), json!({"change_id": change_id}))
        .await
        .unwrap();
    assert!(
        s.memory("memory.read", Some(&bo), json!({"path": "knowledge/a.md"}))
            .await
            .is_err()
    );
    s.memory(
        "memory.write",
        Some(&bo),
        json!({"path": "knowledge/b.md", "content": "b"}),
    )
    .await
    .unwrap();
    s.memory(
        "memory.delete",
        Some(&bo),
        json!({"path": "knowledge/b.md"}),
    )
    .await
    .unwrap();
    assert_eq!(
        s.memory("memory.proposals", Some(&bo), json!({}))
            .await
            .unwrap()["proposals"],
        json!([])
    );
    let _ = revision;

    // Turned off, its own memory is still there to read.
    s.update(&bo, json!({"independent": false})).await.unwrap();
    assert!(s.memory("memory.list", Some(&bo), json!({})).await.is_ok());
    s.server.stop().await;
}

#[tokio::test]
async fn the_introduction_of_an_agent_on_its_own_points_at_its_own_memory() {
    let mut s = setup().await;
    let bo = s
        .agent("Bo", json!({"independent": true, "introduce": true}))
        .await;
    let spec = next_run(&mut s.specs).await;
    assert!(
        spec.prompt.contains("working directly for the owner"),
        "{}",
        spec.prompt
    );
    assert!(spec.prompt.contains("your own memory"), "{}", spec.prompt);
    assert!(!spec.prompt.contains("company memory"), "{}", spec.prompt);
    assert!(
        !spec.prompt.contains("joined this company"),
        "{}",
        spec.prompt
    );
    let tasks = s
        .client
        .ok(
            "tasks.list",
            json!({"company_id": s.company_id, "assignee_agent_id": bo["id"], "kind": "chat"}),
        )
        .await;
    let title = tasks["tasks"][0]["title"].as_str().unwrap();
    assert_eq!(title, "Meet Bo");
    assert_eq!(tasks["tasks"][0]["kind"], "chat");
    s.server.stop().await;
}

/// Two agents that each work on their own never reach each other's memory, through any of the
/// four tools: the same path holds different words in each.
#[tokio::test]
async fn two_agents_on_their_own_never_reach_each_others_memory() {
    let mut s = setup().await;
    let bo = s.agent("Bo", json!({"independent": true})).await;
    let cy = s.agent("Cy", json!({"independent": true})).await;
    s.write(
        Some(&bo),
        "knowledge/trip.md",
        "# Trip\n\nBo flies to Lisbon.",
    )
    .await;
    s.write(
        Some(&bo),
        "knowledge/only-bo.md",
        "# Bo\n\nBo grows quince.",
    )
    .await;
    s.write(
        Some(&cy),
        "knowledge/trip.md",
        "# Trip\n\nCy takes the train to Oslo.",
    )
    .await;
    let (bo_token, _) = s.run(&bo).await;
    let (cy_token, _) = s.run(&cy).await;
    let server = &s.server;

    let read = tool(
        server,
        &cy_token,
        "memory_read",
        json!({"path": "knowledge/trip.md"}),
    )
    .await
    .unwrap();
    assert!(read.contains("Oslo") && !read.contains("Lisbon"), "{read}");
    let read = tool(
        server,
        &bo_token,
        "memory_read",
        json!({"path": "knowledge/trip.md"}),
    )
    .await
    .unwrap();
    assert!(read.contains("Lisbon") && !read.contains("Oslo"), "{read}");
    assert!(
        tool(
            server,
            &cy_token,
            "memory_read",
            json!({"path": "knowledge/only-bo.md"})
        )
        .await
        .is_err()
    );
    let listed = tool(server, &cy_token, "memory_list", json!({}))
        .await
        .unwrap();
    assert!(!listed.contains("only-bo"), "{listed}");
    let hits = tool(
        server,
        &cy_token,
        "memory_search",
        json!({"query": "quince"}),
    )
    .await
    .unwrap();
    assert!(!hits.contains("only-bo"), "{hits}");

    tool(
        server,
        &cy_token,
        "memory_write",
        json!({"path": "knowledge/cy.md", "content": "# Cy\n\nCy's note.", "message": "note"}),
    )
    .await
    .unwrap();
    let event = changed(&mut s.client, "knowledge/cy.md").await;
    assert_eq!(event["data"]["agent_id"], cy["id"], "{event}");
    assert!(
        s.memory("memory.read", Some(&bo), json!({"path": "knowledge/cy.md"}))
            .await
            .is_err()
    );
    assert!(
        s.memory("memory.read", Some(&cy), json!({"path": "knowledge/cy.md"}))
            .await
            .is_ok()
    );
    s.server.stop().await;
}

/// `memory.reject` with `agent_id` rejects a proposal in that agent's own memory only.
#[tokio::test]
async fn a_proposal_in_an_agents_own_memory_is_rejected_there() {
    let mut s = setup().await;
    let lo = s
        .agent("Lo", json!({"independent": true, "trust": "low"}))
        .await;
    let (token, _) = s.run(&lo).await;
    let proposed = tool(
        &s.server,
        &token,
        "memory_write",
        json!({"path": "knowledge/lo.md", "content": "# Lo's note", "message": "note"}),
    )
    .await
    .unwrap();
    let proposal_id = serde_json::from_str::<Value>(&proposed).unwrap()["proposal_id"].clone();
    let refused = s
        .memory("memory.reject", None, json!({"proposal_id": proposal_id}))
        .await
        .unwrap_err();
    assert_eq!(code(&refused), "not_found");
    s.memory(
        "memory.reject",
        Some(&lo),
        json!({"proposal_id": proposal_id}),
    )
    .await
    .unwrap();
    let event = s.client.event_named("memory.proposal_resolved").await;
    assert_eq!(event["data"]["agent_id"], lo["id"], "{event}");
    assert_eq!(
        s.memory("memory.proposals", Some(&lo), json!({}))
            .await
            .unwrap()["proposals"],
        json!([])
    );
    assert!(
        s.memory("memory.read", Some(&lo), json!({"path": "knowledge/lo.md"}))
            .await
            .is_err(),
        "a rejected proposal writes nothing"
    );
    s.server.stop().await;
}

/// An agent on its own that is archived, then deleted (`plan/12` with `plan/14`). Archived, the
/// owner still reads its own memory, nothing writes to it and its memory tools answer nothing.
/// Deleted, its memory goes with its folder and every `memory.*` with its `agent_id` is
/// `not_found`, with no folder made again.
#[tokio::test]
async fn an_archived_agents_own_memory_is_read_only_and_goes_when_it_is_deleted() {
    let mut s = setup().await;
    let sol = s.agent("Sol", json!({"independent": true})).await;
    s.write(
        Some(&sol),
        "knowledge/notes.md",
        "# Notes\n\nSol keeps quince.",
    )
    .await;
    let task = json!({"company_id": s.company_id, "title": "Help", "assignee_agent_id": sol["id"]});
    s.client.ok("tasks.create", task).await;
    let spec = next_run(&mut s.specs).await;
    let token = spec.mcp.unwrap().token;
    let by_run = json!({"company_id": s.company_id, "run_id": spec.run_id});
    s.client.ok("runs.cancel", by_run).await;
    s.client.event_named("run.finished").await;
    let by_agent = json!({"company_id": s.company_id, "agent_id": sol["id"]});
    // The run's end is recorded just after its event: archiving waits for it.
    let mut archived = None;
    for _ in 0..50 {
        match s.client.call("agents.archive", by_agent.clone()).await {
            Ok(answer) => {
                archived = Some(answer);
                break;
            }
            Err(error) if code(&error) == "conflict" => {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            Err(error) => panic!("{error:?}"),
        }
    }
    assert!(archived.is_some(), "archived once its run ended");

    // The owner reads it, as its page shows.
    let page = s
        .memory(
            "memory.read",
            Some(&sol),
            json!({"path": "knowledge/notes.md"}),
        )
        .await
        .unwrap();
    assert!(
        page["page"]["content"].as_str().unwrap().contains("quince"),
        "{page}"
    );
    for (method, params) in [
        ("memory.list", json!({})),
        ("memory.search", json!({"query": "quince"})),
        ("memory.changes", json!({})),
        ("memory.proposals", json!({})),
    ] {
        s.memory(method, Some(&sol), params)
            .await
            .unwrap_or_else(|error| panic!("{method}: {error:?}"));
    }
    // Nothing writes to it.
    for (method, params) in [
        (
            "memory.write",
            json!({"path": "knowledge/notes.md", "content": "# Notes\n\nChanged."}),
        ),
        ("memory.delete", json!({"path": "knowledge/notes.md"})),
        // Made-up ids: the archive is refused before anything is looked up.
        ("memory.undo", json!({"change_id": "0000000"})),
        ("memory.approve", json!({"proposal_id": "p-none"})),
        ("memory.reject", json!({"proposal_id": "p-none"})),
    ] {
        let error = s.memory(method, Some(&sol), params).await.unwrap_err();
        assert_eq!(code(&error), "conflict", "{method}: {error:?}");
        assert_eq!(error.message, "Sol is archived. Restore it first.");
    }
    // Its memory tools are never used: it cannot run, and its last run's token is refused.
    for (name, arguments) in [
        ("memory_read", json!({"path": "knowledge/notes.md"})),
        (
            "memory_write",
            json!({"path": "knowledge/notes.md", "content": "# Notes\n\nChanged.", "summary": "x"}),
        ),
    ] {
        let (status, body) = post(
            &s.server.url("/mcp"),
            Some(&token),
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}),
        )
        .await;
        assert_eq!(status, 401, "{name}: {body}");
    }
    assert_eq!(
        s.client.fails("agents.run_now", by_agent.clone()).await,
        "conflict"
    );
    let page = s
        .memory(
            "memory.read",
            Some(&sol),
            json!({"path": "knowledge/notes.md"}),
        )
        .await
        .unwrap();
    assert!(page["page"]["content"].as_str().unwrap().contains("quince"));

    // Deleted: its memory is gone with its folder.
    s.client.ok("agents.delete", by_agent.clone()).await;
    let folder = s
        .server
        .dir
        .path()
        .join("data")
        .join("companies")
        .join(&s.company_id)
        .join("agents")
        .join(sol["id"].as_str().unwrap());
    assert!(!folder.exists(), "its folder and its memory are removed");
    for (method, params) in [
        ("memory.read", json!({"path": "knowledge/notes.md"})),
        ("memory.list", json!({})),
        ("memory.search", json!({"query": "quince"})),
        ("memory.changes", json!({})),
        ("memory.proposals", json!({})),
        (
            "memory.write",
            json!({"path": "knowledge/notes.md", "content": "# Notes\n\nBack."}),
        ),
    ] {
        let error = s.memory(method, Some(&sol), params).await.unwrap_err();
        assert_eq!(code(&error), "not_found", "{method}: {error:?}");
    }
    assert!(!folder.exists(), "and no call makes it again");
}
