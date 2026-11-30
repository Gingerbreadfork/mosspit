//! String ids, one type per kind so they can't be mixed up.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

macro_rules! id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS)]
        #[serde(transparent)]
        #[ts(export)]
        pub struct $name(pub String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Self {
                Self(value.into())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_owned())
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }
    };
}

id!(
    /// One configured connection to a backend.
    BackendId
);
id!(
    /// One bot: an identity with any number of conversations.
    BotId
);
id!(
    /// One conversation with a bot, or a trial.
    SessionId
);
id!(
    /// One turn: a prompt and everything the backend does in reply.
    TurnId
);
id!(
    /// A question or approval the backend is waiting on.
    RequestId
);
id!(
    /// One tool call inside a turn.
    ToolCallId
);
id!(
    /// An image or file attached to a message.
    AttachmentId
);
id!(
    /// A standing job that sends one bot a message at set times.
    ScheduleId
);
id!(
    /// One group of bots in the list.
    GroupId
);
