use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str) -> Self {
        Self { status, code }
    }
    pub fn unauthorized(code: &'static str) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, code)
    }
    pub fn forbidden(code: &'static str) -> Self {
        Self::new(StatusCode::FORBIDDEN, code)
    }
    pub fn unavailable(code: &'static str) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, code)
    }
    pub fn bad_request(code: &'static str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code)
    }
    pub fn not_found(code: &'static str) -> Self {
        Self::new(StatusCode::NOT_FOUND, code)
    }
    pub fn conflict(code: &'static str) -> Self {
        Self::new(StatusCode::CONFLICT, code)
    }
    /// `map_err(ApiError::unavailable_because("code"))`: a 503 that logs
    /// where it happened and what kind of error caused it. The cause's text
    /// is never logged (it may hold SQL, keys or message content); a
    /// database error logs its SQLSTATE or kind.
    #[track_caller]
    pub fn unavailable_because<E: 'static>(code: &'static str) -> impl FnOnce(E) -> Self {
        let at = std::panic::Location::caller();
        move |cause| {
            let any: &dyn std::any::Any = &cause;
            let (kind, sqlstate) = match any.downcast_ref::<sqlx::Error>() {
                Some(error) => (sqlx_kind(error), sqlstate(error)),
                None => (std::any::type_name::<E>(), None),
            };
            tracing::warn!(
                code,
                cause = kind,
                sqlstate = sqlstate.as_deref().unwrap_or("-"),
                at = %at,
                "Cloud request failed internally"
            );
            Self::unavailable(code)
        }
    }
}

/// A database error's SQLSTATE, when it is a well-formed one.
fn sqlstate(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|e| e.code())
        .filter(|c| {
            c.len() == 5
                && c.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        })
        .map(|c| c.into_owned())
}

/// What kind of database failure this was, without any of its text.
fn sqlx_kind(error: &sqlx::Error) -> &'static str {
    match error {
        sqlx::Error::Configuration(_) => "configuration",
        sqlx::Error::Database(_) => "database",
        sqlx::Error::Io(_) => "io",
        sqlx::Error::Tls(_) => "tls",
        sqlx::Error::Protocol(_) => "protocol",
        sqlx::Error::RowNotFound => "row_not_found",
        sqlx::Error::TypeNotFound { .. } => "type_not_found",
        sqlx::Error::ColumnIndexOutOfBounds { .. } => "column_index_out_of_bounds",
        sqlx::Error::ColumnNotFound(_) => "column_not_found",
        sqlx::Error::ColumnDecode { .. } => "column_decode",
        sqlx::Error::Decode(_) => "decode",
        sqlx::Error::PoolTimedOut => "pool_timed_out",
        sqlx::Error::PoolClosed => "pool_closed",
        sqlx::Error::WorkerCrashed => "worker_crashed",
        _ => "other",
    }
}

/// A refusal's code, kept on its response so middleware can log why a
/// request was refused without reading the body.
#[derive(Debug, Clone, Copy)]
pub struct ErrorCode(pub &'static str);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (self.status, Json(json!({ "error": self.code }))).into_response();
        response.extensions_mut().insert(ErrorCode(self.code));
        response
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(error: sqlx::Error) -> Self {
        // SQL errors can carry connection details, SQL and row contents. Log
        // only a validated SQLSTATE; never Display/Debug the error itself.
        if matches!(error, sqlx::Error::PoolTimedOut) {
            // Every connection in the process budget stayed busy for the
            // acquire timeout: fail fast with 503 instead of queueing.
            tracing::warn!(
                code = "database_pool_exhausted",
                "Cloud database pool exhausted"
            );
        }
        if let Some(code) = sqlstate(&error) {
            tracing::warn!(sqlstate = %code, "Cloud database operation failed");
        } else if !matches!(error, sqlx::Error::PoolTimedOut) {
            // Not a database answer (a dropped connection, TLS, decode): say
            // which, so a 503 never has no cause in the log.
            tracing::warn!(kind = sqlx_kind(&error), "Cloud database operation failed");
        }
        Self::unavailable("cloud_database_unavailable")
    }
}
