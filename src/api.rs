//! The one network boundary for REST, browser sessions, and stateless MCP.
mod rest;

use crate::{hosted::storage::Storage, mcp, model::*, store::Store};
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
    backend: Service,
}

#[derive(Clone)]
enum Service {
    Private(Arc<Mutex<Backend>>),
    Hosted(Storage),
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

fn bearer(headers: &HeaderMap) -> Result<Option<&str>> {
    let Some(value) = headers.get(header::AUTHORIZATION) else {
        return Ok(None);
    };
    let (kind, token) = value
        .to_str()
        .ok()
        .and_then(|v| v.split_once(' '))
        .ok_or(Error::Unauthorized)?;
    if !kind.eq_ignore_ascii_case("bearer")
        || headers.get_all(header::AUTHORIZATION).iter().count() != 1
    {
        return Err(Error::Unauthorized);
    }
    Ok(Some(token))
}

impl Backend {
    fn authenticate(&mut self, headers: &HeaderMap, mcp: bool, method: &Method) -> Result<Actor> {
        if let Some(token) = bearer(headers)? {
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

pub(crate) fn set_session(token: &str, seconds: u64) -> Response {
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
        let logout = is_login && method == Method::DELETE;
        let execute = |store: &mut Store, actor: Actor, ttl: Option<u64>| {
            if is_mcp {
                return mcp::handle(store, &actor, &headers, &bytes);
            }
            if logout && actor == Actor::Owner {
                store.audit(&actor, "management", "logout", "ok", &[], 0)?;
                return Ok(set_session("", 0));
            }
            let mut response = store.audited(|store| rest::execute(store, &actor, &method, &uri, &bytes))?;
            if let Some(ttl) = ttl {
                response.headers_mut().insert("x-locus-session-ttl", ttl.into());
            }
            Ok(response)
        };
        let result = match app.backend {
            Service::Private(inner) => {
                let mut db = inner.lock().map_err(|_| Error::Internal)?;
                if is_login && method == Method::POST {
                    return db.login(&headers, &bytes);
                }
                db.authenticate(&headers, is_mcp, &method).and_then(|actor| {
                    let id = session(&headers);
                    let ttl = if headers.contains_key(header::AUTHORIZATION) {
                        None
                    } else {
                        id.and_then(|id| db.sessions.get(&id))
                            .map(|until| until.saturating_duration_since(Instant::now()).as_secs())
                    };
                    let response = execute(&mut db.store, actor.clone(), ttl)?;
                    if logout && actor == Actor::Owner && let Some(id) = id {
                        db.sessions.remove(&id);
                    }
                    Ok(response)
                })
            }
            Service::Hosted(storage) => {
                if is_login && method == Method::POST {
                    return Err(Error::NotFound);
                }
                let token = bearer(&headers)?;
                if uri.path() == "/api/v1/profile" && method == Method::GET {
                    if token.is_some() || !headers.contains_key("x-locus-client") {
                        return Err(Error::Forbidden);
                    }
                    return Ok(Json(storage.profile(session(&headers))?).into_response());
                }
                if token.is_none() && method != Method::GET && !browser_request(&headers) {
                    return Err(Error::Forbidden);
                }
                let id = if is_mcp { None } else { session(&headers) };
                storage.request(id, token, logout, execute)
            }
        };
        match result {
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
                Ok((
                    StatusCode::UNAUTHORIZED,
                    [(header::WWW_AUTHENTICATE, challenge)],
                    Json(json!({"error":"Authentication required"})),
                ).into_response())
            }
            other => other,
        }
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
    if matches!(app.backend, Service::Hosted(_)) {
        headers.insert("x-locus-hosted", "true".parse().unwrap());
    }
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(header::X_FRAME_OPTIONS, "DENY".parse().unwrap());
    headers.insert(
        header::STRICT_TRANSPORT_SECURITY,
        "max-age=31536000".parse().unwrap(),
    );
    let images = if matches!(app.backend, Service::Hosted(_)) {
        "img-src 'self' https://lh3.googleusercontent.com;"
    } else {
        "img-src 'self';"
    };
    headers.insert(header::CONTENT_SECURITY_POLICY,
        format!("default-src 'self'; {images} base-uri 'none'; frame-ancestors 'none'; form-action 'self'; object-src 'none'; script-src 'self'; style-src 'self'").parse().unwrap());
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
        backend: Service::Private(Arc::new(Mutex::new(Backend {
            store,
            owner,
            sessions: HashMap::new(),
        }))),
    };
    routes(app, Router::new())
}

pub(crate) fn hosted_router(storage: Storage, origin: String, auth: Router) -> Router {
    let app = App {
        origin,
        backend: Service::Hosted(storage),
    };
    routes(app, auth)
        // The load balancer probes the task IP, with no public Host header.
        .route("/healthz", get(|| async { StatusCode::OK }))
}

fn routes(app: App, extra: Router) -> Router {
    let mut router = Router::new()
        .route("/.well-known/pcp.json", get(discovery))
        .route("/.well-known/oauth-protected-resource/mcp", get(metadata))
        .route("/api/v1/{*path}", any(dispatch))
        .route("/mcp", post(dispatch))
        .fallback(|| async { Error::NotFound });
    for (path, title, markdown) in [
        ("/docs", "Documentation", include_str!("../docs/start.md")),
        ("/cli", "Command line", include_str!("../docs/cli.md")),
        ("/contact", "Contact", include_str!("../docs/contact.md")),
        (
            "/guide",
            "Connect assistants",
            include_str!("../docs/clients.md"),
        ),
        ("/privacy", "Privacy", include_str!("../docs/privacy.md")),
        ("/terms", "Terms of use", include_str!("../docs/terms.md")),
    ] {
        let content = page(title, markdown);
        router = router.route(
            path,
            get(move || async move { axum::response::Html(content) }),
        );
    }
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
        .with_state(app.clone())
        .merge(extra)
        .layer(DefaultBodyLimit::max(128 * 1024))
        .layer(tower_http::timeout::TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(20),
        ))
        .layer(middleware::from_fn_with_state(app, perimeter))
}

fn page(title: &str, markdown: &str) -> String {
    use pulldown_cmark::{Event, Parser, Tag, html};
    let mut events = Parser::new(markdown).collect::<Vec<_>>();
    for i in 0..events.len() {
        if let Some(Event::Text(title)) = events.get(i + 1) {
            let anchor = title.to_ascii_lowercase().replace(' ', "-");
            if let Event::Start(Tag::Heading { id, .. }) = &mut events[i] {
                *id = Some(anchor.into());
            }
        }
        if let Event::Start(Tag::Link { dest_url, .. }) = &mut events[i]
            && !dest_url.starts_with('#')
            && !dest_url.starts_with("https://")
        {
            *dest_url = match dest_url.as_ref() {
                "terms.md" => "/terms".into(),
                "privacy.md" => "/privacy".into(),
                "clients.md" => "/guide".into(),
                "cli.md" => "/cli".into(),
                "contact.md" => "/contact".into(),
                "start.md" => "/docs".into(),
                _ => {
                    format!("https://github.com/akash-mitra/locus/blob/main/docs/{dest_url}").into()
                }
            };
        }
    }
    let mut page = format!(
        r#"<!doctype html><html lang="en"><head>
        <meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
        <title>{title} · Locus</title><link rel="stylesheet" href="/app.css">
        </head><body><main class="guide"><div class="guide-links">
        <a href="/">← Locus</a><a href="/docs">Documentation</a>
        <a href="https://github.com/akash-mitra/locus">GitHub</a></div>"#,
    );
    html::push_html(&mut page, events.into_iter());
    page.push_str(
        r#"<footer class="guide-links"><a href="/privacy">Privacy</a>
        <a href="/terms">Terms</a><a href="/contact">Contact</a></footer></main></body></html>"#,
    );
    page
}
