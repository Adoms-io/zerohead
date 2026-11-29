//! SQLite storage: `instance.sqlite` for the install and one `company.sqlite` per company under
//! `companies/<company-id>/`.
//!
//! Every call is synchronous. Async callers run them on blocking threads.

mod company;
mod db;
mod instance;
mod secret;

pub use company::{
    CompanyDb, NewAgent, NewTask, RecordedProcess, RunFilter, RunFinish, TaskFilter, TaskPatch,
};
pub use instance::Store;
pub use secret::new_token;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{0} not found")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, StoreError>;
