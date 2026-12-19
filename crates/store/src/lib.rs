//! SQLite storage: `instance.sqlite` for the install and one `company.sqlite` per company under
//! `companies/<company-id>/`.
//!
//! Every call is synchronous. Async callers run them on blocking threads.

mod attachments;
mod chat;
mod company;
mod composio;
mod connect;
mod db;
mod fallback;
mod harness;
mod instance;
mod models;
mod openrouter;
mod personal_skills;
mod push;
mod secret;
mod standalone_chat;
mod update;
mod usage;
mod voice;

pub use attachments::{
    MediaLibraryQuery, NewStandaloneChatAttachment, StandaloneLibraryAttachment,
};
pub use chat::{
    CHAT_CALLBACK_RETENTION_MS, CHAT_DELIVERY_RETENTION_MS, CHAT_PAIR_CODE_LIFETIME_MS,
    CHAT_RATE_LIMIT_WINDOW_MS, ConsumeCallbackOutcome, NewChatCallback, NewChatDelivery,
    StoredChatBridge, StoredChatCallback, StoredChatDelivery, generate_callback_token,
    generate_chat_pair_code,
};
pub use company::{
    AgentNoticeParams, ApprovalRequest, Archived, BudgetPosition, CompanyDb, CompanyLibraryRow,
    ComposioConnectorPatch, ConnectorPatch, Decided, Deleted, EntityCostTotals, ExternalRequest,
    HireDecision, MAX_FEEDBACK_NOTE_CHARS, MAX_OPEN_SKILL_PROPOSALS_PER_AGENT, NewAgent,
    NewCompanyAttachment, NewComposioConnector, NewConnector, NewConnectorCall, NewCost,
    NewEstimate, NewRoutine, NewRunFeedback, NewSkillSource, NewTask, OwnerFlagOutcome,
    OwnerUpload, RecordedProcess, RecordedRuntime, ReportReplyPropagation, ReportUpOutcome,
    RoutineFire, RoutineFired, RoutinePatch, RunAttachmentUsage, RunFilter, RunFinish,
    RunTargetInfo, StoredAttachment, StoredConnector, TaskFilter, TaskPatch, TaskUpdateOutcome,
    TeamsChanged, UpsertTaskWorktree, normalize_agent_projects,
};
pub use company::{
    IncomingTriggerEvent, NewTrigger, TRIGGER_EVENTS_KEPT_MS, TRIGGER_NOTES_PER_TASK, TriggerPatch,
    TriggerRecord, TriggerWords,
};
pub use composio::StoredComposioConfig;
pub use connect::{StoredConnectDevice, UNNAMED_CONNECT_DEVICE};
pub use instance::Store;
pub use models::CachedModelCatalog;
pub use openrouter::StoredOpenRouterConfig;
pub use push::{StoredSubscription, VAPID_PRIVATE_SETTING};
pub use secret::new_token;
pub use standalone_chat::{
    ExpectedStandaloneChatCompaction, ExpectedStandaloneChatConfig, NewStandaloneChat,
    StandaloneChatCost, StandaloneChatFinish, StandaloneChatPatch, StoredStandaloneChat,
    derive_standalone_chat_title,
};
pub use update::{
    HelperOutcome, UpdateCheck, UpdateMode, UpdatePhase, UpdateState, copy_data, data_copy_dir,
    prune_data_copies, restore_data, write_update_outcome,
};
pub use voice::{StoredVoiceConfig, VoiceConfigWrite};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{0} not found")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    /// A change the rules refuse, said in plain words (`plan/22`).
    #[error("{0}")]
    Invalid(String),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, StoreError>;
