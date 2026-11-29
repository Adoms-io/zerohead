//! The prompt a run starts with: who the agent is, the task, and how to use the tools.

use std::fmt::Write;

use zerohead_core::{Agent, Task, TaskComment, enum_str};

/// How many of the task's latest comments go into the prompt.
const RECENT_COMMENTS: usize = 10;

/// The task a run is about, with what the prompt shows of it.
pub(crate) struct TaskBrief {
    pub task: Task,
    pub comments: Vec<TaskComment>,
    pub blockers: Vec<Task>,
}

/// Relevant company memory for a run: a search summary and the task's handoff page, if any.
pub(crate) struct MemoryBrief {
    pub summary: String,
    pub handoff: Option<String>,
}

pub(crate) fn build(
    agent: &Agent,
    brief: Option<&TaskBrief>,
    memory: Option<&MemoryBrief>,
) -> String {
    let mut prompt = format!(
        "You are {}, {}, working at a company that is run through zerohead.\n",
        agent.name, agent.title
    );
    if !agent.instructions.trim().is_empty() {
        let _ = write!(prompt, "\n{}\n", agent.instructions.trim());
    }
    match brief {
        Some(brief) => task_section(&mut prompt, brief),
        None => prompt.push_str(
            "\n## Your task\n\nNo single task woke you. Call task_list_mine and work on what \
             matters most.\n",
        ),
    }
    if let Some(memory) = memory {
        memory_section(&mut prompt, memory);
    }
    prompt.push_str(HOW_TO_WORK);
    prompt
}

fn memory_section(prompt: &mut String, memory: &MemoryBrief) {
    let summary = memory.summary.trim();
    let handoff = memory
        .handoff
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if summary.is_empty() && handoff.is_none() {
        return;
    }
    prompt.push_str("\n## Company memory\n");
    if !summary.is_empty() {
        let _ = write!(prompt, "\n{summary}\n");
    }
    if let Some(handoff) = handoff {
        let _ = write!(prompt, "\n### Task handoff\n\n{handoff}\n");
    }
}

fn task_section(prompt: &mut String, brief: &TaskBrief) {
    let task = &brief.task;
    // The fake agent finds the task by the "Task ID: " line.
    let _ = write!(
        prompt,
        "\n## Your task\n\nTask ID: {}\nTask #{}: {}\nStatus: {}\nPriority: {}\n",
        task.id,
        task.number,
        task.title,
        enum_str(&task.status),
        enum_str(&task.priority),
    );
    if !task.description.trim().is_empty() {
        let _ = write!(prompt, "\n{}\n", task.description.trim());
    }
    if !brief.blockers.is_empty() {
        prompt.push_str("\n## Blocked by\n\n");
        for blocker in &brief.blockers {
            let _ = writeln!(
                prompt,
                "- #{} {} ({})",
                blocker.number,
                blocker.title,
                enum_str(&blocker.status)
            );
        }
    }
    if !brief.comments.is_empty() {
        prompt.push_str("\n## Recent comments\n\n");
        let skip = brief.comments.len().saturating_sub(RECENT_COMMENTS);
        for comment in &brief.comments[skip..] {
            let _ = writeln!(prompt, "- {}: {}", comment.author, comment.body);
        }
    }
}

const HOW_TO_WORK: &str = "
## How to work

Use the zerohead tools:

- task_get: read a task.
- task_list_mine: list the tasks assigned to you.
- task_comment: report progress or ask a question on a task.
- task_set_status: move a task to in_progress, in_review, blocked or done. A task with open \
blockers cannot be set to done.
- task_create: create a task for yourself or for someone who reports to you.
- memory_search: search company memory pages.
- memory_list: list memory pages, optionally in one folder.
- memory_read: read a memory page by path.
- memory_write: create or update a memory page under decisions/, skills/ or knowledge/.
- approval_request: ask the owner to approve something before you continue. This blocks your \
current task. Stop and wait after you call it; you are run again when they decide.

Using company memory:
- Search memory before starting work.
- Record decisions and the owner's preferences under decisions/.
- Save reusable how-tos under skills/, and correct them when they turn out wrong.
- Save durable facts under knowledge/.
- Keep pages short and factual. Never store secrets.

Before you stop, comment on the task with what you did and set its status. This run ends when \
you stop. You are run again when someone assigns you a task or comments on one of yours.
";

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::{
        Actor, AdapterKind, AgentId, AgentStatus, AgentTrust, CommentId, TaskId, TaskKind,
        TaskPriority, TaskStatus,
    };

    fn agent() -> Agent {
        Agent {
            id: AgentId::from("a1"),
            name: "Ada".into(),
            title: "Engineer".into(),
            reports_to: None,
            adapter: AdapterKind::ClaudeCode,
            adapter_config: serde_json::json!({}),
            status: AgentStatus::Active,
            trust: AgentTrust::Trusted,
            heartbeat_interval_s: None,
            limited_until: None,
            budget_blocked: false,
            usage_limited_until: None,
            hold_reason: None,
            instructions: "Write tests first.".into(),
            created_at: 0,
            updated_at: 0,
        }
    }

    fn task(id: &str, number: i64, title: &str) -> Task {
        Task {
            id: TaskId::from(id),
            number,
            title: title.into(),
            description: "Make it work.".into(),
            status: TaskStatus::Todo,
            kind: TaskKind::Work,
            priority: TaskPriority::High,
            project_id: None,
            assignee_agent_id: Some(AgentId::from("a1")),
            parent_task_id: None,
            created_by: Actor::User,
            checkout_run_id: None,
            status_version: 0,
            blocked_by: Vec::new(),
            created_at: 0,
            updated_at: 0,
        }
    }

    fn comment(n: usize) -> TaskComment {
        TaskComment {
            id: CommentId::new(),
            task_id: TaskId::from("t1"),
            author: Actor::User,
            body: format!("comment {n}"),
            created_at: 0,
        }
    }

    #[test]
    fn a_task_prompt_has_the_agent_the_task_and_the_tools() {
        let brief = TaskBrief {
            task: task("t1", 7, "Ship it"),
            comments: (1..=12).map(comment).collect(),
            blockers: vec![task("t0", 3, "Design it")],
        };
        let prompt = build(&agent(), Some(&brief), None);
        for expected in [
            "You are Ada, Engineer,",
            "Write tests first.",
            "Task ID: t1\n",
            "Task #7: Ship it",
            "Status: todo",
            "Priority: high",
            "Make it work.",
            "- #3 Design it (todo)",
            "- user: comment 12",
            "task_set_status",
            "memory_search",
            "decisions/",
            "skills/",
            "knowledge/",
            "Never store secrets.",
        ] {
            assert!(
                prompt.contains(expected),
                "missing {expected:?} in:\n{prompt}"
            );
        }
        assert!(
            !prompt.contains("## Company memory"),
            "empty memory omits the section:\n{prompt}"
        );
        assert!(
            prompt.contains("comment 3"),
            "the ten latest comments are kept"
        );
        assert!(
            !prompt.contains("comment 2\n"),
            "older comments are left out"
        );
    }

    #[test]
    fn a_prompt_with_memory_includes_summary_and_handoff() {
        let brief = TaskBrief {
            task: task("t1", 7, "Ship it"),
            comments: Vec::new(),
            blockers: Vec::new(),
        };
        let memory = MemoryBrief {
            summary: "## Use Rust\ndecisions/rust.md — Always use Rust".into(),
            handoff: Some("# Handoff: Task #7 — Ship it\n\nHalfway done.".into()),
        };
        let prompt = build(&agent(), Some(&brief), Some(&memory));
        assert!(prompt.contains("## Company memory"));
        assert!(prompt.contains("Always use Rust"));
        assert!(prompt.contains("### Task handoff"));
        assert!(prompt.contains("Halfway done."));
    }

    #[test]
    fn a_prompt_without_a_task_points_at_the_task_list() {
        let prompt = build(&agent(), None, None);
        assert!(prompt.contains("task_list_mine"));
        assert!(!prompt.contains("Task ID:"));
        assert!(!prompt.contains("## Company memory"));
    }
}
