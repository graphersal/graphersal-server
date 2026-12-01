//! The versioned paths of the server's own HTTP API (user decision 2026-12-01, the same
//! convention as graphersal-serve's per-database API): the public endpoints under `/api/v1/`
//! (described by `openapi/server.json`, served at `/openapi.json`), the endpoints only the
//! server's own UI uses under `/api/ui/` (unversioned, `openapi/server-ui.json` at
//! `/openapi-ui.json`, no compatibility promise). The former `/api/<endpoint>` paths stay served
//! as deprecated aliases: the same answer plus the headers `Deprecation` (RFC 9745) and
//! `Link: <successor>; rel="successor-version", <spec file>; rel="deprecation"`. `GET /api/info`
//! is the exception: the version-neutral discovery endpoint, served unversioned without
//! deprecation (and at `/api/v1/info`).
//!
//! ONE table ([`class_of`]) says which file an endpoint belongs to; the router normalises every
//! path to its unversioned form first ([`canonical`]), so every path check (the routes, the
//! upload limit, the body deadline, the admin-only refusals) sees the same endpoint for the
//! three forms. The tests (`api_version_tests.rs`) check the table against both OpenAPI files
//! and the router.

use std::borrow::Cow;

use graphersal_serve::{Method, Response};

/// The release in which the unversioned `/api/...` paths were deprecated (OpenAPI
/// `x-deprecated-since`; the tests check every alias of the files carries it).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const DEPRECATED_SINCE: &str = "0.4.0";

/// The `Deprecation` header of a deprecated alias: the RELEASE DATE of [`DEPRECATED_SINCE`]
/// (RFC 9745 allows only a date there: a structured-field date, `@` and Unix seconds; the
/// version stays in the OpenAPI files' `x-deprecated-since`). A release step sets it to the
/// release date of the release that first ships the deprecation; until 0.4.0 is released it
/// holds 2026-12-01T00:00:00Z, the day the versioned paths were decided (graphersal-serve's
/// `DEPRECATION_HEADER` holds the same day).
pub(crate) const DEPRECATION_HEADER: &str = "@1796083200";

/// The root path of the public description (`openapi/server.json`).
pub(crate) const PUBLIC_SPEC: &str = "/openapi.json";

/// The root path of the internal description of the UI's endpoints (`openapi/server-ui.json`).
pub(crate) const UI_SPEC: &str = "/openapi-ui.json";

/// The prefix of the public endpoints.
pub(crate) const V1_PREFIX: &str = "/api/v1/";

/// The prefix of the UI's endpoints.
pub(crate) const UI_PREFIX: &str = "/api/ui/";

/// Which OpenAPI file (and so which path prefix) an endpoint belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ApiClass {
    /// Public (`openapi/server.json`, `/api/v1/`).
    Public,
    /// Only the server's own UI (`openapi/server-ui.json`, `/api/ui/`): not a public API.
    Ui,
}

impl ApiClass {
    /// The path prefix the endpoints of this class are served under.
    pub(crate) fn prefix(self) -> &'static str {
        match self {
            ApiClass::Public => V1_PREFIX,
            ApiClass::Ui => UI_PREFIX,
        }
    }

    /// The root path of the OpenAPI file that describes the endpoints of this class (and their
    /// deprecated aliases).
    pub(crate) fn spec_path(self) -> &'static str {
        match self {
            ApiClass::Public => PUBLIC_SPEC,
            ApiClass::Ui => UI_SPEC,
        }
    }
}

/// The class of the API endpoint `endpoint` (the path after the prefix, e.g. `info`,
/// `admin/databases/acme/settings`) asked with `method`, or `None` for an endpoint the server
/// does not serve (answered `404` under every form). Only the database settings depend on the
/// method: `GET` (the settings screen's view) is the UI's, `PUT` (one atomic change) public.
pub(crate) fn class_of(method: &Method, endpoint: &str) -> Option<ApiClass> {
    use ApiClass::{Public, Ui};
    let endpoint = endpoint.trim_end_matches('/');
    let segments: Vec<&str> = endpoint.split('/').collect();
    let class = match segments.as_slice() {
        ["login" | "logout"] => Ui,
        ["info" | "databases"] => Public,
        ["admin", "mcp", "builtin" | "preview"] => Ui,
        ["admin", "databases", name, "settings"] if !name.is_empty() => {
            if matches!(method, Method::Get | Method::Head) {
                Ui
            } else {
                Public
            }
        }
        ["admin", ..] => Public,
        _ => return None,
    };
    Some(class)
}

/// How a request named its endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathForm {
    /// `/api/v1/<endpoint>`.
    V1,
    /// `/api/ui/<endpoint>`.
    Ui,
    /// `/api/<endpoint>`: the unversioned form of 0.3 and before (a deprecated alias).
    Legacy,
}

/// An `/api/` path split into its form and endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ApiPath<'a> {
    /// How the path named the endpoint.
    pub(crate) form: PathForm,
    /// The endpoint (the path after `/api/`, `/api/v1/` or `/api/ui/`).
    pub(crate) endpoint: &'a str,
}

impl<'a> ApiPath<'a> {
    /// The parts of `path` (without the query) when it starts with `/api/`, else `None`.
    pub(crate) fn parse(path: &'a str) -> Option<Self> {
        let rest = path.strip_prefix("/api/")?;
        let (form, endpoint) = if let Some(endpoint) = rest.strip_prefix("v1/") {
            (PathForm::V1, endpoint)
        } else if let Some(endpoint) = rest.strip_prefix("ui/") {
            (PathForm::Ui, endpoint)
        } else {
            (PathForm::Legacy, rest)
        };
        Some(ApiPath { form, endpoint })
    }

    /// The path the endpoint lives at when this form is the wrong one for it (a UI endpoint
    /// under `/api/v1/`, a public one under `/api/ui/`), for the `404`; `None` when the form
    /// serves it (an unclassified endpoint is `404` under every form anyway).
    pub(crate) fn misplaced(&self, method: &Method) -> Option<String> {
        let class = class_of(method, self.endpoint)?;
        let wrong = match self.form {
            PathForm::V1 => class == ApiClass::Ui,
            PathForm::Ui => class != ApiClass::Ui,
            PathForm::Legacy => false,
        };
        wrong.then(|| format!("{}{}", class.prefix(), self.endpoint))
    }

    /// The deprecation of this path when it is a deprecated alias (the unversioned form of a
    /// classified endpoint but `info`, the version-neutral discovery endpoint), else `None`.
    pub(crate) fn deprecation(&self, method: &Method) -> Option<Deprecated> {
        if self.form != PathForm::Legacy || self.endpoint == "info" {
            return None;
        }
        let class = class_of(method, self.endpoint)?;
        Some(Deprecated {
            successor: format!("{}{}", class.prefix(), self.endpoint),
            documented_in: class.spec_path(),
        })
    }
}

/// `path` (without the query) in the unversioned form every check of the router matches
/// (`/api/<endpoint>`), when it names a classified endpoint in the form that serves it; every
/// other path unchanged (a misplaced one too: it matches nothing and is answered `404`).
pub(crate) fn canonical<'a>(method: &Method, path: &'a str) -> Cow<'a, str> {
    match ApiPath::parse(path) {
        Some(api) if api.form != PathForm::Legacy && api.misplaced(method).is_none() => {
            Cow::Owned(format!("/api/{}", api.endpoint))
        }
        _ => Cow::Borrowed(path),
    }
}

/// The path a client of this server calls `endpoint` (e.g. `admin/databases`, without a
/// leading `/`) at: its versioned form (`/api/v1/...`, `/api/ui/...`); an unclassified
/// endpoint under `/api/v1/`. The console's requests.
pub(crate) fn path_of(method: &Method, endpoint: &str) -> String {
    let class = class_of(method, endpoint.split('?').next().unwrap_or_default())
        .unwrap_or(ApiClass::Public);
    format!("{}{endpoint}", class.prefix())
}

/// Which OpenAPI file a path names: `/openapi.json` and `/api/v1/openapi.json` the public one,
/// `/openapi-ui.json` and `/api/ui/openapi.json` the UI's.
pub(crate) fn spec_file_of(path: &str) -> Option<ApiClass> {
    match path {
        "/openapi.json" | "/api/v1/openapi.json" => Some(ApiClass::Public),
        "/openapi-ui.json" | "/api/ui/openapi.json" => Some(ApiClass::Ui),
        _ => None,
    }
}

/// A deprecated alias: the path to call instead and the OpenAPI file that documents the
/// deprecation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Deprecated {
    /// The successor path (`/api/v1/<endpoint>` or `/api/ui/<endpoint>`).
    pub(crate) successor: String,
    /// The root path of the OpenAPI file that lists the alias as deprecated.
    pub(crate) documented_in: &'static str,
}

impl Deprecated {
    /// The headers of an answer to the alias: `Deprecation` and ONE `Link` header with two
    /// links, the successor (`rel="successor-version"`) and the OpenAPI file of this server
    /// that documents the deprecation (`rel="deprecation"`, RFC 9745: a server-relative path).
    pub(crate) fn headers(&self) -> [(&'static str, String); 2] {
        let link = format!(
            "<{}>; rel=\"successor-version\", <{}>; rel=\"deprecation\"; \
             type=\"application/json\"",
            self.successor, self.documented_in
        );
        [
            ("Deprecation", DEPRECATION_HEADER.to_string()),
            ("Link", link),
        ]
    }

    /// `response` with [`Self::headers`].
    pub(crate) fn apply(&self, response: Response) -> Response {
        self.headers()
            .iter()
            .fold(response, |response, (name, value)| {
                response.with_header(name, value)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_split_into_form_and_endpoint() {
        let parse = |p| ApiPath::parse(p).map(|a| (a.form, a.endpoint));
        assert_eq!(
            parse("/api/v1/admin/databases"),
            Some((PathForm::V1, "admin/databases"))
        );
        assert_eq!(parse("/api/ui/login"), Some((PathForm::Ui, "login")));
        assert_eq!(
            parse("/api/databases"),
            Some((PathForm::Legacy, "databases"))
        );
        assert_eq!(parse("/openapi.json"), None);
        assert_eq!(parse("/mcp"), None);
        assert_eq!(parse("/db/x/api/v1/info"), None);
    }

    #[test]
    fn every_class_has_its_prefix_and_aliases_their_successor() {
        let get = Method::Get;
        let put = Method::Put;
        assert_eq!(class_of(&get, "info"), Some(ApiClass::Public));
        assert_eq!(class_of(&Method::Post, "login"), Some(ApiClass::Ui));
        assert_eq!(class_of(&get, "admin/mcp/builtin"), Some(ApiClass::Ui));
        assert_eq!(class_of(&get, "admin/mcp/profile"), Some(ApiClass::Public));
        assert_eq!(
            class_of(&get, "admin/databases/a/settings"),
            Some(ApiClass::Ui)
        );
        assert_eq!(
            class_of(&put, "admin/databases/a/settings"),
            Some(ApiClass::Public)
        );
        assert_eq!(
            class_of(&get, "admin/databases/a/backups"),
            Some(ApiClass::Public)
        );
        assert_eq!(class_of(&get, "no-such"), None);
        assert_eq!(class_of(&get, ""), None);
        let deprecation = |m: &Method, p| ApiPath::parse(p).and_then(|a| a.deprecation(m));
        let successor = |m: &Method, p| deprecation(m, p).map(|d| d.successor);
        assert_eq!(
            successor(&get, "/api/admin/databases").as_deref(),
            Some("/api/v1/admin/databases")
        );
        assert_eq!(
            successor(&Method::Post, "/api/login").as_deref(),
            Some("/api/ui/login")
        );
        assert_eq!(
            deprecation(&get, "/api/admin/databases/a/settings").map(|d| d.documented_in),
            Some(UI_SPEC)
        );
        assert_eq!(
            deprecation(&put, "/api/admin/databases/a/settings").map(|d| d.documented_in),
            Some(PUBLIC_SPEC)
        );
        assert_eq!(successor(&get, "/api/info"), None, "the discovery endpoint");
        assert_eq!(successor(&get, "/api/v1/admin/databases"), None);
        assert_eq!(successor(&get, "/api/no-such"), None);
        let misplaced = |m: &Method, p| ApiPath::parse(p).and_then(|a| a.misplaced(m));
        assert_eq!(
            misplaced(&Method::Post, "/api/v1/login").as_deref(),
            Some("/api/ui/login")
        );
        assert_eq!(
            misplaced(&get, "/api/ui/admin/databases").as_deref(),
            Some("/api/v1/admin/databases")
        );
        assert_eq!(
            misplaced(&put, "/api/ui/admin/databases/a/settings").as_deref(),
            Some("/api/v1/admin/databases/a/settings")
        );
        assert_eq!(misplaced(&get, "/api/ui/admin/databases/a/settings"), None);
        assert_eq!(misplaced(&get, "/api/v1/info"), None);
    }

    #[test]
    fn every_form_normalises_to_the_unversioned_path() {
        let get = Method::Get;
        assert_eq!(canonical(&get, "/api/v1/info"), "/api/info");
        assert_eq!(canonical(&get, "/api/info"), "/api/info");
        assert_eq!(
            canonical(&Method::Post, "/api/v1/admin/import"),
            "/api/admin/import"
        );
        assert_eq!(canonical(&Method::Post, "/api/ui/login"), "/api/login");
        // Misplaced: unchanged (it matches no route).
        assert_eq!(canonical(&Method::Post, "/api/v1/login"), "/api/v1/login");
        assert_eq!(
            canonical(&get, "/api/ui/admin/databases"),
            "/api/ui/admin/databases"
        );
        // Unclassified: the unversioned unknown endpoint.
        assert_eq!(canonical(&get, "/api/v1/nothing"), "/api/nothing");
        assert_eq!(canonical(&get, "/db/a/api/v1/info"), "/db/a/api/v1/info");
        assert_eq!(
            path_of(&get, "admin/databases/a/settings"),
            "/api/ui/admin/databases/a/settings"
        );
        assert_eq!(
            path_of(&Method::Put, "admin/databases/a/settings"),
            "/api/v1/admin/databases/a/settings"
        );
        assert_eq!(
            path_of(&get, "admin/databases/a/export?models=false"),
            "/api/v1/admin/databases/a/export?models=false"
        );
    }

    #[test]
    fn an_alias_answer_names_its_successor_and_the_file_that_deprecates_it() {
        let deprecated = ApiPath::parse("/api/admin/databases")
            .and_then(|a| a.deprecation(&Method::Get))
            .unwrap();
        let [(d, date), (l, link)] = deprecated.headers();
        assert_eq!((d, date.as_str()), ("Deprecation", "@1796083200"));
        assert_eq!(l, "Link");
        assert_eq!(
            link,
            "</api/v1/admin/databases>; rel=\"successor-version\", </openapi.json>; \
             rel=\"deprecation\"; type=\"application/json\""
        );
    }
}
