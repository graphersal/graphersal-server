//! The server's error answers: one problem document of RFC 9457 (`application/problem+json`)
//! for every error the server makes, and THE code table they come from.
//!
//! A problem document (JSON keys in this order):
//!
//! ```json
//! {"type": "https://server.graphersal.dev/docs/reference/errors.html#7501",
//!  "title": "Database not found", "status": 404,
//!  "detail": "no database or alias 'x' on this server", "code": 7501, "retryable": false,
//!  "help": "GET /api/v1/admin/databases lists the databases and aliases",
//!  "details": {"name": "x"}}
//! ```
//!
//! `type` is the code's anchor on the book page `book/src/reference/errors.md` (published at
//! [`ERRORS_PAGE`]); `title` is stable per code (it changes only in a minor release, with a
//! note); `status` is the code's HTTP status; `detail` says what happened this time; `code`
//! and `retryable` come from the table; `help` (free text that improves) says what to do;
//! `details` carries the code's documented data (`revision`, `state`, `login`, `parameter`,
//! `field`, `name`). `instance` is left out: a server-made error happens before a run exists.
//! A `503` that may be retried also carries `Retry-After: 1`.
//!
//! **Numbers.** Shared meanings use the engine's numbers (graphersal-serve's code table): the
//! general codes `0001`-`0012`, the security codes `2000`, `2005`, `2006`, `5009` (a stale
//! revision), `6006`, `6008`, `7000`, `7002`, `7003`, `7004` and the generic codes of the groups.
//! The server owns the sub-ranges `x500`-`x999` of every group and `9500`-`9999`; the engine
//! never takes a number there. The `x000` code of a group is its generic code (`0001` for the
//! general group). New codes may be added at any time; a code never changes its meaning or its
//! status.
//!
//! The shape is the engine's `Problem`/`ProblemCode` (graphersal-session 0.12), field for field,
//! so the engine's type replaces this local one without a change on the wire.

use graphersal_serve::{HttpError, Response};
use serde_json::{Map, Value};

/// The book page documenting every code; a code's `type` URI is this plus `#<code>` (four
/// digits).
pub(crate) const ERRORS_PAGE: &str = "https://server.graphersal.dev/docs/reference/errors.html";

/// The media type of a problem document.
pub(crate) const PROBLEM_CONTENT_TYPE: &str = "application/problem+json";

/// One entry of the code table: number, snake_case name, stable title, HTTP status, whether a
/// retry can help, documentation page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ProblemCode {
    code: u16,
    name: &'static str,
    title: &'static str,
    status: u16,
    retryable: bool,
    docs: &'static str,
}

impl ProblemCode {
    /// A code documented on [`ERRORS_PAGE`].
    pub(crate) const fn new(
        code: u16,
        name: &'static str,
        title: &'static str,
        status: u16,
        retryable: bool,
    ) -> Self {
        ProblemCode {
            code,
            name,
            title,
            status,
            retryable,
            docs: ERRORS_PAGE,
        }
    }

    /// The number (JSON `code`).
    pub(crate) const fn code(&self) -> u16 {
        self.code
    }

    /// The snake_case name.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn name(&self) -> &'static str {
        self.name
    }

    /// The stable title (JSON `title`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn title(&self) -> &'static str {
        self.title
    }

    /// The HTTP status of every answer of this code.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn status(&self) -> u16 {
        self.status
    }

    /// Whether the same request can succeed later (JSON `retryable`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const fn retryable(&self) -> bool {
        self.retryable
    }

    /// The `type` URI: the documentation page and the code's anchor (`...#7501`).
    pub(crate) fn type_uri(&self) -> String {
        format!("{}#{:04}", self.docs, self.code)
    }

    /// The table's entry of `code`, `None` for a number it does not hold.
    pub(crate) fn of(code: u16) -> Option<ProblemCode> {
        codes::ALL
            .binary_search_by_key(&code, |entry| entry.code)
            .ok()
            .map(|at| codes::ALL[at])
    }

    /// The generic code of an HTTP `status` (an answer that names a status, not a code); a
    /// status without one keeps its status under the general code's name and title.
    pub(crate) fn for_status(status: u16) -> ProblemCode {
        match status {
            400 => codes::INVALID_REQUEST,
            401 => codes::NOT_AUTHENTICATED,
            403 => codes::FORBIDDEN,
            404 => codes::NOT_FOUND,
            405 => codes::METHOD_NOT_ALLOWED,
            409 => codes::STATE_CONFLICT,
            412 => codes::REVISION_MISMATCH,
            413 => codes::BODY_TOO_LARGE,
            415 => codes::UNSUPPORTED_MEDIA_TYPE,
            500 => codes::INTERNAL_ERROR,
            503 => codes::BUSY,
            _ => {
                let mut code = codes::INTERNAL_ERROR;
                code.status = status;
                code
            }
        }
    }
}

macro_rules! code_table {
    ($($(#[$doc:meta])* $name:ident = $code:literal, $snake:literal, $title:literal, $status:literal, $retry:literal;)+) => {
        $($(#[$doc])* pub(crate) const $name: ProblemCode = ProblemCode::new($code, $snake, $title, $status, $retry);)+

        /// Every code of the table, in ascending order.
        pub(crate) const ALL: &[ProblemCode] = &[$($name),+];
    };
}

/// The server's code table (module docs), one constant per code. The book page
/// `book/src/reference/errors.md` has one row per code (a test checks it).
pub(crate) mod codes {
    use super::ProblemCode;

    code_table! {
        /// An unexpected failure; also a status the table has no code for.
        INTERNAL_ERROR = 1, "internal_error", "Internal error", 500, false;
        /// The body is not valid JSON (or not UTF-8).
        MALFORMED_JSON = 2, "malformed_json", "Malformed JSON body", 400, false;
        /// The body's media type is not accepted (`Content-Type: application/json` expected).
        UNSUPPORTED_MEDIA_TYPE = 3, "unsupported_media_type", "Unsupported media type", 415, false;
        /// The body holds a key the endpoint does not know (`details.field`).
        UNKNOWN_FIELD = 4, "unknown_field", "Unknown field", 400, false;
        /// The body lacks a field, has one of the wrong type, or is not an object.
        INVALID_REQUEST_BODY = 5, "invalid_request_body", "Invalid request body", 400, false;
        /// The body is larger than the endpoint accepts (the JSON limit, the login's 4 KiB, the
        /// upload limit).
        BODY_TOO_LARGE = 6, "body_too_large", "Request body too large", 413, false;
        /// No endpoint at this path (also the admin API for a caller without the admin role).
        UNKNOWN_ENDPOINT = 7, "unknown_endpoint", "Unknown endpoint", 404, false;
        /// The endpoint does not answer this method.
        METHOD_NOT_ALLOWED = 8, "method_not_allowed", "Method not allowed", 405, false;
        /// The endpoint is served under another prefix (`/api/v1/` or `/api/ui/`).
        ENDPOINT_MOVED = 9, "endpoint_moved", "Endpoint served at another path", 404, false;
        /// The feature behind the endpoint is switched off (`server.toml [mcp] enabled = false`).
        FEATURE_OFF = 10, "feature_off", "Feature switched off", 404, false;
        /// A URL query parameter is unknown, repeated or invalid (`details.parameter`).
        INVALID_QUERY_PARAMETER = 11, "invalid_query_parameter", "Invalid query parameter", 400, false;
        /// Nothing at this path (a file of the web UI).
        NOT_FOUND = 12, "not_found", "Not found", 404, false;
        /// A request that cannot be served as asked (the generic validation code).
        INVALID_REQUEST = 1000, "invalid_request", "Invalid request", 400, false;
        /// A database, alias or user name the naming rules refuse.
        INVALID_NAME = 1501, "invalid_name", "Invalid name", 400, false;
        /// A value of the request does not fit (a schema, a setting, a path, a model archive).
        INVALID_INPUT = 1502, "invalid_input", "Invalid input", 400, false;
        /// An import or model source of no format the server reads.
        UNSUPPORTED_SOURCE = 1504, "unsupported_source", "Unsupported import or model source", 415, false;
        /// The MCP profile is not valid.
        INVALID_MCP_PROFILE = 1505, "invalid_mcp_profile", "Invalid MCP profile", 400, false;
        /// The request names no `Host` (the API descriptions need it for their server URL).
        MISSING_HOST = 1506, "missing_host", "Request names no Host", 400, false;
        /// A request refused for a security reason (the generic security code).
        FORBIDDEN = 2000, "forbidden", "Forbidden", 403, false;
        /// The `Host` header names no host this server answers for.
        HOST_REJECTED = 2005, "host_rejected", "Host not allowed", 403, false;
        /// The `Origin` header names another site.
        ORIGIN_REJECTED = 2006, "origin_rejected", "Cross-origin request refused", 403, false;
        /// No credentials where they are needed (`details.login`: the login page).
        NOT_AUTHENTICATED = 2501, "not_authenticated", "Not authenticated", 401, false;
        /// A bearer token (or a login's token) no user holds.
        TOKEN_INVALID = 2502, "token_invalid", "Token not valid", 401, false;
        /// The session cookie names no live session (it is cleared with the answer).
        SESSION_ENDED = 2503, "session_ended", "Session ended", 401, false;
        /// Needs the operator token or an admin user's token, also with access control off.
        OPERATOR_REQUIRED = 2504, "operator_required", "Needs the operator or an admin user's token", 403, false;
        /// A persistence failure (the generic persistence code).
        PERSISTENCE_FAILED = 4000, "persistence_failed", "Persistence failed", 500, false;
        /// A Store operation of an admin action failed.
        STORE_FAILED = 4501, "store_failed", "Store operation failed", 500, false;
        /// A file system operation failed.
        FILE_SYSTEM_ERROR = 4502, "file_system_error", "File system error", 500, false;
        /// A server backup archive cannot be restored (damaged, changed, not a server backup).
        BACKUP_ARCHIVE_INVALID = 4503, "backup_archive_invalid", "Server backup archive invalid", 400, false;
        /// A shared model blob is damaged (its bytes do not match its name).
        MODEL_DAMAGED = 4504, "model_damaged", "Shared model blob damaged", 500, false;
        /// `If-Match` names another revision than the current one (`details.revision`).
        REVISION_MISMATCH = 5009, "revision_mismatch", "Revision mismatch", 412, false;
        /// The job queue cannot take the request now (`Retry-After`).
        BUSY = 6006, "busy", "Busy", 503, true;
        /// The server's connection limit is reached (`Retry-After`).
        TOO_MANY_CONNECTIONS = 6008, "too_many_connections", "Too many connections", 503, true;
        /// An operation the state of a database or of the server does not allow (the generic
        /// state code).
        STATE_CONFLICT = 7000, "state_conflict", "State conflict", 409, false;
        /// The server or the database is still loading (`Retry-After`).
        LOADING = 7002, "loading", "Loading", 503, true;
        /// The database is read-only: its read-only flag, or a base (frozen for good).
        READ_ONLY = 7003, "read_only", "Database is read-only", 409, false;
        /// The server is stopping (`Retry-After`).
        STOPPING = 7004, "stopping", "Stopping", 503, true;
        /// No database or alias of this name (or none the caller may reach).
        DATABASE_NOT_FOUND = 7501, "database_not_found", "Database not found", 404, false;
        /// The database is not loaded (`details.state`).
        DATABASE_NOT_LOADED = 7503, "database_not_loaded", "Database not loaded", 409, false;
        /// The database failed (its configuration or its last load).
        DATABASE_FAILED = 7504, "database_failed", "Database failed", 409, false;
        /// The database needs an embedding model the server does not hold.
        DATABASE_NEEDS_MODEL = 7505, "database_needs_model", "Database needs an embedding model", 409, false;
        /// The name is taken (databases and aliases share one namespace).
        NAME_IN_USE = 7506, "name_in_use", "Name in use", 409, false;
        /// The database is loaded, loading, unloading or being replaced: unload it, or wait.
        DATABASE_BUSY = 7507, "database_busy", "Database busy", 409, false;
        /// `mcp.toml` switches MCP off.
        MCP_SWITCHED_OFF = 7508, "mcp_switched_off", "MCP switched off", 503, false;
        /// MCP does not offer this name (`mcp.toml`).
        MCP_NOT_OFFERED = 7509, "mcp_not_offered", "MCP not offered for this name", 404, false;
        /// Another server runs on this server directory.
        SERVER_DIRECTORY_LOCKED = 7510, "server_directory_locked", "Server directory locked", 409, false;
        /// A server rule refuses the operation (the generic administration code).
        REFUSED = 9501, "refused", "Refused by a server rule", 409, false;
        /// No user of this name.
        USER_NOT_FOUND = 9502, "user_not_found", "User not found", 404, false;
        /// The change would leave no admin.
        LAST_ADMIN = 9503, "last_admin", "The last admin cannot be removed", 409, false;
        /// No backup of this name.
        BACKUP_NOT_FOUND = 9504, "backup_not_found", "Backup not found", 404, false;
        /// The import source does not exist.
        SOURCE_NOT_FOUND = 9505, "source_not_found", "Import source not found", 404, false;
        /// The shared models hold no model of this name.
        MODEL_NOT_FOUND = 9506, "model_not_found", "Model not found", 404, false;
        /// A model blob a Store import needs is nowhere.
        MODEL_UNAVAILABLE = 9507, "model_unavailable", "Model unavailable", 409, false;
        /// A model download is running already, or none runs (offline: none can).
        MODEL_DOWNLOAD_CONFLICT = 9508, "model_download_conflict", "Model download running or not possible", 409, false;
        /// The server cannot be stopped through its API (no stop hook).
        NOT_STOPPABLE = 9509, "not_stoppable", "Server cannot be stopped through its API", 409, false;
    }
}

/// One error answer (module docs): a code and what this occurrence says. Boxed: it travels
/// as the `Err` of every route.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Problem(Box<Fields>);

/// The members of a [`Problem`] (the engine's `Problem` fields).
#[derive(Debug, Clone, PartialEq)]
struct Fields {
    code: ProblemCode,
    detail: String,
    instance: Option<String>,
    help: Option<String>,
    details: Option<Value>,
}

impl Problem {
    /// A problem of `code` with `detail`.
    pub(crate) fn new(code: ProblemCode, detail: impl Into<String>) -> Self {
        Problem(Box::new(Fields {
            code,
            detail: detail.into(),
            instance: None,
            help: None,
            details: None,
        }))
    }

    /// The problem with its `help` (empty: none).
    pub(crate) fn with_help(mut self, help: impl Into<String>) -> Self {
        let help = help.into();
        self.0.help = (!help.is_empty()).then_some(help);
        self
    }

    /// The problem with one more key of `details`.
    pub(crate) fn with_detail_field(mut self, key: &str, value: Value) -> Self {
        match &mut self.0.details {
            Some(Value::Object(map)) => {
                map.insert(key.to_string(), value);
            }
            _ => {
                let mut map = Map::new();
                map.insert(key.to_string(), value);
                self.0.details = Some(Value::Object(map));
            }
        }
        self
    }

    /// The code.
    pub(crate) fn code(&self) -> ProblemCode {
        self.0.code
    }

    /// The HTTP status (the code's).
    pub(crate) fn status(&self) -> u16 {
        self.0.code.status
    }

    /// What this occurrence says.
    pub(crate) fn detail(&self) -> &str {
        &self.0.detail
    }

    /// The help, if any.
    pub(crate) fn help(&self) -> Option<&str> {
        self.0.help.as_deref()
    }

    /// The structured details, if any.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn details(&self) -> Option<&Value> {
        self.0.details.as_ref()
    }

    /// The JSON text: `{type, title, status, detail, instance?, code, retryable, help?,
    /// details?}` in this order.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn to_json_text(&self) -> String {
        self.to_json_text_with(&[])
    }

    /// [`Self::to_json_text`] with `extra` top-level members after the standard ones (the
    /// 401's `login`, kept for the engine's playground until the next engine minor).
    fn to_json_text_with(&self, extra: &[(&str, Value)]) -> String {
        let string = |text: &str| Value::String(text.to_string()).to_string();
        let mut out = String::with_capacity(160 + self.0.detail.len());
        out.push_str("{\"type\":");
        out.push_str(&string(&self.0.code.type_uri()));
        out.push_str(",\"title\":");
        out.push_str(&string(self.0.code.title));
        out.push_str(&format!(",\"status\":{}", self.0.code.status));
        out.push_str(",\"detail\":");
        out.push_str(&string(&self.0.detail));
        if let Some(instance) = &self.0.instance {
            out.push_str(",\"instance\":");
            out.push_str(&string(instance));
        }
        out.push_str(&format!(
            ",\"code\":{},\"retryable\":{}",
            self.0.code.code, self.0.code.retryable
        ));
        if let Some(help) = &self.0.help {
            out.push_str(",\"help\":");
            out.push_str(&string(help));
        }
        if let Some(details) = &self.0.details {
            out.push_str(",\"details\":");
            out.push_str(&details.to_string());
        }
        for (key, value) in extra {
            out.push(',');
            out.push_str(&string(key));
            out.push(':');
            out.push_str(&value.to_string());
        }
        out.push('}');
        out
    }

    /// The answer: `application/problem+json` with the code's status, `Cache-Control:
    /// no-store`, `X-Content-Type-Options: nosniff`; a retryable `503` also `Retry-After: 1`.
    pub(crate) fn response(&self) -> Response {
        self.response_with(&[])
    }

    /// [`Self::response`] with `extra` top-level members (see [`Self::to_json_text_with`]).
    pub(crate) fn response_with(&self, extra: &[(&str, Value)]) -> Response {
        let response = Response::new(self.status(), self.to_json_text_with(extra).into_bytes())
            .with_header("Content-Type", PROBLEM_CONTENT_TYPE)
            .with_header("Cache-Control", "no-store")
            .with_header("X-Content-Type-Options", "nosniff");
        if self.status() == 503 && self.0.code.retryable {
            response.with_header("Retry-After", "1")
        } else {
            response
        }
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.detail)
    }
}

impl std::error::Error for Problem {}

/// An error of graphersal-serve's request helpers (`json_body`, `text_body`, `copy_body_to`)
/// and its `HostCheck`, classified by its status and text until the engine's errors carry
/// their code.
impl From<HttpError> for Problem {
    fn from(err: HttpError) -> Self {
        let message = err.message();
        let code = match err.status() {
            400 if message.starts_with("malformed JSON body") || message.contains("not UTF-8") => {
                codes::MALFORMED_JSON
            }
            400 => codes::INVALID_REQUEST_BODY,
            403 if message.starts_with("cross-origin request") => codes::ORIGIN_REJECTED,
            403 => codes::HOST_REJECTED,
            404 => codes::UNKNOWN_ENDPOINT,
            405 => codes::METHOD_NOT_ALLOWED,
            413 => codes::BODY_TOO_LARGE,
            415 => codes::UNSUPPORTED_MEDIA_TYPE,
            500 => codes::INTERNAL_ERROR,
            other => ProblemCode::for_status(other),
        };
        Problem::new(code, message)
    }
}

/// The problem of a body that `serde` refused: an unknown key is [`codes::UNKNOWN_FIELD`]
/// (`details.field`), anything else [`codes::INVALID_REQUEST_BODY`].
pub(crate) fn body_problem(err: &serde_json::Error) -> Problem {
    body_problem_as(err, "invalid request body")
}

/// [`body_problem`] whose `detail` starts with `what` instead of `invalid request body`.
pub(crate) fn body_problem_as(err: &serde_json::Error, what: &str) -> Problem {
    let text = err.to_string();
    if let Some(rest) = text.strip_prefix("unknown field `")
        && let Some((field, _)) = rest.split_once('`')
    {
        return Problem::new(codes::UNKNOWN_FIELD, format!("{what}: {text}"))
            .with_detail_field("field", Value::String(field.to_string()));
    }
    Problem::new(codes::INVALID_REQUEST_BODY, format!("{what}: {text}"))
}

/// The problem of an unknown or repeated query parameter `parameter`.
pub(crate) fn query_problem(parameter: &str, detail: impl Into<String>) -> Problem {
    Problem::new(codes::INVALID_QUERY_PARAMETER, detail)
        .with_detail_field("parameter", Value::String(parameter.to_string()))
}

/// The reading side (the console's admin client): the `detail` of a problem document, else
/// the `error` of an older server's `{error}` body; with its `help` and `code`.
pub(crate) fn read_answer(json: &Value) -> (Option<String>, Option<String>, Option<u16>) {
    let text = |key: &str| json.get(key).and_then(Value::as_str).map(str::to_string);
    let message = text("detail").or_else(|| text("error"));
    let code = json
        .get("code")
        .and_then(Value::as_u64)
        .and_then(|code| u16::try_from(code).ok());
    (message, text("help"), code)
}

impl crate::error::ServerError {
    /// The problem document of this error (module docs): its code, its text as `detail`, the
    /// default help of its kind and its data in `details` (`revision` of a stale revision,
    /// `name` of a missing database or a taken name). A caller with a better help sets it over
    /// this one ([`Problem::with_help`]).
    pub(crate) fn problem(&self) -> Problem {
        use crate::error::ServerError as E;
        let name_field = |problem: Problem, name: &str| {
            problem.with_detail_field("name", Value::String(name.to_string()))
        };
        let code = match self {
            E::Io { .. } => codes::FILE_SYSTEM_ERROR,
            E::InvalidName { .. } => codes::INVALID_NAME,
            E::InvalidInput { .. } | E::InvalidListen { .. } => codes::INVALID_INPUT,
            E::UnsupportedSource { .. } => codes::UNSUPPORTED_SOURCE,
            E::Locked { .. } => codes::SERVER_DIRECTORY_LOCKED,
            E::NameInUse { .. } => codes::NAME_IN_USE,
            E::NotFound { .. } => codes::DATABASE_NOT_FOUND,
            E::DatabaseFailed { .. } => codes::DATABASE_FAILED,
            E::Refused { .. } => codes::REFUSED,
            E::Busy { .. } => codes::DATABASE_BUSY,
            E::ReadOnly { .. } => codes::READ_ONLY,
            E::Store { .. } => codes::STORE_FAILED,
            E::BackupNotFound { .. } => codes::BACKUP_NOT_FOUND,
            E::SourceNotFound { .. } => codes::SOURCE_NOT_FOUND,
            E::ModelNotFound { .. } => codes::MODEL_NOT_FOUND,
            E::ModelUnavailable { .. } => codes::MODEL_UNAVAILABLE,
            E::ModelDamaged { .. } => codes::MODEL_DAMAGED,
            E::UserNotFound { .. } => codes::USER_NOT_FOUND,
            E::LastAdmin { .. } => codes::LAST_ADMIN,
            E::Conflict { .. } => codes::REVISION_MISMATCH,
            E::BackupArchive { .. } => codes::BACKUP_ARCHIVE_INVALID,
            E::Remote { status, code, .. } => code
                .and_then(ProblemCode::of)
                .unwrap_or_else(|| ProblemCode::for_status(*status)),
            // Failures of the process itself (start, files, threads, the console's own
            // connection): not expected on a request; the generic code.
            E::NotEmpty { .. }
            | E::NotServerDir { .. }
            | E::Config { .. }
            | E::Bind { .. }
            | E::Thread { .. }
            | E::Serve { .. }
            | E::Connect { .. }
            | E::Random { .. }
            | E::InsecureDir { .. }
            | E::Service { .. }
            | E::DirectoryFormat { .. } => codes::INTERNAL_ERROR,
        };
        let problem = Problem::new(code, self.to_string());
        let help: Option<String> = match self {
            E::InvalidName { name, .. } if crate::names::is_reserved(name) => {
                Some(crate::names::RESERVED_HELP.to_string())
            }
            E::NotFound { .. } => {
                Some("GET /api/v1/admin/databases lists the databases and aliases".to_string())
            }
            E::ModelNotFound { .. } => Some(
                "GET /api/v1/admin/models lists the shared models; add one: POST \
                 /api/v1/admin/models {\"path\": \"<model directory or .gsnap>\"}"
                    .to_string(),
            ),
            E::BackupNotFound { database, .. } => Some(format!(
                "GET /api/v1/admin/databases/{database}/backups lists its backups"
            )),
            E::UserNotFound { .. } => Some("GET /api/v1/admin/users lists the users".to_string()),
            E::ModelUnavailable { .. } => Some(
                "add the model to the shared models, then import again: POST \
                 /api/v1/admin/models {\"path\": \"<model directory, .tar or .gsnap>\"} (or \
                 upload it in the Models tab of the web UI)"
                    .to_string(),
            ),
            E::ModelDamaged { blob, .. } => {
                let file = blob
                    .as_ref()
                    .and_then(|b| b.file_name())
                    .map(|hash| hash.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "<hash>".to_string());
                Some(format!(
                    "replace the damaged file in the shared models with an intact copy: restore \
                     it from a backup of the server directory, or remove it (DELETE \
                     /api/v1/admin/models/{file}, refused while a database uses it) and add the \
                     model again (POST /api/v1/admin/models), then import again"
                ))
            }
            E::Conflict { .. } => Some(crate::revision::CONFLICT_HELP.to_string()),
            E::Remote { help, .. } | E::Service { help, .. } => help.clone(),
            _ => None,
        };
        let problem = match help {
            Some(help) => problem.with_help(help),
            None => problem,
        };
        match self {
            E::Conflict { revision, .. } => {
                problem.with_detail_field("revision", Value::String(revision.clone()))
            }
            E::NotFound { name } | E::NameInUse { name, .. } | E::DatabaseFailed { name, .. } => {
                name_field(problem, name)
            }
            E::Busy { name, .. } | E::ReadOnly { name, .. } => name_field(problem, name),
            _ => problem,
        }
    }
}

impl From<crate::error::ServerError> for Problem {
    fn from(err: crate::error::ServerError) -> Self {
        err.problem()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ServerError;

    /// The range of the group a code belongs to may hold it: the shared numbers (the engine's)
    /// below `x500`, the server's own in `x500`-`x999` and `9500`-`9999`.
    fn is_engine_number(code: u16) -> bool {
        code % 1000 < 500 && code < 9000
    }

    /// The engine's numbers the server uses, with the engine's name and status (graphersal-serve
    /// 0.12's table, copied: the "pin" task replaces this module by the engine's type).
    const ENGINE: &[(u16, &str, u16)] = &[
        (1, "internal_error", 500),
        (2, "malformed_json", 400),
        (3, "unsupported_media_type", 415),
        (4, "unknown_field", 400),
        (5, "invalid_request_body", 400),
        (6, "body_too_large", 413),
        (7, "unknown_endpoint", 404),
        (8, "method_not_allowed", 405),
        (9, "endpoint_moved", 404),
        (10, "feature_off", 404),
        (11, "invalid_query_parameter", 400),
        (12, "not_found", 404),
        (1000, "invalid_request", 400),
        (2000, "forbidden", 403),
        (2005, "host_rejected", 403),
        (2006, "origin_rejected", 403),
        (4000, "persistence_failed", 500),
        (5009, "revision_mismatch", 412),
        (6006, "busy", 503),
        (6008, "too_many_connections", 503),
        (7000, "state_conflict", 409),
        (7002, "loading", 503),
        (7003, "read_only", 409),
        (7004, "stopping", 503),
    ];

    #[test]
    fn the_code_table_is_consistent() {
        let all = codes::ALL;
        for pair in all.windows(2) {
            assert!(
                pair[0].code() < pair[1].code(),
                "ascending and unique: {} then {}",
                pair[0].code(),
                pair[1].code()
            );
        }
        let mut names: Vec<&str> = all.iter().map(|c| c.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), all.len(), "unique names");
        let mut titles: Vec<&str> = all.iter().map(|c| c.title()).collect();
        titles.sort_unstable();
        titles.dedup();
        assert_eq!(titles.len(), all.len(), "unique titles");
        for code in all {
            let number = code.code();
            assert!((1..=9999).contains(&number), "{number}: in range");
            assert!(
                code.name()
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '_'),
                "{number}: snake_case name"
            );
            assert!(
                [400, 401, 403, 404, 405, 409, 412, 413, 415, 500, 503].contains(&code.status()),
                "{number}: status {}",
                code.status()
            );
            // A retryable code answers 503 (with Retry-After) or 409; the rest never asks for
            // a retry.
            if code.retryable() {
                assert_eq!(code.status(), 503, "{number}: retryable is 503");
            }
            if is_engine_number(number) {
                let engine = ENGINE.iter().find(|(n, _, _)| *n == number);
                let Some((_, name, status)) = engine else {
                    panic!("{number}: below x500 but not one of the engine's numbers");
                };
                assert_eq!(code.name(), *name, "{number}: the engine's name");
                assert_eq!(code.status(), *status, "{number}: the engine's status");
            } else {
                assert!(
                    number % 1000 >= 500,
                    "{number}: a server code lies in x500-x999 or 9500-9999"
                );
            }
            assert_eq!(
                code.type_uri(),
                format!("{ERRORS_PAGE}#{number:04}"),
                "{number}: type URI"
            );
            assert_eq!(ProblemCode::of(number), Some(*code));
        }
        // The generic code of every group the server answers in.
        for generic in [1, 1000, 2000, 4000, 7000] {
            assert!(ProblemCode::of(generic).is_some(), "generic {generic}");
        }
        // The generic code of every status a code has.
        for code in all {
            assert_eq!(
                ProblemCode::for_status(code.status()).status(),
                code.status(),
                "{}: a generic code for its status",
                code.code()
            );
        }
    }

    #[test]
    fn every_server_error_variant_has_its_code() {
        use std::path::PathBuf;
        let io = || std::io::Error::other("x");
        let cases: Vec<(ServerError, u16)> = vec![
            (ServerError::io("write", PathBuf::from("f"), io()), 4502),
            (ServerError::NotEmpty { path: "d".into() }, 1),
            (ServerError::NotServerDir { path: "d".into() }, 1),
            (
                ServerError::Config {
                    path: "f".into(),
                    message: "m".into(),
                },
                1,
            ),
            (
                ServerError::InvalidListen {
                    value: "v".into(),
                    message: "m".into(),
                },
                1502,
            ),
            (ServerError::Locked { path: "d".into() }, 7510),
            (
                ServerError::Bind {
                    address: "a".into(),
                    message: "m".into(),
                },
                1,
            ),
            (
                ServerError::Thread {
                    message: "m".into(),
                },
                1,
            ),
            (
                ServerError::InvalidName {
                    name: "n".into(),
                    message: "m".into(),
                },
                1501,
            ),
            (
                ServerError::NameInUse {
                    name: "n".into(),
                    holder: "database",
                },
                7506,
            ),
            (ServerError::NotFound { name: "n".into() }, 7501),
            (
                ServerError::DatabaseFailed {
                    name: "n".into(),
                    reason: "r".into(),
                },
                7504,
            ),
            (ServerError::refused("n", "m"), 9501),
            (ServerError::busy("n", "m"), 7507),
            (ServerError::read_only("n", "m"), 7003),
            (
                ServerError::Serve {
                    name: "n".into(),
                    message: "m".into(),
                },
                1,
            ),
            (
                ServerError::InvalidInput {
                    name: "n".into(),
                    message: "m".into(),
                },
                1502,
            ),
            (
                ServerError::Store {
                    name: "n".into(),
                    message: "m".into(),
                },
                4501,
            ),
            (
                ServerError::BackupNotFound {
                    database: "d".into(),
                    backup: "b".into(),
                },
                9504,
            ),
            (ServerError::SourceNotFound { path: "p".into() }, 9505),
            (
                ServerError::UnsupportedSource {
                    path: "p".into(),
                    message: "m".into(),
                },
                1504,
            ),
            (
                ServerError::Connect {
                    address: "a".into(),
                    message: "m".into(),
                },
                1,
            ),
            (ServerError::ModelNotFound { repo: "r".into() }, 9506),
            (
                ServerError::ModelUnavailable {
                    name: "n".into(),
                    repos: vec![],
                    message: "m".into(),
                },
                9507,
            ),
            (
                ServerError::ModelDamaged {
                    name: "n".into(),
                    blob: None,
                    message: "m".into(),
                },
                4504,
            ),
            (ServerError::UserNotFound { name: "n".into() }, 9502),
            (ServerError::LastAdmin { name: "n".into() }, 9503),
            (
                ServerError::Random {
                    message: "m".into(),
                },
                1,
            ),
            (
                ServerError::InsecureDir {
                    dir: "d".into(),
                    problems: vec![],
                    fixes: vec![],
                },
                1,
            ),
            (
                ServerError::Service {
                    message: "m".into(),
                    help: None,
                    log_tail: vec![],
                },
                1,
            ),
            (
                ServerError::Conflict {
                    what: "w".into(),
                    revision: "r".into(),
                },
                5009,
            ),
            (
                ServerError::BackupArchive {
                    path: "p".into(),
                    message: "m".into(),
                },
                4503,
            ),
            (
                ServerError::DirectoryFormat {
                    dir: "d".into(),
                    found: 9,
                    min: 1,
                    supported: 2,
                },
                1,
            ),
            (
                ServerError::Remote {
                    status: 404,
                    message: "m".into(),
                    help: None,
                    code: Some(7501),
                },
                7501,
            ),
            (
                ServerError::Remote {
                    status: 409,
                    message: "m".into(),
                    help: None,
                    code: None,
                },
                7000,
            ),
        ];
        for (err, code) in &cases {
            let problem = err.problem();
            assert_eq!(problem.code().code(), *code, "{err:?}");
            assert_eq!(problem.detail(), err.to_string(), "{err:?}");
            assert!(ProblemCode::of(*code).is_some(), "{code} in the table");
        }
        // The stale revision carries the current one.
        let stale = ServerError::Conflict {
            what: "aliases".into(),
            revision: "r7".into(),
        }
        .problem();
        assert_eq!(stale.status(), 412);
        assert_eq!(stale.details().unwrap()["revision"], "r7");
        assert!(stale.help().is_some());
    }

    #[test]
    fn a_problem_document_has_the_rfc_shape() {
        let problem = Problem::new(codes::DATABASE_NOT_FOUND, "no database or alias 'x'")
            .with_help("GET /api/v1/admin/databases lists them")
            .with_detail_field("name", Value::String("x".into()));
        let response = problem.response();
        assert_eq!(response.status(), 404);
        let header = |name: &str| {
            response
                .headers()
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.clone())
        };
        assert_eq!(header("Content-Type").unwrap(), PROBLEM_CONTENT_TYPE);
        assert_eq!(header("Cache-Control").unwrap(), "no-store");
        assert!(header("Retry-After").is_none());
        let text = String::from_utf8(response.body().to_vec()).unwrap();
        assert_eq!(text, problem.to_json_text());
        let keys: Vec<String> = serde_json::from_str::<Map<String, Value>>(&text)
            .unwrap()
            .keys()
            .cloned()
            .collect();
        // serde_json's map sorts its keys; the text keeps the RFC's order.
        assert!(text.starts_with("{\"type\":"), "{text}");
        assert!(
            text.find("\"title\"") < text.find("\"status\"")
                && text.find("\"detail\"") < text.find("\"code\"")
                && text.find("\"retryable\"") < text.find("\"help\""),
            "{text}"
        );
        for key in [
            "type",
            "title",
            "status",
            "detail",
            "code",
            "retryable",
            "help",
            "details",
        ] {
            assert!(keys.iter().any(|k| k == key), "{key} in {text}");
        }
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["type"], format!("{ERRORS_PAGE}#7501"));
        assert_eq!(value["title"], "Database not found");
        assert_eq!(value["code"], 7501);
        assert_eq!(value["retryable"], false);
        assert_eq!(value["details"]["name"], "x");
        // A retryable 503 says when to come back.
        let loading = Problem::new(codes::LOADING, "loading").response();
        assert!(
            loading
                .headers()
                .iter()
                .any(|(n, v)| n == "Retry-After" && v == "1")
        );
        let off = Problem::new(codes::MCP_SWITCHED_OFF, "off").response();
        assert!(!off.headers().iter().any(|(n, _)| n == "Retry-After"));
    }

    #[test]
    fn engine_request_errors_get_the_shared_codes() {
        let cases = [
            (HttpError::bad_request("malformed JSON body: x"), 2),
            (HttpError::bad_request("the body is not UTF-8"), 2),
            (HttpError::bad_request("the body must be a JSON object"), 5),
            (HttpError::new(413, "the body is larger than 1 bytes"), 6),
            (HttpError::new(415, "send the body as ..."), 3),
            (
                HttpError::new(403, "cross-origin request from x refused"),
                2006,
            ),
            (HttpError::new(403, "this server answers only ..."), 2005),
            (HttpError::new(500, "cannot store the body"), 1),
        ];
        for (err, code) in cases {
            let message = err.message().to_string();
            let problem = Problem::from(err);
            assert_eq!(problem.code().code(), code, "{message}");
            assert_eq!(problem.detail(), message);
        }
    }

    #[test]
    fn an_unknown_body_field_is_its_own_code() {
        #[derive(serde::Deserialize, Debug)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct Body {
            name: String,
        }
        let err = serde_json::from_value::<Body>(serde_json::json!({"name": "a", "revision": "r"}))
            .unwrap_err();
        let problem = body_problem(&err);
        assert_eq!(problem.code(), codes::UNKNOWN_FIELD);
        assert_eq!(problem.details().unwrap()["field"], "revision");
        let err = serde_json::from_value::<Body>(serde_json::json!({})).unwrap_err();
        assert_eq!(body_problem(&err).code(), codes::INVALID_REQUEST_BODY);
    }

    #[test]
    fn the_console_reads_problem_documents_and_old_error_bodies() {
        let problem: Value = serde_json::from_str(
            &Problem::new(codes::NAME_IN_USE, "taken")
                .with_help("h")
                .to_json_text(),
        )
        .unwrap();
        assert_eq!(
            read_answer(&problem),
            (Some("taken".into()), Some("h".into()), Some(7506))
        );
        let old = serde_json::json!({"error": "taken", "help": "h"});
        assert_eq!(
            read_answer(&old),
            (Some("taken".into()), Some("h".into()), None)
        );
    }

    /// Every code has its anchor and row on the book's errors page (the `type` URIs point at
    /// it); the page lists no code the table lacks.
    #[test]
    fn every_code_has_its_anchor_in_the_book() {
        let page = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("book")
            .join("src")
            .join("reference")
            .join("errors.md");
        let Ok(text) = std::fs::read_to_string(&page) else {
            // The published crate carries no book.
            return;
        };
        for code in codes::ALL {
            let anchor = format!("<a id=\"{:04}\"></a>", code.code());
            let line = text
                .lines()
                .find(|line| line.contains(&anchor))
                .unwrap_or_else(|| panic!("{} has no anchor {anchor} in errors.md", code.code()));
            assert!(
                line.contains(code.title()),
                "{}: the row names the title {:?}: {line}",
                code.code(),
                code.title()
            );
            assert!(
                line.contains(&format!("| {} |", code.status())),
                "{}: the row names the status {}: {line}",
                code.code(),
                code.status()
            );
            assert!(line.contains(&format!("`{}`", code.name())), "{line}");
        }
        let anchors = text.matches("<a id=\"").count();
        assert_eq!(anchors, codes::ALL.len(), "one anchor per code, no more");
    }
}
