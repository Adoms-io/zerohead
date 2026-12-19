//! Per-task Git worktree diff, merge, and discard overlays for the terminal UI (`plan/34`).

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use zerohead_core::{
    CompanyId, Project, SandboxMode, Task, TaskId, WorkspaceMode, WorktreeDiff,
    WorktreeMergeStrategy, WorktreeStatus,
};

use crate::confirm::{self, Confirm, ConfirmKey};
use crate::theme::Palette;

/// From this level the computer supports per-task Git worktrees (`plan/34`).
pub const WORKTREES_API_LEVEL: u32 = 39;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeRpc {
    Diff {
        company_id: CompanyId,
        task_id: TaskId,
    },
    Merge {
        company_id: CompanyId,
        task_id: TaskId,
        strategy: WorktreeMergeStrategy,
        cleanup: bool,
    },
    Discard {
        company_id: CompanyId,
        task_id: TaskId,
        force: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeTarget {
    pub task_id: TaskId,
    pub branch: String,
    pub base_branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscardTarget {
    pub task_id: TaskId,
    pub branch: String,
    pub dirty_files: u32,
    pub unmerged_commits: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeOverlay {
    Diff {
        task_id: TaskId,
        diff: Option<WorktreeDiff>,
        scroll: u16,
        loading: bool,
        error: Option<String>,
    },
    ConfirmMerge(Confirm<MergeTarget>),
    ConfirmDiscard(Confirm<DiscardTarget>),
}

#[derive(Debug, Default, Clone)]
pub struct WorktreeState {
    pub overlay: Option<WorktreeOverlay>,
}

/// Branch badge shown in a task's header when a worktree exists (`plan/34` §6).
pub fn branch_badge(task: &Task, api_level: u32) -> Option<String> {
    if api_level < WORKTREES_API_LEVEL {
        return None;
    }
    let wt = task.worktree.as_ref()?;
    let status = match wt.status {
        WorktreeStatus::Active => "active",
        WorktreeStatus::Merged => "merged",
        WorktreeStatus::Discarded => "discarded",
        WorktreeStatus::Missing => "missing",
    };
    Some(format!("{} ({status})", wt.branch))
}

/// Plain-words workspace & sandbox summary for a project row.
pub fn project_workspace_label(project: &Project, api_level: u32) -> String {
    if api_level < WORKTREES_API_LEVEL {
        return project.environment.clone();
    }
    let ws = match project.workspace_mode {
        WorkspaceMode::Worktree => match project.base_branch.as_deref() {
            Some(base) if !base.is_empty() => format!("worktree ({base})"),
            _ => "worktree".to_owned(),
        },
        WorkspaceMode::InPlace => "in place".to_owned(),
    };
    let sb = match project.sandbox_mode {
        SandboxMode::Local => "local",
        SandboxMode::Docker => "docker",
        SandboxMode::Ssh => "ssh",
    };
    format!("{ws} · {sb}")
}

/// Plain-words workspace mode override label for an agent.
pub fn agent_workspace_label(mode: Option<WorkspaceMode>, api_level: u32) -> Option<&'static str> {
    if api_level < WORKTREES_API_LEVEL {
        return None;
    }
    Some(match mode {
        None => "Follow project",
        Some(WorkspaceMode::Worktree) => "Worktree",
        Some(WorkspaceMode::InPlace) => "In place",
    })
}

impl WorktreeState {
    pub fn is_open(&self) -> bool {
        self.overlay.is_some()
    }

    pub fn close(&mut self) {
        self.overlay = None;
    }

    /// Opens the diff view (`d` key on a task with a worktree).
    pub fn open_diff(
        &mut self,
        company_id: &CompanyId,
        task: &Task,
        api_level: u32,
    ) -> Option<WorktreeRpc> {
        if api_level < WORKTREES_API_LEVEL || task.worktree.is_none() {
            return None;
        }
        self.overlay = Some(WorktreeOverlay::Diff {
            task_id: task.id.clone(),
            diff: None,
            scroll: 0,
            loading: true,
            error: None,
        });
        Some(WorktreeRpc::Diff {
            company_id: company_id.clone(),
            task_id: task.id.clone(),
        })
    }

    pub fn apply_diff(&mut self, task_id: &TaskId, diff: Option<WorktreeDiff>) {
        if let Some(WorktreeOverlay::Diff {
            task_id: open_id,
            diff: slot,
            loading,
            error,
            ..
        }) = &mut self.overlay
            && open_id == task_id
        {
            *slot = diff;
            *loading = false;
            *error = None;
        }
    }

    pub fn apply_diff_error(&mut self, task_id: &TaskId, msg: String) {
        if let Some(WorktreeOverlay::Diff {
            task_id: open_id,
            loading,
            error,
            ..
        }) = &mut self.overlay
            && open_id == task_id
        {
            *loading = false;
            *error = Some(msg);
        }
    }

    /// Opens the merge confirmation popup (`M` key on a task with an active worktree).
    pub fn open_merge_confirm(&mut self, task: &Task, api_level: u32) -> bool {
        if api_level < WORKTREES_API_LEVEL {
            return false;
        }
        let Some(wt) = task.worktree.as_ref() else {
            return false;
        };
        if wt.status != WorktreeStatus::Active {
            return false;
        }
        let body = format!(
            "Squash and merge branch `{}` into `{}` and clean up the worktree?",
            wt.branch, wt.base_branch
        );
        self.overlay = Some(WorktreeOverlay::ConfirmMerge(Confirm::new(
            MergeTarget {
                task_id: task.id.clone(),
                branch: wt.branch.clone(),
                base_branch: wt.base_branch.clone(),
            },
            format!("Merge into {}", wt.base_branch),
            body,
            "Merge",
            "Merging…",
        )));
        true
    }

    /// Opens the discard confirmation popup (`X` key on a task with a worktree).
    pub fn open_discard_confirm(
        &mut self,
        task: &Task,
        dirty_files: u32,
        unmerged_commits: u32,
        api_level: u32,
    ) -> bool {
        if api_level < WORKTREES_API_LEVEL {
            return false;
        }
        let Some(wt) = task.worktree.as_ref() else {
            return false;
        };
        let warning = if dirty_files > 0 || unmerged_commits > 0 {
            format!(
                "Discard {dirty_files} uncommitted file(s) and {unmerged_commits} unmerged commit(s) on `{}`? This cannot be undone.",
                wt.branch
            )
        } else {
            format!(
                "Remove worktree directory and local branch `{}`?",
                wt.branch
            )
        };
        self.overlay = Some(WorktreeOverlay::ConfirmDiscard(Confirm::new(
            DiscardTarget {
                task_id: task.id.clone(),
                branch: wt.branch.clone(),
                dirty_files,
                unmerged_commits,
            },
            "Discard worktree",
            warning,
            "Discard",
            "Discarding…",
        )));
        true
    }

    pub fn on_key(&mut self, key: KeyEvent, company_id: &CompanyId) -> Option<WorktreeRpc> {
        let overlay = self.overlay.as_mut()?;
        match overlay {
            WorktreeOverlay::Diff { scroll, .. } => {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => {
                        self.overlay = None;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        *scroll = scroll.saturating_add(1);
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        *scroll = scroll.saturating_sub(1);
                    }
                    KeyCode::PageDown => {
                        *scroll = scroll.saturating_add(12);
                    }
                    KeyCode::PageUp => {
                        *scroll = scroll.saturating_sub(12);
                    }
                    _ => {}
                }
                None
            }
            WorktreeOverlay::ConfirmMerge(confirm) => match confirm.key(key) {
                ConfirmKey::Stay => None,
                ConfirmKey::Close => {
                    self.overlay = None;
                    None
                }
                ConfirmKey::Send => Some(WorktreeRpc::Merge {
                    company_id: company_id.clone(),
                    task_id: confirm.kind.task_id.clone(),
                    strategy: WorktreeMergeStrategy::Squash,
                    cleanup: true,
                }),
            },
            WorktreeOverlay::ConfirmDiscard(confirm) => match confirm.key(key) {
                ConfirmKey::Stay => None,
                ConfirmKey::Close => {
                    self.overlay = None;
                    None
                }
                ConfirmKey::Send => Some(WorktreeRpc::Discard {
                    company_id: company_id.clone(),
                    task_id: confirm.kind.task_id.clone(),
                    force: true,
                }),
            },
        }
    }

    pub fn render_overlay(&self, frame: &mut Frame<'_>, area: Rect, palette: &Palette) {
        let Some(overlay) = &self.overlay else {
            return;
        };
        match overlay {
            WorktreeOverlay::Diff {
                diff,
                scroll,
                loading,
                error,
                ..
            } => {
                frame.render_widget(Clear, area);
                let mut lines: Vec<Line<'_>> = Vec::new();
                let text_style = Style::default().fg(palette.text);
                let muted_style = Style::default().fg(palette.text_muted);
                let line_style = Style::default().fg(palette.line);
                if *loading {
                    lines.push(Line::from(Span::styled("Loading diff…", muted_style)));
                } else if let Some(err) = error {
                    lines.push(Line::from(Span::styled(err.as_str(), text_style)));
                } else if let Some(diff) = diff {
                    lines.push(Line::from(Span::styled(
                        format!(
                            "{} -> {} · {} ahead · {} uncommitted",
                            diff.worktree.branch,
                            diff.worktree.base_branch,
                            diff.ahead,
                            diff.dirty_count
                        ),
                        text_style,
                    )));
                    lines.push(Line::from(""));
                    for file in &diff.files {
                        lines.push(Line::from(Span::styled(
                            format!("  {} (+{} -{})", file.path, file.insertions, file.deletions),
                            muted_style,
                        )));
                    }
                    if !diff.patch.is_empty() {
                        lines.push(Line::from(""));
                        for patch_line in diff.patch.lines() {
                            lines.push(Line::from(Span::styled(patch_line, text_style)));
                        }
                    }
                    if !diff.working_tree_patch.is_empty() {
                        lines.push(Line::from(""));
                        lines.push(Line::from(Span::styled(
                            "Uncommitted changes:",
                            muted_style,
                        )));
                        for patch_line in diff.working_tree_patch.lines() {
                            lines.push(Line::from(Span::styled(patch_line, text_style)));
                        }
                    }
                } else {
                    lines.push(Line::from(Span::styled("No worktree diff.", muted_style)));
                }
                let block = Block::default()
                    .borders(Borders::ALL)
                    .title(" Worktree diff (j/k scroll, Esc close) ")
                    .border_style(line_style);
                let para = Paragraph::new(lines)
                    .block(block)
                    .wrap(Wrap { trim: false })
                    .scroll((*scroll, 0));
                frame.render_widget(para, area);
            }
            WorktreeOverlay::ConfirmMerge(confirm) => {
                confirm::render(frame, confirm, palette);
            }
            WorktreeOverlay::ConfirmDiscard(confirm) => {
                confirm::render(frame, confirm, palette);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::KeyModifiers;
    use zerohead_core::{Actor, ProjectId, TaskKind, TaskPriority, TaskStatus, TaskWorktree};

    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn sample_task_with_worktree() -> Task {
        Task {
            id: TaskId::from("t1"),
            number: 3,
            title: "Fix auth".into(),
            description: String::new(),
            status: TaskStatus::InReview,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: Some(ProjectId::from("p1")),
            assignee_agent_id: None,
            assignee_team_id: None,
            asked_agent_id: None,
            parent_task_id: None,
            created_by: Actor::User,
            checkout_run_id: None,
            status_version: 1,
            blocked_by: Vec::new(),
            last_message_at: None,
            promoted_from_task_id: None,
            workspace_mode: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            worktree: Some(TaskWorktree {
                task_id: TaskId::from("t1"),
                project_id: ProjectId::from("p1"),
                path: "/tmp/wt/t1".into(),
                branch: "zerohead/fix-auth-t1".into(),
                base_branch: "main".into(),
                base_commit: "abc123".into(),
                status: WorktreeStatus::Active,
                pr_url: None,
                created_at: 1,
                updated_at: 2,
                cleaned_at: None,
            }),
            created_at: 1,
            updated_at: 2,
            invoked_skill_path: None,
            invocation: None,
        }
    }

    #[test]
    fn gating_hides_worktree_actions_below_api_level_34() {
        let task = sample_task_with_worktree();
        assert_eq!(branch_badge(&task, WORKTREES_API_LEVEL - 1), None);
        assert_eq!(
            branch_badge(&task, WORKTREES_API_LEVEL),
            Some("zerohead/fix-auth-t1 (active)".into())
        );

        let mut st = WorktreeState::default();
        let cid = CompanyId::from("c1");
        assert!(st.open_diff(&cid, &task, WORKTREES_API_LEVEL - 1).is_none());
        assert!(!st.open_merge_confirm(&task, WORKTREES_API_LEVEL - 1));
        assert!(!st.open_discard_confirm(&task, 1, 2, WORKTREES_API_LEVEL - 1));
    }

    #[test]
    fn merge_and_discard_confirmations_start_on_go_back_and_send_once() {
        let task = sample_task_with_worktree();
        let cid = CompanyId::from("c1");
        let mut st = WorktreeState::default();

        // Merge confirm: immediate Enter closes safely (Go back is default).
        assert!(st.open_merge_confirm(&task, WORKTREES_API_LEVEL));
        assert_eq!(st.on_key(key(KeyCode::Enter), &cid), None);
        assert!(!st.is_open());

        // Move focus to confirm, then Enter sends merge RPC.
        assert!(st.open_merge_confirm(&task, WORKTREES_API_LEVEL));
        assert_eq!(st.on_key(key(KeyCode::Right), &cid), None);
        assert_eq!(
            st.on_key(key(KeyCode::Enter), &cid),
            Some(WorktreeRpc::Merge {
                company_id: cid.clone(),
                task_id: task.id.clone(),
                strategy: WorktreeMergeStrategy::Squash,
                cleanup: true,
            })
        );

        // Discard confirm: warns about dirty/unmerged and sends force: true on confirm.
        assert!(st.open_discard_confirm(&task, 2, 1, WORKTREES_API_LEVEL));
        assert_eq!(st.on_key(key(KeyCode::Right), &cid), None);
        assert_eq!(
            st.on_key(key(KeyCode::Enter), &cid),
            Some(WorktreeRpc::Discard {
                company_id: cid.clone(),
                task_id: task.id.clone(),
                force: true,
            })
        );
    }

    #[test]
    fn project_and_agent_workspace_labels_format_cleanly() {
        let project = Project {
            id: ProjectId::from("p1"),
            name: "App".into(),
            path: "/srv/app".into(),
            environment: "docker".into(),
            workspace_mode: WorkspaceMode::Worktree,
            base_branch: Some("main".into()),
            sandbox_mode: SandboxMode::Docker,
            environment_config: None,
            created_at: 1,
            updated_at: 1,
        };
        assert_eq!(
            project_workspace_label(&project, WORKTREES_API_LEVEL),
            "worktree (main) · docker"
        );
        assert_eq!(
            agent_workspace_label(None, WORKTREES_API_LEVEL),
            Some("Follow project")
        );
        assert_eq!(
            agent_workspace_label(Some(WorkspaceMode::InPlace), WORKTREES_API_LEVEL),
            Some("In place")
        );
    }
}
