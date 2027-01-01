//! Exercise the real HTTP middleware, REST handlers and encrypted store together.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderMap, Request, request::Builder},
};
use locus::{api, store::Store};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;
use tower::ServiceExt;

const OWNER: &str = "lc_owner_test-only";
const HOST: &str = "vault.example:8443";
const ORIGIN: &str = "https://vault.example:8443";
const SESSION: &str = "/api/v1/session";
const DIMENSIONS: &str = "/api/v1/dimensions";
const PARAMETERS: &str = "/api/v1/parameters";
const TARGET: &str = "/api/v1/parameter?dimension=travel%2Fplans&key=destination";
const HISTORY: &str = "/api/v1/history?dimension=travel%2Fplans&key=destination";

fn app() -> Router {
    let db = Store::open(Path::new(":memory:"), &[34; 32]).unwrap();
    api::router(db, Sha256::digest(OWNER).into(), ORIGIN.into())
}

fn request(method: &str, path: &str) -> Builder {
    Request::builder()
        .method(method)
        .uri(path)
        .header("host", HOST)
        .header("content-type", "application/json")
}

fn dashboard(method: &str, path: &str) -> Builder {
    request(method, path)
        .header("origin", ORIGIN)
        .header("x-locus-client", "dashboard")
}

async fn check(app: &Router, req: Builder, json: Value, expected: u16) -> (HeaderMap, Value) {
    let body = if json.is_null() {
        Body::empty()
    } else {
        Body::from(json.to_string())
    };
    let req = req.body(body).unwrap();
    let route = format!("{} {}", req.method(), req.uri().path());
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), expected, "{route}");
    let (parts, body) = res.into_parts();
    assert_eq!(parts.headers["cache-control"], "no-store");
    let bytes = to_bytes(body, 1 << 20).await.unwrap();
    let data = if bytes.is_empty() {
        Value::Null
    } else {
        assert!(
            parts.headers["content-type"]
                .to_str()
                .unwrap()
                .starts_with("application/json")
        );
        serde_json::from_slice(&bytes).unwrap()
    };
    (parts.headers, data)
}

async fn api_call(
    app: &Router,
    token: &str,
    method: &str,
    path: &str,
    body: Value,
    status: u16,
) -> Value {
    let req = request(method, path).header("authorization", format!("Bearer {token}"));
    check(app, req, body, status).await.1
}

async fn read(app: &Router, token: &str, path: &str, status: u16) -> Value {
    api_call(app, token, "GET", path, Value::Null, status).await
}

async fn create(app: &Router, path: &str, body: Value) -> Value {
    let status = if path == DIMENSIONS { 204 } else { 200 };
    api_call(app, OWNER, "POST", path, body, status).await
}

async fn plan(app: &Router) -> Value {
    create(app, DIMENSIONS, json!({"path":"travel/plans"})).await;
    create(app, PARAMETERS, plan_input()).await
}

fn plan_input() -> Value {
    json!({"dimension":"travel/plans","key":"destination","sensitivity":"normal",
        "provenance":"Trip organizer","value":{"city":"Fictional City","days":[1,2],"booked":false}})
}

#[tokio::test]
async fn public_discovery_is_static_and_host_bound() {
    let app = app();
    let path = "/.well-known/pcp.json";
    let metadata = "/.well-known/oauth-protected-resource/mcp";
    for req in [
        Request::builder().uri(path).header("host", "other.example"),
        request("GET", path).header("host", HOST),
        Request::builder().uri(path),
    ] {
        check(&app, req, Value::Null, 421).await;
    }
    let (headers, doc) = check(&app, request("GET", path), Value::Null, 200).await;
    assert_eq!(headers["x-frame-options"], "DENY");
    assert_eq!(headers["x-content-type-options"], "nosniff");
    assert!(
        headers["strict-transport-security"]
            .to_str()
            .unwrap()
            .contains("max-age=")
    );
    assert_eq!(doc["mcp_endpoint"], format!("{ORIGIN}/mcp"));
    assert_eq!(doc["resource_metadata"], format!("{ORIGIN}{metadata}"));
    assert_eq!(doc["encryption"]["key_custody"], "host");
    assert_eq!(doc["export"], false);
    for field in [
        "pcp_version",
        "conformance",
        "profile_extensions",
        "connections",
    ] {
        assert!(doc.get(field).is_none());
    }
    let (_, resource) = check(&app, request("GET", metadata), Value::Null, 200).await;
    assert_eq!(resource["resource"], doc["mcp_endpoint"]);
    assert_eq!(resource["pcp_context"], format!("{ORIGIN}{path}"));
    plan(&app).await;
    create(&app, "/api/v1/agents", json!({"name":"Trip assistant"})).await;
    for (route, before) in [(path, doc), (metadata, resource)] {
        assert_eq!(
            check(&app, request("GET", route), Value::Null, 200).await.1,
            before
        );
    }
    check(
        &app,
        request("GET", "/.well-known/unknown"),
        Value::Null,
        404,
    )
    .await;
}

#[tokio::test]
async fn browser_sessions_require_same_origin_and_csrf_header_for_changes() {
    let app = app();
    let login = json!({"token":OWNER});
    check(&app, request("POST", SESSION), login.clone(), 403).await;
    let (headers, _) = check(
        &app,
        dashboard("POST", SESSION),
        json!({"token":"wrong"}),
        401,
    )
    .await;
    assert!(headers.get("set-cookie").is_none());
    let (headers, _) = check(&app, dashboard("POST", SESSION), login, 204).await;
    let cookie = headers["set-cookie"].to_str().unwrap();
    assert!(cookie.starts_with("__Host-locus=") && !cookie.contains(OWNER));
    assert!(!cookie.contains("Domain="));
    for attr in [
        "Path=/",
        "Secure",
        "HttpOnly",
        "SameSite=Strict",
        "Max-Age=28800",
    ] {
        assert!(cookie.split("; ").any(|a| a == attr));
    }
    let cookie = cookie.split(';').next().unwrap();
    let mutating = || request("POST", DIMENSIONS).header("cookie", cookie);
    let path = json!({"path":"private"});
    for req in [
        mutating().header("origin", ORIGIN),
        mutating().header("x-locus-client", "dashboard"),
        mutating()
            .header("origin", "https://other.example")
            .header("x-locus-client", "dashboard"),
        mutating()
            .header("origin", ORIGIN)
            .header("origin", ORIGIN)
            .header("x-locus-client", "dashboard"),
    ] {
        check(&app, req, path.clone(), 403).await;
    }
    let list = || request("GET", DIMENSIONS).header("cookie", cookie);
    assert_eq!(check(&app, list(), Value::Null, 200).await.1, json!([]));
    check(
        &app,
        dashboard("POST", DIMENSIONS).header("cookie", cookie),
        path,
        204,
    )
    .await;
    assert_eq!(
        check(&app, list(), Value::Null, 200).await.1,
        json!(["private"])
    );
    // A failed bearer check must never fall back to a privileged cookie.
    check(
        &app,
        list().header("authorization", "Bearer wrong"),
        Value::Null,
        401,
    )
    .await;
    check(
        &app,
        dashboard("POST", "/mcp").header("cookie", cookie),
        json!({}),
        401,
    )
    .await;
    check(
        &app,
        request("DELETE", SESSION).header("cookie", cookie),
        Value::Null,
        403,
    )
    .await;
    let (headers, _) = check(
        &app,
        dashboard("DELETE", SESSION).header("cookie", cookie),
        Value::Null,
        204,
    )
    .await;
    assert!(
        headers["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    check(&app, list(), Value::Null, 401).await;
}

#[tokio::test]
async fn reject_ambiguous_credentials_and_untrusted_input() {
    let app = app();
    let auth = format!("Bearer {OWNER}");
    for req in [
        request("GET", PARAMETERS),
        request("GET", &format!("{PARAMETERS}?access_token={OWNER}")),
        request("GET", PARAMETERS)
            .header("authorization", &auth)
            .header("authorization", &auth),
        request("GET", PARAMETERS).header("authorization", "Basic anything"),
    ] {
        let (headers, error) = check(&app, req, Value::Null, 401).await;
        assert!(
            headers["www-authenticate"]
                .to_str()
                .unwrap()
                .starts_with("Bearer ")
        );
        assert!(!error.to_string().contains(OWNER));
    }
    let plain = Request::builder()
        .method("POST")
        .uri(DIMENSIONS)
        .header("host", HOST)
        .header("authorization", &auth)
        .header("content-type", "text/plain");
    check(&app, plain, json!({"path":"invalid"}), 415).await;
    let req = request("POST", DIMENSIONS)
        .header("authorization", &auth)
        .body(Body::from(vec![b'x'; 128 * 1024 + 1]))
        .unwrap();
    assert_eq!(app.clone().oneshot(req).await.unwrap().status(), 413);
    api_call(
        &app,
        OWNER,
        "POST",
        DIMENSIONS,
        json!({"path":"travel/../home"}),
        400,
    )
    .await;
    assert_eq!(read(&app, OWNER, DIMENSIONS, 200).await, json!([]));
}

#[tokio::test]
async fn authorized_reads_filter_discovery_and_audit_contains_only_opaque_references() {
    let app = app();
    let visible = plan(&app).await;
    let mut extra = plan_input();
    extra["key"] = json!("companion");
    let hidden = create(&app, PARAMETERS, extra).await;
    create(&app, DIMENSIONS, json!({"path":"travel/private"})).await;
    let first = create(&app, "/api/v1/agents", json!({"name":"Trip assistant"})).await;
    let second = create(&app, "/api/v1/agents", json!({"name":"Other assistant"})).await;
    let a = first["token"].as_str().unwrap();
    let b = second["token"].as_str().unwrap();
    let actor = &first["agent"]["id"];
    let grant = create(
        &app,
        "/api/v1/grants",
        json!({
            "agent_id":actor, "dimension":"travel/plans","key":"destination",
            "expires_at":"2099-01-01T00:00:00Z"
        }),
    )
    .await;
    assert_eq!(
        read(&app, a, DIMENSIONS, 200).await,
        json!(["travel", "travel/plans"])
    );
    assert_eq!(
        read(&app, a, "/api/v1/parameters?dimension=travel", 200).await,
        json!([visible])
    );
    assert_eq!(read(&app, a, TARGET, 200).await, visible);
    assert_eq!(read(&app, b, PARAMETERS, 200).await, json!([]));
    assert_eq!(read(&app, b, DIMENSIONS, 200).await, json!([]));
    let denied = read(&app, b, TARGET, 404).await;
    for key in ["companion", "made-up"] {
        assert_eq!(
            read(&app, a, &TARGET.replace("destination", key), 404).await,
            denied
        );
    }
    let revoke = format!("/api/v1/grants/{}", grant["id"].as_str().unwrap());
    for (method, route) in [
        ("GET", HISTORY),
        ("GET", "/api/v1/events"),
        ("GET", "/api/v1/agents"),
        ("POST", "/api/v1/grants"),
        ("DELETE", &revoke),
        ("PUT", TARGET),
        ("DELETE", TARGET),
        ("POST", PARAMETERS),
    ] {
        api_call(&app, a, method, route, json!({}), 403).await;
    }
    assert_eq!(read(&app, a, TARGET, 200).await, visible);
    api_call(&app, OWNER, "DELETE", &revoke, Value::Null, 204).await;
    assert_eq!(read(&app, a, TARGET, 404).await, denied);
    assert_eq!(read(&app, a, DIMENSIONS, 200).await, json!([]));
    let logs = read(&app, OWNER, "/api/v1/events", 200).await;
    let entries = logs.as_array().unwrap();
    assert!(entries.iter().any(|e| e["actor"] == *actor
        && e["action"] == "parameter.read"
        && e["outcome"] == "ok"
        && e["object_ids"] == json!([visible["id"]])));
    assert!(entries.iter().any(|e| e["actor"] == *actor
        && e["action"] == "parameter.update"
        && e["outcome"] == "denied"
        && e["object_ids"] == json!([])));
    assert!(
        entries
            .iter()
            .filter(|e| e["actor"] == *actor)
            .all(|e| !e["object_ids"].as_array().unwrap().contains(&hidden["id"]))
    );
    let text = logs.to_string();
    for marker in [
        OWNER,
        a,
        b,
        "travel",
        "destination",
        "Trip assistant",
        "Fictional City",
        "Trip organizer",
        "companion",
        "made-up",
    ] {
        assert!(!text.contains(marker));
    }
}

#[tokio::test]
async fn obsolete_versions_and_replaced_ids_cannot_overwrite_or_delete() {
    let app = app();
    let initial = plan(&app).await;
    let old = initial["id"].as_str().unwrap();
    let change =
        json!({"id":old,"version":1,"value":null,"sensitivity":"sensitive","provenance":"Revised"});
    let latest = api_call(&app, OWNER, "PUT", TARGET, change.clone(), 200).await;
    assert_eq!(latest["version"], 2);
    assert_eq!(latest["value"], Value::Null);
    let stale_delete = format!("{TARGET}&version=1&id={old}");
    api_call(&app, OWNER, "PUT", TARGET, change.clone(), 409).await;
    api_call(&app, OWNER, "DELETE", &stale_delete, Value::Null, 409).await;
    assert_eq!(
        read(&app, OWNER, HISTORY, 200).await,
        json!([latest, initial])
    );
    api_call(
        &app,
        OWNER,
        "DELETE",
        &format!("{TARGET}&version=2&id={old}"),
        Value::Null,
        204,
    )
    .await;
    read(&app, OWNER, HISTORY, 404).await;

    // The version is 1 again, so only the supplied identity can catch this.
    let current = create(&app, PARAMETERS, plan_input()).await;
    assert_ne!(current["id"], old);
    let agent = create(&app, "/api/v1/agents", json!({"name":"Travel planner"})).await;
    let mut grant = json!({"agent_id":agent["agent"]["id"],"dimension":"travel/plans","key":"destination","parameter_id":old});
    api_call(&app, OWNER, "POST", "/api/v1/grants", grant.clone(), 409).await;
    grant["parameter_id"] = current["id"].clone();
    create(&app, "/api/v1/grants", grant).await;
    api_call(&app, OWNER, "PUT", TARGET, change, 409).await;
    api_call(&app, OWNER, "DELETE", &stale_delete, Value::Null, 409).await;
    assert_eq!(read(&app, OWNER, HISTORY, 200).await, json!([current]));
}
