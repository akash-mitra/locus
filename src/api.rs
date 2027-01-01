//! The one network boundary for REST, browser sessions, and stateless MCP.
mod rest;

use crate::{mcp, model::*, store::Store};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, Method, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, get, post},
};
use rand::{RngCore, rngs::OsRng};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

const SESSION_SECONDS: u64 = 8 * 60 * 60;
const COOKIE: &str = "__Host-locus";

#[derive(Clone)]
struct App {
    origin: String,
    inner: Arc<Mutex<Backend>>,
}

struct Backend {
    store: Store,
    owner: [u8; 32],
    sessions: HashMap<[u8; 32], Instant>,
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = match self {
            Self::Invalid(_) => StatusCode::BAD_REQUEST,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::Storage(_) | Self::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(json!({"error":self.to_string()}))).into_response()
    }
}

fn digest(value: &str) -> [u8; 32] {
    Sha256::digest(value.as_bytes()).into()
}

fn session(headers: &HeaderMap) -> Option<[u8; 32]> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .map(|(_, token)| digest(token))
}

impl Backend {
    fn authenticate(&mut self, headers: &HeaderMap, mcp: bool, method: &Method) -> Result<Actor> {
        if headers.contains_key(header::AUTHORIZATION) {
            let (kind, token) = headers[header::AUTHORIZATION]
                .to_str()
                .ok()
                .and_then(|v| v.split_once(' '))
                .ok_or(Error::Unauthorized)?;
            if !kind.eq_ignore_ascii_case("bearer")
                || headers.get_all(header::AUTHORIZATION).iter().count() != 1
            {
                return Err(Error::Unauthorized);
            }
            if !mcp && bool::from(self.owner.ct_eq(&digest(token))) {
                return Ok(Actor::Owner);
            }
            return self.store.authenticate(token);
        }
        if !mcp
            && let Some(id) = session(headers)
            && self
                .sessions
                .get(&id)
                .is_some_and(|expires| *expires > Instant::now())
        {
            if method != Method::GET && !browser_request(headers) {
                return Err(Error::Forbidden);
            }
            return Ok(Actor::Owner);
        }
        Err(Error::Unauthorized)
    }

    fn login(&mut self, headers: &HeaderMap, bytes: &[u8]) -> Result<Response> {
        #[derive(serde::Deserialize)]
        struct Login {
            token: String,
        }
        if !browser_request(headers) {
            return Err(Error::Forbidden);
        }
        let login: Login = serde_json::from_slice(bytes).map_err(|_| Error::Unauthorized)?;
        if !bool::from(self.owner.ct_eq(&digest(&login.token))) {
            self.store
                .audit(&Actor::Anonymous, "management", "login", "denied", &[], 0)?;
            return Err(Error::Unauthorized);
        }
        let now = Instant::now();
        self.sessions.retain(|_, expires| *expires > now);
        if self.sessions.len() >= 32
            && let Some(id) = self
                .sessions
                .iter()
                .min_by_key(|(_, v)| *v)
                .map(|(k, _)| *k)
        {
            self.sessions.remove(&id);
        }
        let mut bytes = [0; 32];
        OsRng.fill_bytes(&mut bytes);
        let token = hex::encode(bytes);
        self.store
            .audit(&Actor::Owner, "management", "login", "ok", &[], 0)?;
        self.sessions
            .insert(digest(&token), now + Duration::from_secs(SESSION_SECONDS));
        Ok(set_session(&token, SESSION_SECONDS))
    }
}

fn browser_request(headers: &HeaderMap) -> bool {
    // Origin has already been checked for an exact match. The custom header
    // forces cross-site scripts through preflight, which is never allowed.
    headers.contains_key(header::ORIGIN)
        && headers
            .get("x-locus-client")
            .is_some_and(|v| v == "dashboard")
}

fn set_session(token: &str, seconds: u64) -> Response {
    let cookie =
        format!("{COOKIE}={token}; Path=/; HttpOnly; Secure; SameSite=Strict; Max-Age={seconds}");
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response()
}

async fn dispatch(
    State(app): State<App>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    bytes: Bytes,
) -> Result<Response> {
    let is_mcp = uri.path() == "/mcp";
    let is_login = uri.path() == "/api/v1/session";
    if matches!(method, Method::POST | Method::PUT)
        && !headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| {
                s.split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            })
    {
        return Ok((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(json!({"error":"Expected application/json"})),
        )
            .into_response());
    }
    // SQLite is synchronous. Serialize token checks, permission decisions,
    // the actual read/write and its audit on the same blocking worker.
    tokio::task::spawn_blocking(move || {
        let mut db = app.inner.lock().map_err(|_| Error::Internal)?;
        if is_login && method == Method::POST {
            return db.login(&headers, &bytes);
        }
        let actor = match db.authenticate(&headers, is_mcp, &method) {
            Err(Error::Unauthorized) => {
                let challenge = if is_mcp {
                    let invalid = if headers.contains_key(header::AUTHORIZATION) {
                        r#", error="invalid_token""#
                    } else {
                        ""
                    };
                    format!(
                        r#"Bearer resource_metadata="{}/.well-known/oauth-protected-resource/mcp", scope="memory:read"{}"#,
                        app.origin, invalid
                    )
                } else {
                    r#"Bearer realm="locus""#.to_string()
                };
                return Ok((
                    StatusCode::UNAUTHORIZED,
                    [(header::WWW_AUTHENTICATE, challenge)],
                    Json(json!({"error":"Authentication required"})),
                ).into_response());
            }
            other => other?,
        };
        if is_mcp {
            return mcp::handle(&mut db.store, &actor, &headers, &bytes);
        }
        if is_login && method == Method::DELETE && actor == Actor::Owner {
            if let Some(id) = session(&headers) {
                db.sessions.remove(&id);
            }
            db.store.audit(&actor, "management", "logout", "ok", &[], 0)?;
            return Ok(set_session("", 0));
        }
        let mut response = db.store.audited(|store| rest::execute(store, &actor, &method, &uri, &bytes))?;
        // A reload must not reset the countdown for an existing browser session.
        if !headers.contains_key(header::AUTHORIZATION)
            && let Some(id) = session(&headers)
            && let Some(until) = db.sessions.get(&id)
        {
            let ttl = until.saturating_duration_since(Instant::now()).as_secs();
            response.headers_mut().insert("x-locus-session-ttl", ttl.into());
        }
        Ok(response)
    })
    .await
    .map_err(|_| Error::Internal)?
}

async fn perimeter(State(app): State<App>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .or_else(|| req.uri().authority().map(|a| a.as_str()));
    let allowed = app.origin.split_once("://").map(|(_, host)| host);
    let mut response = if host != allowed || headers.get_all(header::HOST).iter().count() > 1 {
        (
            StatusCode::MISDIRECTED_REQUEST,
            Json(json!({"error":"Unexpected host"})),
        )
            .into_response()
    } else if headers
        .get_all(header::ORIGIN)
        .iter()
        .any(|h| h.as_bytes() != app.origin.as_bytes())
        || headers.get_all(header::ORIGIN).iter().count() > 1
    {
        (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"Unexpected origin"})),
        )
            .into_response()
    } else {
        next.run(req).await
    };
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(header::X_FRAME_OPTIONS, "DENY".parse().unwrap());
    headers.insert(
        header::STRICT_TRANSPORT_SECURITY,
        "max-age=31536000".parse().unwrap(),
    );
    headers.insert(header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'; object-src 'none'; script-src 'self'; style-src 'self'".parse().unwrap());
    response
}

// PCP §2.6 prohibits claiming a version when implementing only a subset.
// Static discovery hints are independent of the contents of this store.
async fn discovery(State(app): State<App>) -> Json<serde_json::Value> {
    Json(json!({
        "kind":"personal", "controller_type":"human", "profile":"none",
        "mcp_endpoint":format!("{}/mcp",app.origin),
        "resource_metadata":format!("{}/.well-known/oauth-protected-resource/mcp",app.origin),
        "export":false, "encryption":{"key_custody":"host","readable_by":["principals","host"]},
        "locus":{"target":"0.4-rc1","subset":"read-only","authorization":"pre-issued bearer"}
    }))
}

async fn metadata(State(app): State<App>) -> Json<serde_json::Value> {
    Json(json!({
        "resource":format!("{}/mcp",app.origin),"scopes_supported":["memory:read"],
        "bearer_methods_supported":["header"],"pcp_context":format!("{}/.well-known/pcp.json",app.origin)
    }))
}

pub fn router(store: Store, owner: [u8; 32], origin: String) -> Router {
    let app = App {
        origin,
        inner: Arc::new(Mutex::new(Backend {
            store,
            owner,
            sessions: HashMap::new(),
        })),
    };
    let mut router = Router::new()
        .route("/.well-known/pcp.json", get(discovery))
        .route("/.well-known/oauth-protected-resource/mcp", get(metadata))
        .route("/api/v1/{*path}", any(dispatch))
        .route("/mcp", post(dispatch))
        .fallback(|| async { Error::NotFound });
    for (path, mime, bytes) in [
        (
            "/",
            "text/html; charset=utf-8",
            include_bytes!("../web/index.html").as_slice(),
        ),
        (
            "/app.css",
            "text/css; charset=utf-8",
            include_bytes!("../web/app.css").as_slice(),
        ),
        (
            "/app.js",
            "text/javascript; charset=utf-8",
            include_bytes!("../web/app.js").as_slice(),
        ),
        (
            "/mark.svg",
            "image/svg+xml",
            include_bytes!("../web/mark.svg").as_slice(),
        ),
        (
            "/icons.svg",
            "image/svg+xml",
            include_bytes!("../web/icons.svg").as_slice(),
        ),
        (
            "/inter.woff2",
            "font/woff2",
            include_bytes!("../web/inter.woff2").as_slice(),
        ),
    ] {
        router = router.route(
            path,
            get(move || async move { ([(header::CONTENT_TYPE, mime)], Body::from(bytes)) }),
        );
    }
    router
        .layer(DefaultBodyLimit::max(128 * 1024))
        .layer(tower_http::timeout::TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(20),
        ))
        .layer(middleware::from_fn_with_state(app.clone(), perimeter))
        .with_state(app)
}
