//! The per-database HTTP API of graphersal-serve 0.11 over a router (DB-V1): the versioned
//! `/db/<name>/api/v1/...` and `/db/<name>/api/ui/...` paths go through the mount like the
//! deprecated `/db/<name>/api/...` ones (whose answers carry the engine's `Deprecation` and a
//! `Link` under the mount), under the same access layer; the three descriptions of a database
//! are answered by the router at every path the engine answers them at; the root info and
//! "my databases" name them; the router's per-database path checks match the engine's paths.

use serde_json::json;

use super::*;
use crate::openapi::{DatabaseFile, ENGINE_DEPRECATION_HEADER};

/// `POST path {"query": query}` as `who`.
fn gql(fx: &Fixture, who: Who<'_>, path: &str, query: &str) -> Response {
    post(fx, who, path, json!({ "query": query }))
}

/// The person count of `db` through `POST /db/<db>/api/v1/gql` as the operator.
fn gql_person_count(fx: &Fixture, db: &str) -> i64 {
    let answer = gql(
        fx,
        Who::Bearer(OPERATOR),
        &format!("/db/{db}/api/v1/gql"),
        "MATCH (p:person) RETURN count(p) AS n",
    );
    assert_eq!(answer.status(), 200, "{}", json_of(&answer));
    let body = json_of(&answer);
    body["results"][0]["n"]
        .as_i64()
        .unwrap_or_else(|| panic!("no count: {body}"))
}

#[test]
fn versioned_database_paths_go_through_the_mount_and_legacy_ones_say_they_are_deprecated() {
    let fx = fixture("dbv1-paths");
    let bob = Who::Bearer(&fx.bob);
    // POST /api/v1/gql: the engine's new endpoint, below the mount.
    let answer = gql(
        &fx,
        bob,
        "/db/w/api/v1/gql",
        "MATCH (p:person) RETURN p.name AS name",
    );
    assert_eq!(answer.status(), 200, "{}", json_of(&answer));
    assert!(header(&answer, "Deprecation").is_none());
    let body = json_of(&answer);
    assert_eq!(body["ok"], true, "{body}");
    assert_eq!(body["results"].as_array().unwrap().len(), 4, "{body}");
    // The same under the deprecated path: the engine's headers, its links under the mount.
    let legacy = gql(
        &fx,
        bob,
        "/db/w/api/gql",
        "MATCH (p:person) RETURN p.name AS name",
    );
    assert_eq!(legacy.status(), 200);
    assert_eq!(json_of(&legacy)["results"], body["results"]);
    assert_eq!(
        header(&legacy, "Deprecation"),
        Some(ENGINE_DEPRECATION_HEADER),
        "the router's copy of the engine's header is the engine's"
    );
    assert_eq!(
        header(&legacy, "Link"),
        Some(
            "</db/w/api/v1/gql>; rel=\"successor-version\", </db/w/openapi.json>; \
             rel=\"deprecation\"; type=\"application/json\""
        )
    );
    // The other public form, the UI form, and the deprecated execute.
    let execute = post(
        &fx,
        bob,
        "/db/w/api/v1/execute",
        json!({"script": "g.v().count()"}),
    );
    assert_eq!(execute.status(), 200, "{}", json_of(&execute));
    assert!(header(&execute, "Deprecation").is_none());
    let meta = get(&fx, bob, "/db/w/api/ui/meta-graph");
    assert_eq!(meta.status(), 200, "{}", json_of(&meta));
    assert!(header(&meta, "Deprecation").is_none());
    let old_meta = get(&fx, bob, "/db/w/api/meta-graph");
    assert_eq!(old_meta.status(), 200);
    assert!(
        header(&old_meta, "Link").is_some_and(|l| l.starts_with("</db/w/api/ui/meta-graph>")),
        "{:?}",
        header(&old_meta, "Link")
    );
    // A misplaced path is the engine's 404 naming the right one.
    let misplaced = get(&fx, bob, "/db/w/api/ui/graph");
    assert_eq!(misplaced.status(), 404);
    // The per-database info under v1 carries the server's additions and names the files
    // under the mount, each answered.
    let info = json_of(&get(&fx, bob, "/db/w/api/v1/info"));
    assert_eq!(info["database"], "w");
    assert_eq!(info["home"], "/");
    for file in DatabaseFile::ALL {
        let path = info["openapiFiles"][file.as_str()].as_str().unwrap();
        assert_eq!(path, file.path_of("w"), "{info}");
        assert_eq!(get(&fx, bob, path).status(), 200, "{path}");
    }
    assert_eq!(info["apiPaths"]["v1"], "/db/w/api/v1", "{info}");
    // The access layer is the same on the versioned paths.
    let query = "MATCH (p:person) RETURN p.name AS name";
    assert_unauthorized(
        &gql(&fx, Who::Anonymous, "/db/w/api/v1/gql", query),
        "anonymous",
    );
    assert_eq!(
        gql(&fx, Who::Bearer(&fx.carol), "/db/w/api/v1/gql", query).status(),
        404
    );
    assert_eq!(gql(&fx, bob, "/db/h/api/v1/gql", query).status(), 404);
    // A write grant writes through v1; a read grant (directly or through an alias) cannot.
    let before = gql_person_count(&fx, "w");
    let insert = "INSERT (:person {name: 'zed'})";
    let written = gql(&fx, bob, "/db/w/api/v1/gql", insert);
    assert_eq!(written.status(), 200, "{}", json_of(&written));
    assert_eq!(json_of(&written)["ok"], true);
    assert_eq!(gql_person_count(&fx, "w"), before + 1);
    let before = gql_person_count(&fx, "r");
    for path in ["/db/r/api/v1/gql", "/db/cur/api/v1/gql", "/db/r/api/gql"] {
        let refused = gql(&fx, bob, path, insert);
        assert!(
            refused.status() != 200 || json_of(&refused)["ok"] == false,
            "{path}: {}",
            json_of(&refused)
        );
    }
    for path in ["/db/r/api/v1/execute", "/db/cur/api/v1/execute"] {
        let refused = post(&fx, bob, path, json!({ "script": WRITE }));
        assert!(
            refused.status() != 200 || json_of(&refused)["ok"] == false,
            "{path}: {}",
            json_of(&refused)
        );
    }
    let refused = post(
        &fx,
        bob,
        "/db/r/api/v1/schema/set",
        json!({"schema": {"vertices": {}}}),
    );
    assert_eq!(refused.status(), 409, "{}", json_of(&refused));
    assert_eq!(gql_person_count(&fx, "r"), before);
    // Reads through the alias under v1 work.
    assert_eq!(gql(&fx, bob, "/db/cur/api/v1/gql", query).status(), 200);
}

#[test]
fn the_three_database_descriptions_are_answered_at_every_engine_path() {
    let fx = fixture("dbv1-descriptions");
    let bob = Who::Bearer(&fx.bob);
    for (rest, file) in crate::openapi::DATABASE_SPEC_PATHS {
        let path = format!("/db/w/{rest}");
        let answer = get(&fx, bob, &path);
        assert_eq!(answer.status(), 200, "{path}");
        let spec = json_of(&answer);
        crate::openapi::tests::check_structure(&spec, &path);
        assert_eq!(spec["info"]["x-graphersal-database-file"], file.as_str());
        assert_eq!(spec["servers"][0]["url"], format!("http://{HOST}/db/w"));
        assert_eq!(
            spec["info"]["x-experimental"].as_bool().unwrap_or(false),
            file == DatabaseFile::Ui,
            "{path}: only the UI file is EXPERIMENTAL"
        );
        // Only the deprecated path says so, as the engine does.
        if rest == "api/openapi.json" {
            assert_eq!(
                header(&answer, "Deprecation"),
                Some(ENGINE_DEPRECATION_HEADER)
            );
            assert_eq!(
                header(&answer, "Link"),
                Some(
                    "</db/w/api/v1/openapi.json>; rel=\"successor-version\", \
                     </db/w/openapi.json>; rel=\"deprecation\"; type=\"application/json\""
                )
            );
        } else {
            assert!(header(&answer, "Deprecation").is_none(), "{path}");
        }
        // The access layer as on every database route.
        assert_unauthorized(&get(&fx, Who::Anonymous, &path), "anonymous");
        assert_eq!(get(&fx, Who::Bearer(&fx.carol), &path).status(), 404);
        assert_eq!(
            send(&fx, bob, Method::Post, &path, None, &[]).status(),
            405,
            "{path}"
        );
    }
    // The admin file carries the management routes, marked for the access layer.
    let admin = json_of(&get(&fx, bob, "/db/r/openapi-admin.json"));
    assert_eq!(
        admin["paths"]["/api/v1/schema/set"]["post"]["x-graphersal-access"],
        "write"
    );
    assert_eq!(
        admin["paths"]["/api/schema/set"]["post"]["x-graphersal-access"],
        "write"
    );
    // An alias's name stays in the URL.
    let ui = json_of(&get(&fx, bob, "/db/cur/api/ui/openapi.json"));
    assert_eq!(ui["servers"][0]["url"], format!("http://{HOST}/db/cur"));
    assert_eq!(ui["info"]["x-graphersal-database"], "cur");
    // Answered also while the database is not loaded.
    unload_as_admin(&fx, "w");
    for file in DatabaseFile::ALL {
        assert_eq!(get(&fx, bob, &file.path_of("w")).status(), 200, "{file:?}");
    }
    load_as_admin(&fx, "w");
    // The root info names the three path templates, "my databases" each database's files.
    for who in [Who::Anonymous, bob, Who::Bearer(OPERATOR)] {
        let info = json_of(&get(&fx, who, "/api/v1/info"));
        assert_eq!(
            info["database_openapi_files"],
            json!({
                "data": "/db/{name}/openapi.json",
                "admin": "/db/{name}/openapi-admin.json",
                "ui": "/db/{name}/openapi-ui.json",
            })
        );
    }
    let mine = json_of(&get(&fx, bob, "/api/v1/databases"));
    let rows = mine["databases"].as_array().unwrap();
    assert!(!rows.is_empty());
    for row in rows {
        let name = row["name"].as_str().unwrap();
        for file in DatabaseFile::ALL {
            let path = row["openapi_files"][file.as_str()].as_str().unwrap();
            assert_eq!(path, file.path_of(name));
            assert_eq!(get(&fx, bob, path).status(), 200, "{path}");
        }
    }
}

/// The router's per-database path checks name the engine's paths: the job definition whose
/// backup path it checks, and the descriptions it answers itself.
#[test]
fn the_routers_database_paths_are_the_engines() {
    let mut defines = BTreeSet::new();
    let mut descriptions = BTreeSet::new();
    for file in DatabaseFile::ALL {
        let engine = crate::openapi::engine_spec_of(file).unwrap();
        for path in engine["paths"].as_object().unwrap().keys() {
            if path.ends_with("/jobs/define") {
                defines.insert(path.trim_start_matches('/').to_string());
            }
            if path.ends_with(".json") {
                descriptions.insert((path.trim_start_matches('/').to_string(), file.as_str()));
            }
        }
    }
    let checked: BTreeSet<String> = super::super::JOBS_DEFINE
        .iter()
        .map(|p| p.to_string())
        .collect();
    assert_eq!(defines, checked);
    let answered: BTreeSet<(String, &str)> = crate::openapi::DATABASE_SPEC_PATHS
        .iter()
        .map(|(p, f)| (p.to_string(), f.as_str()))
        .collect();
    assert_eq!(descriptions, answered);
}
