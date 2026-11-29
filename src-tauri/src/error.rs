//! The error every command returns, in a shape the UI can branch on.

use mosspit_core::backend::BackendError;
use mosspit_core::engine::EngineError;
use mosspit_core::keys::KeyError;
use mosspit_core::store::StoreError;
use serde::Serialize;
use ts_rs::TS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ErrorCode {
    Busy,
    NotFound,
    Invalid,
    Unreachable,
    Unauthorized,
    BackendStatus,
    Dropped,
    Protocol,
    Unsupported,
    KeyStoreUnavailable,
    KeyStore,
    Storage,
    /// The person cancelled the call.
    Cancelled,
    /// The desktop refused what it was asked, such as showing a notification.
    Desktop,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct CommandError {
    pub code: ErrorCode,
    /// A sentence for the user. It never contains a key.
    pub message: String,
}

impl From<EngineError> for CommandError {
    fn from(error: EngineError) -> Self {
        Self {
            code: code(&error),
            message: error.to_string(),
        }
    }
}

fn code(error: &EngineError) -> ErrorCode {
    match error {
        EngineError::Busy | EngineError::Occupied(_) => ErrorCode::Busy,
        EngineError::NotFound(_) => ErrorCode::NotFound,
        EngineError::Invalid(_) => ErrorCode::Invalid,
        EngineError::Cancelled => ErrorCode::Cancelled,
        EngineError::TimedOut => ErrorCode::Dropped,
        EngineError::Failed(_) => ErrorCode::BackendStatus,
        EngineError::Unreadable => ErrorCode::Protocol,
        EngineError::Rejected(_) => ErrorCode::Unauthorized,
        EngineError::Store(error) => store_code(error),
        EngineError::Keys(error) => key_code(error),
        EngineError::Backend(error) => backend_code(error),
    }
}

fn store_code(error: &StoreError) -> ErrorCode {
    match error {
        StoreError::NotFound(_) => ErrorCode::NotFound,
        StoreError::InUse(_) | StoreError::AlreadyAnswered => ErrorCode::Invalid,
        StoreError::Sqlite(_)
        | StoreError::Json(_)
        | StoreError::OutOfRange(_)
        | StoreError::TooNew { .. }
        | StoreError::Backup(_) => ErrorCode::Storage,
    }
}

fn key_code(error: &KeyError) -> ErrorCode {
    match error {
        KeyError::Unavailable(_) => ErrorCode::KeyStoreUnavailable,
        KeyError::Failed(_) => ErrorCode::KeyStore,
    }
}

fn backend_code(error: &BackendError) -> ErrorCode {
    match error {
        BackendError::Unreachable(_) | BackendError::TimedOut => ErrorCode::Unreachable,
        BackendError::Unauthorized => ErrorCode::Unauthorized,
        BackendError::Status { .. } => ErrorCode::BackendStatus,
        BackendError::Dropped | BackendError::Stalled => ErrorCode::Dropped,
        BackendError::Protocol(_) | BackendError::NotABackend => ErrorCode::Protocol,
        BackendError::Unsupported(_) => ErrorCode::Unsupported,
        BackendError::UnknownTurn => ErrorCode::NotFound,
        BackendError::InvalidRequest(_) => ErrorCode::Invalid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code_of(error: impl Into<EngineError>) -> ErrorCode {
        CommandError::from(error.into()).code
    }

    #[test]
    fn engine_errors_map_to_codes() {
        assert_eq!(code_of(EngineError::Busy), ErrorCode::Busy);
        assert_eq!(
            code_of(EngineError::Occupied(
                "Fern is still working on this conversation.".into()
            )),
            ErrorCode::Busy
        );
        assert_eq!(
            code_of(EngineError::NotFound("session s1".into())),
            ErrorCode::NotFound
        );
        assert_eq!(
            code_of(EngineError::Invalid("The message is empty.".into())),
            ErrorCode::Invalid
        );
    }

    #[test]
    fn interview_errors_map_to_codes() {
        assert_eq!(code_of(EngineError::Cancelled), ErrorCode::Cancelled);
        assert_eq!(code_of(EngineError::TimedOut), ErrorCode::Dropped);
        assert_eq!(
            code_of(EngineError::Failed(
                "The backend couldn't finish the run.".into()
            )),
            ErrorCode::BackendStatus
        );
        assert_eq!(code_of(EngineError::Unreadable), ErrorCode::Protocol);
        assert_eq!(
            code_of(EngineError::Rejected(
                "researcher's key was rejected. Change it under the Hermes section.".into()
            )),
            ErrorCode::Unauthorized
        );
        let error = CommandError::from(EngineError::Cancelled);
        assert_eq!(serde_json::to_value(&error).unwrap()["code"], "cancelled");
    }

    #[test]
    fn store_errors_map_to_codes() {
        assert_eq!(
            code_of(StoreError::NotFound("backend b1".into())),
            ErrorCode::NotFound
        );
        assert_eq!(
            code_of(StoreError::InUse("backend b1".into())),
            ErrorCode::Invalid
        );
        assert_eq!(code_of(StoreError::AlreadyAnswered), ErrorCode::Invalid);
        assert_eq!(
            code_of(StoreError::TooNew { found: 9, known: 1 }),
            ErrorCode::Storage
        );
        let json_error = serde_json::from_str::<u8>("x").unwrap_err();
        assert_eq!(code_of(StoreError::Json(json_error)), ErrorCode::Storage);
    }

    #[test]
    fn key_errors_map_to_codes() {
        assert_eq!(
            code_of(KeyError::Unavailable("locked".into())),
            ErrorCode::KeyStoreUnavailable
        );
        assert_eq!(
            code_of(KeyError::Failed("denied".into())),
            ErrorCode::KeyStore
        );
    }

    #[test]
    fn backend_errors_map_to_codes() {
        let cases = [
            (
                BackendError::Unreachable("refused".into()),
                ErrorCode::Unreachable,
            ),
            (BackendError::TimedOut, ErrorCode::Unreachable),
            (BackendError::Unauthorized, ErrorCode::Unauthorized),
            (
                BackendError::Status {
                    code: 500,
                    message: "oops".into(),
                    retry_after: None,
                },
                ErrorCode::BackendStatus,
            ),
            (BackendError::Dropped, ErrorCode::Dropped),
            (BackendError::Stalled, ErrorCode::Dropped),
            (
                BackendError::Protocol("bad json".into()),
                ErrorCode::Protocol,
            ),
            (
                BackendError::Unsupported("stopping"),
                ErrorCode::Unsupported,
            ),
            (BackendError::UnknownTurn, ErrorCode::NotFound),
            (
                BackendError::InvalidRequest("no model".into()),
                ErrorCode::Invalid,
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(code_of(error), expected);
        }
    }

    #[test]
    fn serialises_as_code_and_message() {
        let error = CommandError::from(EngineError::Backend(BackendError::Unauthorized));
        let json = serde_json::to_value(&error).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "code": "unauthorized",
                "message": "The backend rejected the key. Check the key in the backend's settings.",
            })
        );
        let error = CommandError::from(EngineError::Keys(KeyError::Unavailable("locked".into())));
        assert_eq!(
            serde_json::to_value(&error).unwrap()["code"],
            "key_store_unavailable"
        );
    }
}
