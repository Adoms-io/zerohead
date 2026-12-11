//! End-to-end integration tests for Plan 34: per-task Git worktrees, diff/merge/discard RPCs,
//! project git inspection, environment check, and the dedicated MCP-only bridge listener.

mod common;

use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::process::Command;

use common::{TestServer, get};
use serde_json::{Value, json};
use zerohead_core::{ErrorCode, SandboxMode, WorkspaceMode};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Test User")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test User")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .args(args)
        .output()
        .expect("git should run");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn init_temp_repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-b", "main"]);
    std::fs::write(dir.path().join("README.md"), "hello\n").unwrap();
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-m", "initial commit"]);
    dir
}

#[tokio::test]
async fn inspect_git_and_project_defaults() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company_id = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Non-git folder
    let plain_dir = tempfile::tempdir().unwrap();
    let inspect = client
        .ok(
            "projects.inspect_git",
            json!({"path": plain_dir.path().to_str().unwrap()}),
        )
        .await;
    assert_eq!(inspect["is_git_repo"], false);

    // Refuses worktree mode on a non-git folder
    let err = client
        .call(
            "projects.create",
            json!({
                "company_id": company_id,
                "name": "Plain",
                "path": plain_dir.path().to_str().unwrap(),
                "workspace_mode": "worktree"
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Invalid);
    assert!(err.message.contains("not a git repository"));

    // Git folder defaults to worktree and detects main
    let repo = init_temp_repo();
    let inspect_repo = client
        .ok(
            "projects.inspect_git",
            json!({"path": repo.path().to_str().unwrap()}),
        )
        .await;
    assert_eq!(inspect_repo["is_git_repo"], true);
    assert_eq!(inspect_repo["default_branch"], "main");
    assert_eq!(inspect_repo["dirty"], false);

    let created = client
        .ok(
            "projects.create",
            json!({
                "company_id": company_id,
                "name": "App",
                "path": repo.path().to_str().unwrap()
            }),
        )
        .await;
    assert_eq!(created["project"]["workspace_mode"], "worktree");
    assert_eq!(created["project"]["base_branch"], "main");
    assert_eq!(created["project"]["sandbox_mode"], "local");

    server.stop().await;
}

#[tokio::test]
async fn worktree_diff_merge_conflict_abort_and_discard() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company_id = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;

    let repo = init_temp_repo();
    let project = client
        .ok(
            "projects.create",
            json!({
                "company_id": company_id,
                "name": "Repo",
                "path": repo.path().to_str().unwrap(),
                "workspace_mode": "worktree"
            }),
        )
        .await["project"]
        .clone();
    let project_id = project["id"].as_str().unwrap().to_owned();

    // Create two tasks on the same project to prove parallel isolated worktrees.
    let task1 = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Add greeting feature",
                "project_id": project_id
            }),
        )
        .await["task"]
        .clone();
    let task2 = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Conflicting edit",
                "project_id": project_id
            }),
        )
        .await["task"]
        .clone();

    let cid = zerohead_core::CompanyId::from(company_id.as_str());
    let db = server.server.store().company(&cid).unwrap();
    let proj_rec = db
        .get_project(&zerohead_core::ProjectId::from(project_id.as_str()))
        .unwrap();
    let t1_id = zerohead_core::TaskId::from(task1["id"].as_str().unwrap());
    let t2_id = zerohead_core::TaskId::from(task2["id"].as_str().unwrap());
    let t1_rec = db.get_task(&t1_id).unwrap();
    let t2_rec = db.get_task(&t2_id).unwrap();

    let wt1 = server
        .server
        .engine()
        .prepare_task_worktree(&cid, &proj_rec, &t1_rec)
        .unwrap();
    let wt2 = server
        .server
        .engine()
        .prepare_task_worktree(&cid, &proj_rec, &t2_rec)
        .unwrap();
    assert_ne!(wt1.path, wt2.path);
    assert_ne!(wt1.branch, wt2.branch);
    assert!(wt1.branch.starts_with("zerohead/add-greeting-feature-"));

    // Make a commit and an untracked file in wt1.
    let wt1_path = Path::new(&wt1.path);
    std::fs::write(wt1_path.join("hello.txt"), "world\n").unwrap();
    git(wt1_path, &["add", "hello.txt"]);
    git(wt1_path, &["commit", "-m", "add hello"]);
    std::fs::write(wt1_path.join("scratch.txt"), "untracked\n").unwrap();

    // Diff reports committed + dirty + untracked file.
    let diff = client
        .ok(
            "tasks.worktree_diff",
            json!({"company_id": company_id, "task_id": t1_id.as_str()}),
        )
        .await["diff"]
        .clone();
    assert_eq!(diff["ahead"], 1);
    assert_eq!(diff["dirty_count"], 1);
    assert!(diff["patch"].as_str().unwrap().contains("world"));

    // Lazy per-file diff works for both committed and untracked files.
    let file_diff = client
        .ok(
            "tasks.worktree_file_diff",
            json!({"company_id": company_id, "task_id": t1_id.as_str(), "path": "hello.txt"}),
        )
        .await;
    assert!(file_diff["patch"].as_str().unwrap().contains("+world"));

    // Merge refuses while worktree is dirty.
    let dirty_merge_err = client
        .call(
            "tasks.worktree_merge",
            json!({"company_id": company_id, "task_id": t1_id.as_str()}),
        )
        .await
        .unwrap_err();
    assert_eq!(dirty_merge_err.code, ErrorCode::Conflict);
    assert!(dirty_merge_err.message.contains("uncommitted"));

    // Remove untracked scratch file so wt1 is clean, then squash-merge into main.
    std::fs::remove_file(wt1_path.join("scratch.txt")).unwrap();
    let merged = client
        .ok(
            "tasks.worktree_merge",
            json!({"company_id": company_id, "task_id": t1_id.as_str(), "strategy": "squash", "cleanup": true}),
        )
        .await;
    assert_eq!(merged["merged"], true);
    assert!(merged["commit_sha"].as_str().is_some());
    assert_eq!(merged["worktree"]["status"], "merged");
    assert!(repo.path().join("hello.txt").exists());
    assert!(!wt1_path.exists());

    // Now create a conflict on wt2 vs main (both edit README.md).
    std::fs::write(repo.path().join("README.md"), "main line\n").unwrap();
    git(repo.path(), &["add", "README.md"]);
    git(repo.path(), &["commit", "-m", "main edit"]);

    let wt2_path = Path::new(&wt2.path);
    std::fs::write(wt2_path.join("README.md"), "branch line\n").unwrap();
    git(wt2_path, &["add", "README.md"]);
    git(wt2_path, &["commit", "-m", "branch edit"]);

    let conflict_res = client
        .ok(
            "tasks.worktree_merge",
            json!({"company_id": company_id, "task_id": t2_id.as_str(), "strategy": "squash"}),
        )
        .await;
    assert_eq!(conflict_res["merged"], false);
    assert!(
        conflict_res["conflicts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "README.md")
    );
    // Main checkout must remain completely clean after conflict abort.
    assert!(
        git(repo.path(), &["status", "--porcelain"])
            .trim()
            .is_empty()
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("README.md")).unwrap(),
        "main line\n"
    );

    // Discard with force: false refuses because wt2 has 1 unmerged commit.
    let soft_discard = client
        .ok(
            "tasks.worktree_discard",
            json!({"company_id": company_id, "task_id": t2_id.as_str(), "force": false}),
        )
        .await;
    assert_eq!(soft_discard["discarded"], false);
    assert_eq!(soft_discard["unmerged_commits"], 1);
    assert!(wt2_path.exists());

    // Discard with force: true removes worktree and branch.
    let hard_discard = client
        .ok(
            "tasks.worktree_discard",
            json!({"company_id": company_id, "task_id": t2_id.as_str(), "force": true}),
        )
        .await;
    assert_eq!(hard_discard["discarded"], true);
    assert_eq!(hard_discard["worktree"]["status"], "discarded");
    assert!(!wt2_path.exists());

    // Verify environment check RPC works for local and rejects invalid docker config.
    let env_ok = client
        .ok("environments.check", json!({"kind": "local"}))
        .await;
    assert_eq!(env_ok["ok"], true);
    let env_bad = client
        .ok("environments.check", json!({"kind": "docker"}))
        .await;
    assert_eq!(env_bad["ok"], false);

    // Keep WorkspaceMode / SandboxMode imports exercised.
    let _ = (WorkspaceMode::Worktree, SandboxMode::Local);
    server.stop().await;
}

#[tokio::test]
async fn mcp_bridge_refuses_wildcard_and_serves_only_mcp() {
    let server = TestServer::start().await;

    // Must refuse 0.0.0.0.
    assert!(
        server
            .server
            .start_mcp_bridge(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .await
            .is_err()
    );

    let bridge = server
        .server
        .start_mcp_bridge(IpAddr::V4(Ipv4Addr::LOCALHOST))
        .await
        .unwrap();
    let base = format!("http://{}", bridge.addr());

    // /api/health and /ws are NOT served on the MCP bridge.
    let (health_status, _) = get(&format!("{base}/api/health")).await;
    assert_eq!(health_status, 404);

    // POST /mcp without bearer token is rejected (401).
    let mcp_url = bridge.mcp_url(None);
    let unauth = tokio::task::spawn_blocking(move || {
        ureq::post(&mcp_url)
            .header("Content-Type", "application/json")
            .send(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
    })
    .await
    .unwrap();
    assert!(matches!(unauth, Err(ureq::Error::StatusCode(401))));

    // Clean stop.
    bridge.stop().await;
    let _ = Value::Null;
    server.stop().await;
}
