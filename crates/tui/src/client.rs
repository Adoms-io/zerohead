//! Async WebSocket JSON-RPC client for `/ws`.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use zerohead_core::connectors::{ConnectorsListParams, ConnectorsListResult};
use zerohead_core::governance::{
    Approval, ApprovalResult, ApprovalStatus, ApprovalsDecideParams, ApprovalsListParams,
    ApprovalsListResult, Budget, BudgetResult, BudgetsAcknowledgeFaultParams, BudgetsListParams,
    BudgetsListResult, BudgetsSetParams, CostGroup, CostsByTaskParams, CostsByTaskResult,
    CostsSummaryParams, CostsSummaryResult,
};
use zerohead_core::harness::{
    HarnessInfo, HarnessModels, HarnessModelsParams, HarnessModelsResult, OpenRouterModelsParams,
    OpenRouterModelsResult,
};
use zerohead_core::rpc::{
    AgentResult, AgentsCreateParams, AgentsListParams, AgentsListResult, AgentsRunNowParams,
    AgentsUpdateParams, AuthLoginParams, AuthLoginResult, CommentResult, CompaniesCreateParams,
    CompaniesListResult, CompanyResult, Empty, EventsSubscribeParams, EventsUnsubscribeParams,
    HarnessWaitingParams, HarnessWaitingResult, HarnessesResult, MemoryApproveParams,
    MemoryChangeDiffParams, MemoryChangeDiffResult, MemoryChangeResult, MemoryChangesParams,
    MemoryChangesResult, MemoryDeleteParams, MemoryListParams, MemoryListResult, MemoryPageResult,
    MemoryProposalsParams, MemoryProposalsResult, MemoryReadParams, MemoryRejectParams,
    MemorySearchParams, MemorySearchResult, MemoryUndoParams, MemoryWriteParams, MemoryWriteResult,
    ProjectResult, ProjectsCreateParams, ProjectsListParams, ProjectsListResult,
    ProjectsUpdateParams, RunResult, RunsCancelParams, RunsListParams, RunsListResult,
    RunsLogParams, RunsLogResult, RunsMarkSeenParams, TaskResult, TasksCommentParams,
    TasksCommentsParams, TasksCommentsResult, TasksCreateParams, TasksListParams, TasksListResult,
    TasksUpdateParams,
};
use zerohead_core::{
    AdapterKind, Agent, AgentStatus, CompaniesExportParams, CompaniesExportResult,
    CompaniesImportParams, Company, CompanyId, ErrorCode, EventFrame, FsCreateDirParams,
    FsCreateDirResult, FsListDirsParams, FsListDirsResult, ImportResult, InstallEventFrame,
    MemoryChange, MemoryPage, MemorySearchHit, OpenRouterStatus, OpenRouterWaitingParams,
    OpenRouterWaitingResult, Project, RemoteId, Request, Response, Run, RunId, RunLogEntry,
    RunStatus, Task, TaskComment, TemplateSummary, TemplatesListResult,
};

use crate::TuiError;
use crate::auth;
use crate::state::{self, CompanyData, unconnected_tools};

const SEEN_MARK_API_LEVEL: u32 = 2;
const TASK_COSTS_API_LEVEL: u32 = 3;
const HARNESS_API_LEVEL: u32 = 4;
/// Held while this terminal pairs itself as a device of the local server (`connect_local`).
static PAIRING: Mutex<()> = Mutex::const_new(());
const CALL_TIMEOUT: Duration = Duration::from_secs(15);
/// A connector test connects, then lists tools, each with its own 15 second limit on the server.
const SLOW_CALL_TIMEOUT: Duration = Duration::from_secs(45);

#[derive(Debug, Clone)]
pub enum ServerMessage {
    Event(Box<EventFrame>),
    InstallEvent(Box<InstallEventFrame>),
    Closed,
}

type PendingMap = Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, TuiError>>>>>;

/// Shared with the socket reader. A full event channel sets `overflow` and drops the frame.
/// `closed` is set when the socket ends, even if the event channel cannot take `Closed`.
#[derive(Debug, Default)]
pub struct SocketFlags {
    pub overflow: AtomicBool,
    pub closed: AtomicBool,
    /// The code and reason of the close frame the other side sent, when it sent one.
    pub close: std::sync::Mutex<Option<(u16, String)>>,
}

impl SocketFlags {
    /// What the socket was closed with, once it has been. Taken, so it is read once.
    pub fn take_close(&self) -> Option<(u16, String)> {
        self.close.lock().ok().and_then(|mut close| close.take())
    }
}

fn deliver(event_tx: &mpsc::Sender<ServerMessage>, flags: &SocketFlags, message: ServerMessage) {
    match event_tx.try_send(message) {
        Ok(()) => {}
        Err(mpsc::error::TrySendError::Full(_)) => flags.overflow.store(true, Ordering::Relaxed),
        Err(mpsc::error::TrySendError::Closed(_)) => flags.closed.store(true, Ordering::Relaxed),
    }
}

/// The reader and writer tasks of one socket. The last clone of a client to be dropped ends
/// them, so a socket nobody can use any more (a result sent to a channel that was replaced)
/// does not stay open.
struct TaskGuard([tokio::task::AbortHandle; 2]);

impl TaskGuard {
    fn abort(&self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        self.abort();
    }
}

#[derive(Clone)]
pub struct RpcClient {
    outbound: mpsc::UnboundedSender<String>,
    pending: PendingMap,
    next_id: Arc<AtomicU64>,
    /// True when this socket is bound to a remembered Connect computer OR connected to a
    /// non-loopback address.
    is_remote: bool,
    /// The reader and writer tasks, so `close` can end the socket.
    tasks: Arc<TaskGuard>,
}

impl RpcClient {
    /// Connects to `ws://<addr>/ws` and authenticates with `auth.login {token}`.
    pub async fn connect_with_token(
        addr: SocketAddr,
        token: &str,
    ) -> Result<
        (
            Self,
            AuthLoginResult,
            mpsc::Receiver<ServerMessage>,
            Arc<SocketFlags>,
        ),
        TuiError,
    > {
        Self::connect_bound(addr, token, None).await
    }

    /// Connects and signs in, bound to a remembered computer when `remote_id` is given
    /// (`plan/08` §4.1). The local server dials that computer before it answers, so the answer
    /// can be slow, and a failed dial is a close frame whose code says why (`TuiError::Closed`).
    pub async fn connect_bound(
        addr: SocketAddr,
        token: &str,
        remote_id: Option<RemoteId>,
    ) -> Result<
        (
            Self,
            AuthLoginResult,
            mpsc::Receiver<ServerMessage>,
            Arc<SocketFlags>,
        ),
        TuiError,
    > {
        let url = format!("ws://{addr}/ws");
        let (socket, _) = tokio_tungstenite::connect_async(&url)
            .await
            .map_err(|_| TuiError::ServerUnreachable { addr })?;
        let (mut writer, mut reader) = socket.split();

        let (outbound_tx, mut outbound_rx) = mpsc::unbounded_channel::<String>();
        let (event_tx, event_rx) = mpsc::channel::<ServerMessage>(256);
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let flags = Arc::new(SocketFlags::default());

        let write_task = tokio::spawn(async move {
            while let Some(text) = outbound_rx.recv().await {
                if writer.send(Message::text(text)).await.is_err() {
                    break;
                }
            }
        });
        let write_abort = write_task.abort_handle();

        let pending_reader = Arc::clone(&pending);
        let flags_reader = Arc::clone(&flags);
        let read_task = tokio::spawn(async move {
            while let Some(item) = reader.next().await {
                match item {
                    Ok(Message::Text(text)) => {
                        dispatch_frame(text.as_str(), &pending_reader, &event_tx, &flags_reader)
                            .await;
                    }
                    Ok(Message::Close(frame)) => {
                        if let Some(frame) = frame
                            && let Ok(mut close) = flags_reader.close.lock()
                        {
                            *close = Some((u16::from(frame.code), frame.reason.to_string()));
                        }
                        break;
                    }
                    Err(_) => break,
                    Ok(_) => {}
                }
            }
            write_task.abort();
            let mut map = pending_reader.lock().await;
            for (_, tx) in map.drain() {
                let _ = tx.send(Err(TuiError::ConnectionClosed));
            }
            flags_reader.closed.store(true, Ordering::Relaxed);
            let _ = event_tx.try_send(ServerMessage::Closed);
        });

        let bound = remote_id.is_some();
        let client = Self {
            outbound: outbound_tx,
            pending,
            next_id: Arc::new(AtomicU64::new(0)),
            is_remote: bound || !crate::computers::is_loopback_addr(addr),
            tasks: Arc::new(TaskGuard([read_task.abort_handle(), write_abort])),
        };

        let params = AuthLoginParams {
            token: token.to_owned(),
            remote_id,
        };
        let limit = if bound {
            SLOW_CALL_TIMEOUT
        } else {
            CALL_TIMEOUT
        };
        let login: AuthLoginResult = match client.call_within("auth.login", &params, limit).await {
            Ok(login) => login,
            // The dial failed: the server closed the socket with the reason as the code.
            Err(TuiError::ConnectionClosed) if bound => {
                // The reader records a close frame before it fails the waiting calls.
                let (code, reason) = flags.take_close().unwrap_or((1006, String::new()));
                client.close();
                return Err(TuiError::Closed { code, reason });
            }
            Err(error) => {
                client.close();
                return Err(error);
            }
        };

        Ok((client, login, event_rx, flags))
    }

    /// Connects to a local server using `<home>/tui-device.json`, automatically pairing once
    /// if no credential is saved or if the saved device was revoked.
    pub async fn connect_local(
        home: &Path,
        addr: SocketAddr,
    ) -> Result<
        (
            Self,
            AuthLoginResult,
            mpsc::Receiver<ServerMessage>,
            Arc<SocketFlags>,
        ),
        TuiError,
    > {
        let mut refused = None;
        if let Some(device) = auth::load_device(home)? {
            match Self::connect_with_token(addr, &device.token).await {
                Ok(connected) => return Ok(connected),
                // Saved device was revoked or DB was reset: pair again, once (below).
                Err(TuiError::Rpc { error, .. }) if error.code == ErrorCode::Unauthenticated => {
                    refused = Some(device.token);
                }
                Err(other) => return Err(other),
            }
        }

        // One pairing at a time. A revocation closes the shown socket and the control socket
        // together, and both reconnect: the one that waits here finds the token the other saved
        // and uses it, instead of pairing a second device.
        let _pairing = PAIRING.lock().await;
        if let Some(device) = auth::load_device(home)?
            && refused.as_deref() != Some(device.token.as_str())
        {
            return Self::connect_with_token(addr, &device.token).await;
        }
        let _ = auth::remove_device(home);
        let home_owned = home.to_path_buf();
        let name = auth::default_device_name();
        let paired =
            tokio::task::spawn_blocking(move || auth::pair_local(&home_owned, addr, &name))
                .await
                .map_err(|error| TuiError::Protocol(format!("pairing task failed: {error}")))??;
        Self::connect_with_token(addr, &paired.token).await
    }

    /// True when this socket targets a remote Connect computer or a non-loopback server host.
    pub fn is_remote(&self) -> bool {
        self.is_remote
    }

    /// Ends the socket: both of its tasks stop and the connection is dropped. Every clone of
    /// this client is closed with it, and any request still waiting fails.
    pub fn close(&self) {
        self.tasks.abort();
    }

    pub async fn call<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &P,
    ) -> Result<R, TuiError> {
        self.call_within(method, params, CALL_TIMEOUT).await
    }

    /// `connectors.test`, which waits on an outside server.
    pub async fn call_slow<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &P,
    ) -> Result<R, TuiError> {
        self.call_within(method, params, SLOW_CALL_TIMEOUT).await
    }

    async fn call_within<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &P,
        limit: Duration,
    ) -> Result<R, TuiError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let id_str = id.to_string();
        let params_val = serde_json::to_value(params)
            .map_err(|error| TuiError::Protocol(format!("encode {method}: {error}")))?;
        let request = Request {
            id: id_str.clone(),
            method: method.to_owned(),
            params: Some(params_val),
        };
        let encoded = serde_json::to_string(&request)
            .map_err(|error| TuiError::Protocol(format!("encode {method}: {error}")))?;

        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id_str.clone(), tx);

        if self.outbound.send(encoded).is_err() {
            self.pending.lock().await.remove(&id_str);
            return Err(TuiError::ConnectionClosed);
        }

        let result = match tokio::time::timeout(limit, rx).await {
            Ok(Ok(Ok(value))) => Ok(value),
            Ok(Ok(Err(error))) => Err(error),
            Ok(Err(_)) => Err(TuiError::ConnectionClosed),
            Err(_) => {
                self.pending.lock().await.remove(&id_str);
                Err(TuiError::Protocol(format!("{method} timed out")))
            }
        }?;

        serde_json::from_value(result)
            .map_err(|error| TuiError::Protocol(format!("decode {method}: {error}")))
    }

    pub async fn load_companies(&self) -> Result<Vec<Company>, TuiError> {
        let result: CompaniesListResult = self.call("companies.list", &Empty {}).await?;
        Ok(result.companies)
    }

    pub async fn create_company(
        &self,
        params: &CompaniesCreateParams,
    ) -> Result<Company, TuiError> {
        let result: CompanyResult = self.call("companies.create", params).await?;
        Ok(result.company)
    }

    pub async fn load_templates(&self, api_level: u32) -> Result<Vec<TemplateSummary>, TuiError> {
        if api_level < crate::actions::TEMPLATES_API_LEVEL {
            return Ok(Vec::new());
        }
        let result: TemplatesListResult = self.call("templates.list", &Empty {}).await?;
        Ok(result.templates)
    }

    pub async fn import_company(
        &self,
        params: &CompaniesImportParams,
    ) -> Result<ImportResult, TuiError> {
        self.call("companies.import", params).await
    }

    pub async fn export_company(
        &self,
        params: &CompaniesExportParams,
    ) -> Result<CompaniesExportResult, TuiError> {
        self.call("companies.export", params).await
    }

    pub async fn decide_approval(
        &self,
        params: &ApprovalsDecideParams,
    ) -> Result<Approval, TuiError> {
        let result: ApprovalResult = self.call("approvals.decide", params).await?;
        Ok(result.approval)
    }

    pub async fn acknowledge_spend_fault(
        &self,
        params: &BudgetsAcknowledgeFaultParams,
    ) -> Result<(), TuiError> {
        let _: Empty = self.call("budgets.acknowledge_fault", params).await?;
        Ok(())
    }

    pub async fn set_budget(&self, params: &BudgetsSetParams) -> Result<Budget, TuiError> {
        let result: BudgetResult = self.call("budgets.set", params).await?;
        Ok(result.budget)
    }

    pub async fn create_task(&self, params: &TasksCreateParams) -> Result<Task, TuiError> {
        let result: TaskResult = self.call("tasks.create", params).await?;
        Ok(result.task)
    }

    pub async fn update_task(&self, params: &TasksUpdateParams) -> Result<Task, TuiError> {
        let result: TaskResult = self.call("tasks.update", params).await?;
        Ok(result.task)
    }

    pub async fn comment_task(&self, params: &TasksCommentParams) -> Result<TaskComment, TuiError> {
        let result: CommentResult = self.call("tasks.comment", params).await?;
        Ok(result.comment)
    }

    pub async fn worktree_diff(
        &self,
        params: &zerohead_core::TasksWorktreeDiffParams,
    ) -> Result<Option<zerohead_core::WorktreeDiff>, TuiError> {
        let result: zerohead_core::TasksWorktreeDiffResult =
            self.call("tasks.worktree_diff", params).await?;
        Ok(result.diff)
    }

    pub async fn worktree_merge(
        &self,
        params: &zerohead_core::TasksWorktreeMergeParams,
    ) -> Result<zerohead_core::WorktreeMergeResult, TuiError> {
        self.call("tasks.worktree_merge", params).await
    }

    pub async fn worktree_discard(
        &self,
        params: &zerohead_core::TasksWorktreeDiscardParams,
    ) -> Result<zerohead_core::TasksWorktreeDiscardResult, TuiError> {
        self.call("tasks.worktree_discard", params).await
    }

    pub async fn load_comments(
        &self,
        params: &TasksCommentsParams,
    ) -> Result<Vec<TaskComment>, TuiError> {
        let result: TasksCommentsResult = self.call("tasks.comments", params).await?;
        Ok(result.comments)
    }

    pub async fn load_attachments(
        &self,
        params: &zerohead_core::AttachmentsListParams,
    ) -> Result<Vec<zerohead_core::Attachment>, TuiError> {
        let result: zerohead_core::AttachmentsListResult =
            self.call("attachments.list", params).await?;
        Ok(result.attachments)
    }

    pub async fn mark_seen(&self, params: &RunsMarkSeenParams) -> Result<Run, TuiError> {
        let result: RunResult = self.call("runs.mark_seen", params).await?;
        Ok(result.run)
    }

    pub async fn cancel_run(&self, params: &RunsCancelParams) -> Result<(), TuiError> {
        let _: Empty = self.call("runs.cancel", params).await?;
        Ok(())
    }

    pub async fn load_approvals(
        &self,
        params: &ApprovalsListParams,
    ) -> Result<Vec<Approval>, TuiError> {
        let result: ApprovalsListResult = self.call("approvals.list", params).await?;
        Ok(result.approvals)
    }

    pub async fn run_now(&self, params: &AgentsRunNowParams) -> Result<(), TuiError> {
        let _: Empty = self.call("agents.run_now", params).await?;
        Ok(())
    }

    pub async fn create_agent(&self, params: &AgentsCreateParams) -> Result<Agent, TuiError> {
        let result: AgentResult = self.call("agents.create", params).await?;
        Ok(result.agent)
    }

    pub async fn update_agent(&self, params: &AgentsUpdateParams) -> Result<Agent, TuiError> {
        let result: AgentResult = self.call("agents.update", params).await?;
        Ok(result.agent)
    }

    /// `agents.archive` and `agents.restore` answer the agent; `agents.delete` answers nothing.
    pub async fn agent_lifecycle(
        &self,
        action: crate::team::Lifecycle,
        params: &zerohead_core::rpc::AgentsGetParams,
    ) -> Result<Option<Agent>, TuiError> {
        if action == crate::team::Lifecycle::Delete {
            let _: Empty = self.call(action.method(), params).await?;
            return Ok(None);
        }
        let result: AgentResult = self.call(action.method(), params).await?;
        Ok(Some(result.agent))
    }

    pub async fn create_project(&self, params: &ProjectsCreateParams) -> Result<Project, TuiError> {
        let result: ProjectResult = self.call("projects.create", params).await?;
        Ok(result.project)
    }

    pub async fn update_project(&self, params: &ProjectsUpdateParams) -> Result<Project, TuiError> {
        let result: ProjectResult = self.call("projects.update", params).await?;
        Ok(result.project)
    }

    pub async fn list_dirs(&self, params: &FsListDirsParams) -> Result<FsListDirsResult, TuiError> {
        self.call("fs.list_dirs", params).await
    }

    pub async fn create_dir(
        &self,
        params: &FsCreateDirParams,
    ) -> Result<FsCreateDirResult, TuiError> {
        self.call("fs.create_dir", params).await
    }

    pub async fn read_memory_page(
        &self,
        params: &MemoryReadParams,
    ) -> Result<MemoryPage, TuiError> {
        let result: MemoryPageResult = self.call("memory.read", params).await?;
        Ok(result.page)
    }

    pub async fn write_memory_page(
        &self,
        params: &MemoryWriteParams,
    ) -> Result<MemoryWriteResult, TuiError> {
        self.call("memory.write", params).await
    }

    pub async fn delete_memory_page(
        &self,
        params: &MemoryDeleteParams,
    ) -> Result<MemoryChange, TuiError> {
        let result: MemoryChangeResult = self.call("memory.delete", params).await?;
        Ok(result.change)
    }

    pub async fn search_memory(
        &self,
        params: &MemorySearchParams,
    ) -> Result<Vec<MemorySearchHit>, TuiError> {
        let result: MemorySearchResult = self.call("memory.search", params).await?;
        Ok(result.hits)
    }

    pub async fn load_memory_changes(
        &self,
        params: &MemoryChangesParams,
    ) -> Result<MemoryChangesResult, TuiError> {
        self.call("memory.changes", params).await
    }

    pub async fn load_memory_diff(
        &self,
        params: &MemoryChangeDiffParams,
    ) -> Result<String, TuiError> {
        let result: MemoryChangeDiffResult = self.call("memory.change_diff", params).await?;
        Ok(result.diff)
    }

    pub async fn undo_memory_change(
        &self,
        params: &MemoryUndoParams,
    ) -> Result<MemoryChange, TuiError> {
        let result: MemoryChangeResult = self.call("memory.undo", params).await?;
        Ok(result.change)
    }

    pub async fn approve_memory_proposal(
        &self,
        params: &MemoryApproveParams,
    ) -> Result<MemoryChange, TuiError> {
        let result: MemoryChangeResult = self.call("memory.approve", params).await?;
        Ok(result.change)
    }

    pub async fn reject_memory_proposal(
        &self,
        params: &MemoryRejectParams,
    ) -> Result<(), TuiError> {
        let _: Empty = self.call("memory.reject", params).await?;
        Ok(())
    }

    pub async fn load_harnesses(
        &self,
        api_level: u32,
    ) -> Result<Option<Vec<HarnessInfo>>, TuiError> {
        if api_level < HARNESS_API_LEVEL {
            return Ok(None);
        }
        match self
            .call::<Empty, HarnessesResult>("harness.list", &Empty {})
            .await
        {
            Ok(result) => Ok(Some(result.harnesses)),
            Err(_) => Ok(None),
        }
    }

    /// `harness.models` (API level 32). `None` below that level or on error.
    pub async fn load_harness_models(
        &self,
        api_level: u32,
        harness: Option<AdapterKind>,
        refresh: bool,
    ) -> Result<Option<Vec<HarnessModels>>, TuiError> {
        if api_level < crate::models::MODEL_CATALOG_API_LEVEL {
            return Ok(None);
        }
        match self
            .call::<HarnessModelsParams, HarnessModelsResult>(
                "harness.models",
                &HarnessModelsParams {
                    harness,
                    refresh: refresh.then_some(true),
                },
            )
            .await
        {
            Ok(result) => Ok(Some(result.catalogs)),
            Err(_) => Ok(None),
        }
    }

    /// `openrouter.models` (API level 32). `None` below that level or on error.
    pub async fn load_openrouter_models(
        &self,
        api_level: u32,
        refresh: bool,
    ) -> Result<Option<OpenRouterModelsResult>, TuiError> {
        if api_level < crate::models::MODEL_CATALOG_API_LEVEL {
            return Ok(None);
        }
        Ok(self
            .call::<OpenRouterModelsParams, OpenRouterModelsResult>(
                "openrouter.models",
                &OpenRouterModelsParams {
                    refresh: refresh.then_some(true),
                },
            )
            .await
            .ok())
    }

    /// `update.status` (API level 8). `None` below it, and when the call fails: Home says
    /// nothing about updates then, and Settings asks again when it opens.
    pub async fn load_update_status(
        &self,
        api_level: u32,
    ) -> Result<Option<zerohead_core::update::UpdateStatus>, TuiError> {
        if api_level < crate::updates::UPDATE_API_LEVEL {
            return Ok(None);
        }
        Ok(self.call("update.status", &Empty {}).await.ok())
    }

    pub async fn subscribe_company(&self, company_id: &CompanyId) -> Result<(), TuiError> {
        let _: Empty = self
            .call(
                "events.subscribe",
                &EventsSubscribeParams {
                    company_id: company_id.clone(),
                },
            )
            .await?;
        Ok(())
    }

    pub async fn unsubscribe_company(&self, company_id: &CompanyId) -> Result<(), TuiError> {
        let _: Empty = self
            .call(
                "events.unsubscribe",
                &EventsUnsubscribeParams {
                    company_id: company_id.clone(),
                },
            )
            .await?;
        Ok(())
    }

    pub async fn load_run_log(
        &self,
        company_id: &CompanyId,
        run_id: &RunId,
    ) -> Result<Vec<RunLogEntry>, TuiError> {
        let result: RunsLogResult = self
            .call(
                "runs.log",
                &RunsLogParams {
                    company_id: company_id.clone(),
                    run_id: run_id.clone(),
                    after_seq: None,
                },
            )
            .await?;
        Ok(result.entries)
    }

    /// Loads everything the shell and read-only Home screen display for one company.
    /// Read-only: never calls `runs.mark_seen` or any mutating method.
    pub async fn load_company_snapshot(
        &self,
        company_id: &CompanyId,
        api_level: u32,
        harnesses: Option<&[HarnessInfo]>,
    ) -> Result<CompanyData, TuiError> {
        let mut data = CompanyData {
            loaded: true,
            ..CompanyData::default()
        };

        let agents_params = AgentsListParams {
            company_id: company_id.clone(),
            archived: None,
            deleted: None,
        };
        let approvals_params = ApprovalsListParams {
            company_id: company_id.clone(),
            status: Some(ApprovalStatus::Pending),
            limit: None,
        };
        let proposals_params = MemoryProposalsParams {
            company_id: company_id.clone(),
            agent_id: None,
        };
        let budgets_params = BudgetsListParams {
            company_id: company_id.clone(),
        };
        let runs_params = RunsListParams {
            company_id: company_id.clone(),
            agent_id: None,
            task_id: None,
            unseen_failed: None,
            limit: Some(100),
        };
        let tasks_params = TasksListParams {
            company_id: company_id.clone(),
            status: None,
            assignee_agent_id: None,
            project_id: None,
            routine_id: None,
            kind: None,
            include_chat: None,
        };
        let projects_params = ProjectsListParams {
            company_id: company_id.clone(),
        };
        let pages_params = MemoryListParams {
            company_id: company_id.clone(),
            folder: None,
            agent_id: None,
        };
        let costs_params = CostsSummaryParams {
            company_id: company_id.clone(),
            from: None,
            to: None,
            group_by: CostGroup::Agent,
        };

        let (agents, approvals, proposals, budgets, runs, tasks, projects, pages, costs) = tokio::join!(
            self.call::<_, AgentsListResult>("agents.list", &agents_params),
            self.call::<_, ApprovalsListResult>("approvals.list", &approvals_params),
            self.call::<_, MemoryProposalsResult>("memory.proposals", &proposals_params),
            self.call::<_, BudgetsListResult>("budgets.list", &budgets_params),
            self.call::<_, RunsListResult>("runs.list", &runs_params),
            self.call::<_, TasksListResult>("tasks.list", &tasks_params),
            self.call::<_, ProjectsListResult>("projects.list", &projects_params),
            self.call::<_, MemoryListResult>("memory.list", &pages_params),
            self.call::<_, CostsSummaryResult>("costs.summary", &costs_params),
        );

        match agents {
            Ok(res) => data.agents = res.agents,
            Err(_) => data.partial_error = true,
        }
        match approvals {
            Ok(res) => data.approvals = res.approvals,
            Err(_) => data.partial_error = true,
        }
        match proposals {
            Ok(res) => data.proposals = res.proposals,
            Err(_) => data.partial_error = true,
        }
        match budgets {
            Ok(res) => data.budgets = res,
            Err(_) => data.partial_error = true,
        }
        match runs {
            Ok(res) => data.runs = res.runs,
            Err(_) => data.partial_error = true,
        }
        match tasks {
            Ok(res) => data.tasks = res.tasks,
            Err(_) => data.partial_error = true,
        }
        match projects {
            Ok(res) => {
                data.projects = res.projects;
                data.projects_known = true;
            }
            Err(_) => data.partial_error = true,
        }
        match pages {
            Ok(res) => data.memory_pages = res.pages,
            Err(_) => data.partial_error = true,
        }
        match costs {
            Ok(res) => data.costs = Some(res.rows),
            Err(_) => data.partial_error = true,
        }

        if api_level >= SEEN_MARK_API_LEVEL {
            match self
                .call::<_, RunsListResult>(
                    "runs.list",
                    &RunsListParams {
                        company_id: company_id.clone(),
                        agent_id: None,
                        task_id: None,
                        unseen_failed: Some(true),
                        limit: Some(500),
                    },
                )
                .await
            {
                Ok(res) => data.unseen_failed = res.runs,
                Err(_) => data.partial_error = true,
            }
        }

        if api_level >= TASK_COSTS_API_LEVEL {
            match self
                .call::<_, CostsByTaskResult>(
                    "costs.by_task",
                    &CostsByTaskParams {
                        company_id: company_id.clone(),
                    },
                )
                .await
            {
                Ok(res) => data.task_costs = Some(res.rows),
                Err(_) => data.partial_error = true,
            }
        }

        if api_level >= HARNESS_API_LEVEL
            && !unconnected_tools(&data.agents, harnesses).is_empty()
            && let Ok(res) = self
                .call::<_, HarnessWaitingResult>(
                    "harness.waiting",
                    &HarnessWaitingParams {
                        company_id: company_id.clone(),
                    },
                )
                .await
        {
            data.harness_waiting = res.agents;
        }

        // OpenRouter (API level 13): whether the key is set, and the runs that wait for it, only
        // while it is not and an active agent here needs it. A failure leaves Home quiet about it.
        if api_level >= crate::openrouter::OPENROUTER_API_LEVEL
            && let Ok(status) = self
                .call::<_, OpenRouterStatus>("openrouter.status", &Empty {})
                .await
        {
            data.openrouter_key_set = Some(status.key.set);
            let needs_it = data.agents.iter().any(|a| {
                a.status == AgentStatus::Active
                    && crate::openrouter::needs_install_key(a.adapter, &a.adapter_config)
            });
            if !status.key.set
                && needs_it
                && let Ok(res) = self
                    .call::<_, OpenRouterWaitingResult>(
                        "openrouter.waiting",
                        &OpenRouterWaitingParams {
                            company_id: company_id.clone(),
                        },
                    )
                    .await
            {
                data.openrouter_waiting = res.agents;
            }
        }

        // Teams (plan/22), only on a computer that has them. A failure leaves the tree without them.
        if api_level >= crate::teams::TEAMS_API_LEVEL
            && let Ok(res) = self
                .call::<_, zerohead_core::TeamsListResult>(
                    "teams.list",
                    &zerohead_core::TeamsListParams {
                        company_id: company_id.clone(),
                    },
                )
                .await
        {
            data.teams = res.teams;
        }

        // The archive, only on a computer that has one. A failure leaves it empty.
        if api_level >= crate::team::ARCHIVE_API_LEVEL
            && let Ok(res) = self
                .call::<_, AgentsListResult>(
                    "agents.list",
                    &AgentsListParams {
                        company_id: company_id.clone(),
                        archived: Some(true),
                        deleted: None,
                    },
                )
                .await
        {
            data.archived_agents = res.agents;
        }
        if api_level >= crate::team::ARCHIVE_API_LEVEL
            && let Ok(res) = self
                .call::<_, AgentsListResult>(
                    "agents.list",
                    &AgentsListParams {
                        company_id: company_id.clone(),
                        archived: None,
                        deleted: Some(true),
                    },
                )
                .await
        {
            data.deleted_agents = res.agents.into_iter().map(state::as_deleted).collect();
        }

        // Names, and Home's expired Composio accounts. A failure is not an incomplete company
        // and does not wake anything.
        if let Ok(res) = self
            .call::<_, ConnectorsListResult>(
                "connectors.list",
                &ConnectorsListParams {
                    company_id: company_id.clone(),
                },
            )
            .await
        {
            data.connectors = res.connectors;
        }
        // Home's triggers held at their cap (API level 12). A failure leaves Home quiet about it.
        if api_level >= crate::composio::TRIGGERS_API_LEVEL
            && let Ok(res) = self
                .call::<_, zerohead_core::triggers::TriggersListResult>(
                    "triggers.list",
                    &zerohead_core::triggers::TriggersListParams {
                        company_id: company_id.clone(),
                        connector_id: None,
                    },
                )
                .await
        {
            data.triggers = res.triggers;
        }

        // Whether agents may change their own instructions, for the agent's page (API level 18).
        if api_level >= crate::team::OWN_INSTRUCTIONS_API_LEVEL
            && let Ok(res) = self
                .call::<_, zerohead_core::rpc::CompanySettingsResult>(
                    "companies.settings",
                    &zerohead_core::rpc::CompanySettingsParams {
                        company_id: company_id.clone(),
                    },
                )
                .await
        {
            data.own_instructions_company = Some(res.settings.agents_edit_own_instructions);
            if api_level >= crate::team::ALL_CONNECTORS_API_LEVEL {
                data.use_all_connectors_company = Some(res.settings.agents_use_all_connectors);
            }
            if api_level >= crate::connectors::CONNECTOR_TOOL_CONTROLS_API_LEVEL {
                data.granular_connector_access_company =
                    Some(res.settings.granular_connector_access);
            }
            if api_level >= crate::composio::COMPOSIO_DIRECT_API_LEVEL {
                data.outside_calls_need_approval_company =
                    Some(res.settings.outside_calls_need_approval);
            }
            if api_level >= crate::team::SUBAGENT_CONTROL_API_LEVEL {
                data.full_subagent_control_company =
                    Some(res.settings.agents_full_subagent_control);
            }
            if api_level >= crate::fallback::FALLBACK_MODELS_API_LEVEL {
                data.default_fallback_chain = res.settings.default_fallback_chain;
            }
        }

        // Load logs for currently running runs so Home can show each run's latest step.
        let running_ids: Vec<RunId> = data
            .runs
            .iter()
            .filter(|r| r.status == RunStatus::Running)
            .map(|r| r.id.clone())
            .collect();
        for run_id in running_ids {
            if let Ok(entries) = self.load_run_log(company_id, &run_id).await {
                let log = data.run_logs.entry(run_id).or_default();
                state::merge_run_log(log, entries);
            }
        }

        Ok(data)
    }
}

async fn dispatch_frame(
    text: &str,
    pending: &PendingMap,
    event_tx: &mpsc::Sender<ServerMessage>,
    flags: &SocketFlags,
) {
    let Ok(raw) = serde_json::from_str::<Value>(text) else {
        return;
    };
    if raw.get("event").is_some() {
        if raw.get("company_id").is_some() {
            if let Ok(frame) = serde_json::from_value::<EventFrame>(raw) {
                deliver(event_tx, flags, ServerMessage::Event(Box::new(frame)));
            }
        } else if let Ok(frame) = serde_json::from_value::<InstallEventFrame>(raw) {
            deliver(
                event_tx,
                flags,
                ServerMessage::InstallEvent(Box::new(frame)),
            );
        }
        return;
    }

    if let Ok(response) = serde_json::from_value::<Response>(raw) {
        match response {
            Response::Success { id, result, .. } => {
                if let Some(tx) = pending.lock().await.remove(&id) {
                    let _ = tx.send(Ok(result));
                }
            }
            Response::Failure { id, error, .. } => {
                if let Some(tx) = pending.lock().await.remove(&id) {
                    let _ = tx.send(Err(TuiError::Rpc {
                        method: format!("request #{id}"),
                        error,
                    }));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_full_event_channel_still_delivers_the_rpc_response() {
        let (event_tx, _event_rx) = mpsc::channel(1);
        event_tx.try_send(ServerMessage::Closed).unwrap();
        let flags = SocketFlags::default();
        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = oneshot::channel();
        pending.lock().await.insert("7".into(), tx);

        let response = r#"{"id":"7","ok":true,"result":{"ready":true}}"#;
        let dispatched = tokio::time::timeout(
            Duration::from_millis(200),
            dispatch_frame(response, &pending, &event_tx, &flags),
        )
        .await;
        assert!(
            dispatched.is_ok(),
            "a full event channel must not stall the reader"
        );
        let value = rx.await.unwrap().unwrap();
        assert_eq!(value["ready"], true);

        deliver(
            &event_tx,
            &flags,
            ServerMessage::Event(Box::new(EventFrame {
                company_id: CompanyId::from("c1"),
                seq: 1,
                event: zerohead_core::Event::CompanyUpdated {
                    company: Company {
                        id: CompanyId::from("c1"),
                        name: "Acme".into(),
                        created_at: 0,
                        updated_at: 0,
                    },
                },
            })),
        );
        assert!(flags.overflow.load(Ordering::Relaxed));
    }
}
