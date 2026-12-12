//! ID newtypes. Every ID is a UUIDv7 as a lowercase hyphenated string.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

macro_rules! id {
    ($($name:ident),+ $(,)?) => {$(
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
        #[serde(transparent)]
        #[ts(export)]
        pub struct $name(String);

        impl $name {
            /// A new, time-ordered ID.
            #[allow(clippy::new_without_default)]
            pub fn new() -> Self {
                Self(uuid::Uuid::now_v7().to_string())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl From<String> for $name {
            fn from(id: String) -> Self {
                Self(id)
            }
        }

        impl From<&str> for $name {
            fn from(id: &str) -> Self {
                Self(id.to_owned())
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    )+};
}

id!(
    CompanyId,
    DeviceId,
    RemoteId,
    ProjectId,
    AgentId,
    TaskId,
    CommentId,
    WakeupId,
    RunId,
    ActivityId,
    CostId,
    BudgetId,
    IncidentId,
    ApprovalId,
    PushSubscriptionId,
    ConnectorId,
    ConnectorCallId,
    TriggerId,
    TriggerEventId,
    RoutineId,
    TeamId,
    InboxItemId,
    SkillSourceId,
    SkillUseId,
    RunFeedbackId,
    StandaloneChatId,
    StandaloneChatMessageId,
    AttachmentId,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_lowercase_hyphenated_uuid_v7() {
        let id = TaskId::new();
        let parsed = uuid::Uuid::parse_str(id.as_str()).unwrap();
        assert_eq!(parsed.get_version_num(), 7);
        assert_eq!(id.as_str(), parsed.hyphenated().to_string());
        assert_eq!(id.as_str(), id.as_str().to_lowercase());
    }

    #[test]
    fn ids_serialize_as_plain_strings() {
        let id = AgentId::from("abc");
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"abc\"");
        assert_eq!(serde_json::from_str::<AgentId>("\"abc\"").unwrap(), id);
    }
}
