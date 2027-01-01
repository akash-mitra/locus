//! Google OpenID Connect authorization code flow for the hosted dashboard.
//! https://developers.google.com/identity/openid-connect/openid-connect
use super::storage::{Profile, Storage};
use anyhow::{Context, Result, ensure};
use axum::{
    Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::{hmac, signature};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;
use time::OffsetDateTime;
use url::Url;

const COOKIE: &str = "__Host-locus-google";
const FLOW_LIFETIME: i64 = 600;
const ISSUER: &str = "https://accounts.google.com";

#[derive(Clone)]
pub struct Google {
    client_id: String,
    client_secret: String,
    callback: String,
    cookie_key: hmac::Key,
    client: reqwest::Client,
}

#[derive(Serialize, Deserialize)]
struct Flow {
    issued: i64,
    state: String,
    nonce: String,
    verifier: String,
}

fn random_value() -> String {
    B64.encode(rand::random::<[u8; 32]>())
}

impl Flow {
    fn new(now: i64) -> Self {
        Self {
            issued: now,
            state: random_value(),
            nonce: random_value(),
            verifier: random_value(),
        }
    }

    fn challenge(&self) -> String {
        B64.encode(Sha256::digest(self.verifier.as_bytes()))
    }
}

impl Google {
    pub fn new(origin: &str) -> Result<Self> {
        Self::configure(
            origin,
            std::env::var("LOCUS_GOOGLE_CLIENT_ID")?,
            std::env::var("LOCUS_GOOGLE_CLIENT_SECRET")?,
        )
    }

    fn configure(origin: &str, client_id: String, client_secret: String) -> Result<Self> {
        let url = Url::parse(origin)?;
        ensure!(
            url.scheme() == "https" && url.origin().ascii_serialization() == origin,
            "Expected an HTTPS origin without a path"
        );
        ensure!(
            !client_id.trim().is_empty() && !client_secret.trim().is_empty(),
            "Google OAuth credentials are required"
        );
        // All replicas can finish the same flow without shared in-memory state.
        let root = hmac::Key::new(hmac::HMAC_SHA256, client_secret.as_bytes());
        let derived = hmac::sign(&root, b"locus/google-login-cookie/v1");
        Ok(Self {
            client_id,
            client_secret,
            callback: format!("{origin}/auth/google/callback"),
            cookie_key: hmac::Key::new(hmac::HMAC_SHA256, derived.as_ref()),
            client: reqwest::Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(8))
                .build()?,
        })
    }

    fn authorization_url(&self, flow: &Flow) -> Url {
        let mut url = Url::parse("https://accounts.google.com/o/oauth2/v2/auth").unwrap();
        url.query_pairs_mut()
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", &self.callback)
            .append_pair("response_type", "code")
            .append_pair("scope", "openid email profile")
            .append_pair("state", &flow.state)
            .append_pair("nonce", &flow.nonce)
            .append_pair("code_challenge", &flow.challenge())
            .append_pair("code_challenge_method", "S256");
        url
    }

    fn seal(&self, flow: &Flow) -> Result<String> {
        let payload = B64.encode(serde_json::to_vec(flow)?);
        let tag = hmac::sign(&self.cookie_key, payload.as_bytes());
        Ok(format!("{payload}.{}", B64.encode(tag)))
    }

    fn open(&self, cookie: &str, state: &str, now: i64) -> Result<Flow> {
        let (payload, tag) = cookie.split_once('.').context("Missing login signature")?;
        hmac::verify(&self.cookie_key, payload.as_bytes(), &B64.decode(tag)?)
            .map_err(|_| anyhow::anyhow!("Invalid login signature"))?;
        let flow: Flow = serde_json::from_slice(&B64.decode(payload)?)?;
        ensure!(flow.state == state, "Wrong login state");
        ensure!(
            flow.issued <= now && now - flow.issued < FLOW_LIFETIME,
            "Login expired"
        );
        Ok(flow)
    }

    async fn identity(&self, code: &str, flow: &Flow) -> Result<(String, Profile)> {
        let response = self
            .client
            .post("https://oauth2.googleapis.com/token")
            .form(&[
                ("client_id", self.client_id.as_str()),
                ("client_secret", self.client_secret.as_str()),
                ("redirect_uri", self.callback.as_str()),
                ("grant_type", "authorization_code"),
                ("code", code),
                ("code_verifier", flow.verifier.as_str()),
            ])
            .send()
            .await?;
        ensure!(response.status().is_success(), "Google rejected the code");
        let token: Token = response.json().await?;
        let response = self
            .client
            .get("https://www.googleapis.com/oauth2/v3/certs")
            .send()
            .await?;
        ensure!(response.status().is_success(), "Google keys unavailable");
        let keys: Keys = response.json().await?;
        verify(
            &token.id_token,
            &keys,
            &self.client_id,
            &flow.nonce,
            OffsetDateTime::now_utc().unix_timestamp(),
        )
    }
}

#[derive(Deserialize)]
struct Token {
    id_token: String,
}

#[derive(Deserialize)]
struct Keys {
    keys: Vec<Key>,
}

#[derive(Deserialize)]
struct Key {
    kid: String,
    kty: String,
    alg: String,
    #[serde(rename = "use")]
    usage: String,
    n: String,
    e: String,
}

#[derive(Deserialize)]
struct JwtHeader {
    kid: String,
    alg: String,
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    aud: String,
    azp: Option<String>,
    sub: String,
    email_verified: bool,
    name: Option<String>,
    picture: Option<String>,
    nonce: String,
    iat: i64,
    exp: i64,
    nbf: Option<i64>,
}

fn verify(
    token: &str,
    keys: &Keys,
    client_id: &str,
    nonce: &str,
    now: i64,
) -> Result<(String, Profile)> {
    let (signed, sig) = token
        .rsplit_once('.')
        .context("Missing ID token signature")?;
    let (head, body) = signed.split_once('.').context("Missing ID token payload")?;
    let header: JwtHeader = serde_json::from_slice(&B64.decode(head)?)?;
    ensure!(
        header.alg == "RS256" && !header.kid.is_empty(),
        "Invalid ID token header"
    );
    let key = keys
        .keys
        .iter()
        .find(|key| {
            key.kid == header.kid && key.kty == "RSA" && key.alg == "RS256" && key.usage == "sig"
        })
        .context("Unknown Google signing key")?;
    let public_key = signature::RsaPublicKeyComponents {
        n: B64.decode(&key.n)?,
        e: B64.decode(&key.e)?,
    };
    public_key
        .verify(
            &signature::RSA_PKCS1_2048_8192_SHA256,
            signed.as_bytes(),
            &B64.decode(sig)?,
        )
        .map_err(|_| anyhow::anyhow!("Invalid Google signature"))?;
    let claims: Claims = serde_json::from_slice(&B64.decode(body)?)?;
    ensure!(
        claims.iss == ISSUER || claims.iss == "accounts.google.com",
        "Unexpected issuer"
    );
    ensure!(
        claims.aud == client_id && claims.azp.as_deref().is_none_or(|azp| azp == client_id),
        "Wrong client"
    );
    ensure!(
        claims.iat <= now + 60
            && claims.exp > now
            && claims.exp > claims.iat
            && claims.nbf.is_none_or(|nbf| nbf <= now),
        "Invalid token lifetime"
    );
    ensure!(
        claims.nonce == nonce && claims.email_verified,
        "Unverified Google identity"
    );
    ensure!(
        !claims.sub.is_empty()
            && claims.sub.len() <= 255
            && claims.sub.bytes().all(|b| b.is_ascii_graphic()),
        "Invalid Google subject"
    );
    let name = claims
        .name
        .map(|name| {
            name.trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(120)
                .collect::<String>()
        })
        .filter(|name| !name.is_empty());
    let picture = claims.picture.filter(|value| {
        value.len() <= 2048
            && Url::parse(value).is_ok_and(|url| {
                url.scheme() == "https"
                    && url.host_str() == Some("lh3.googleusercontent.com")
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.port().is_none()
            })
    });
    Ok((claims.sub, Profile { name, picture }))
}

fn login_cookie(value: &str, seconds: i64) -> String {
    format!("{COOKIE}={value}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={seconds}")
}

async fn start(State((google, _)): State<(Google, Storage)>) -> Response {
    let flow = Flow::new(OffsetDateTime::now_utc().unix_timestamp());
    let Ok(value) = google.seal(&flow) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    (
        [(header::SET_COOKIE, login_cookie(&value, FLOW_LIFETIME))],
        Redirect::to(google.authorization_url(&flow).as_str()),
    )
        .into_response()
}

#[derive(Deserialize)]
struct Callback {
    state: String,
    code: String,
}

fn browser_cookie(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|part| part.trim().split_once('='))
        .filter_map(|(name, value)| (name == COOKIE).then_some(value));
    let value = values.next()?;
    values.next().is_none().then_some(value)
}

async fn callback(
    State((google, storage)): State<(Google, Storage)>,
    headers: HeaderMap,
    Query(params): Query<Callback>,
) -> Response {
    let mut response = match finish(google, storage, &headers, params).await {
        Ok(response) => response,
        Err(_) => (
            StatusCode::UNAUTHORIZED,
            "Google sign-in failed. Return to Locus and try again.",
        )
            .into_response(),
    };
    response
        .headers_mut()
        .append(header::SET_COOKIE, login_cookie("", 0).parse().unwrap());
    response
}

async fn finish(
    google: Google,
    storage: Storage,
    headers: &HeaderMap,
    params: Callback,
) -> Result<Response> {
    let cookie = browser_cookie(headers).context("Missing browser login")?;
    let flow = google.open(
        cookie,
        &params.state,
        OffsetDateTime::now_utc().unix_timestamp(),
    )?;
    ensure!(!params.code.is_empty(), "Missing authorization code");
    let (subject, profile) = google.identity(&params.code, &flow).await?;
    let token = tokio::task::spawn_blocking(move || storage.login(&subject, profile)).await??;
    let mut response = crate::api::set_session(&token, 28800);
    *response.status_mut() = StatusCode::SEE_OTHER;
    response
        .headers_mut()
        .insert(header::LOCATION, "/".parse().unwrap());
    Ok(response)
}

pub fn routes(google: Google, storage: Storage) -> Router {
    Router::new()
        .route("/auth/google", get(start))
        .route("/auth/google/callback", get(callback))
        .with_state((google, storage))
}

#[cfg(test)]
mod tests {
    use super::*;
    use openssl::{hash::MessageDigest, pkey::PKey, rsa::Rsa, sign::Signer};
    use serde_json::{Value, json};

    #[test]
    fn login_is_bound_to_browser_and_expires() {
        let google =
            Google::configure("https://example.com", "id".into(), "secret".into()).unwrap();
        let flow = Flow::new(1000);
        let cookie = google.seal(&flow).unwrap();
        let url = google.authorization_url(&flow);
        let params = url
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(
            params["redirect_uri"],
            "https://example.com/auth/google/callback"
        );
        assert_eq!(params["code_challenge"], flow.challenge());
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(params["scope"], "openid email profile");
        assert_eq!(params["nonce"], flow.nonce);
        assert_eq!(params["state"], flow.state);
        assert!(!url.as_str().contains(&flow.verifier));
        assert!(google.open(&cookie, &flow.state, 1599).is_ok());
        assert!(google.open(&cookie, &flow.state, 1600).is_err());
        assert!(google.open(&cookie, "another browser", 1001).is_err());
        assert!(
            google
                .open(&format!("x{cookie}"), &flow.state, 1001)
                .is_err()
        );
        let mut headers = HeaderMap::new();
        assert!(browser_cookie(&headers).is_none());
        headers.append(
            header::COOKIE,
            format!("a=b; {COOKIE}={cookie}").parse().unwrap(),
        );
        assert_eq!(browser_cookie(&headers), Some(cookie.as_str()));
        headers.append(header::COOKIE, format!("{COOKIE}=other").parse().unwrap());
        assert!(browser_cookie(&headers).is_none());
    }

    #[test]
    fn signed_identity_requires_the_correct_client_and_login() {
        let rsa = Rsa::generate(2048).unwrap();
        let keys = Keys {
            keys: vec![Key {
                kid: "test".into(),
                alg: "RS256".into(),
                kty: "RSA".into(),
                usage: "sig".into(),
                n: B64.encode(rsa.n().to_vec()),
                e: B64.encode(rsa.e().to_vec()),
            }],
        };
        let key = PKey::from_rsa(rsa).unwrap();
        let sign = |claims: &Value| {
            let header = B64.encode(br#"{"alg":"RS256","kid":"test"}"#);
            let body = B64.encode(serde_json::to_vec(claims).unwrap());
            let signed = format!("{header}.{body}");
            let mut signer = Signer::new(MessageDigest::sha256(), &key).unwrap();
            signer.update(signed.as_bytes()).unwrap();
            format!("{signed}.{}", B64.encode(signer.sign_to_vec().unwrap()))
        };
        let claims = json!({
            "iss": ISSUER, "aud": "client", "sub": "12345", "nonce": "nonce",
            "email_verified": true, "iat": 1000, "exp": 1200
        });
        let token = sign(&claims);
        let check = |token: &str| verify(token, &keys, "client", "nonce", 1100);
        let (subject, profile) = check(&token).unwrap();
        assert_eq!(subject, "12345");
        assert!(profile.name.is_none() && profile.picture.is_none());
        let mut named = claims.clone();
        named["name"] = json!("  Alex Doe  ");
        named["picture"] = json!("https://lh3.googleusercontent.com/photo");
        let (_, profile) = check(&sign(&named)).unwrap();
        assert_eq!(profile.name.as_deref(), Some("Alex Doe"));
        assert_eq!(
            profile.picture.as_deref(),
            Some("https://lh3.googleusercontent.com/photo")
        );
        named["picture"] = json!("https://lh3.googleusercontent.com.example.org/photo");
        assert!(check(&sign(&named)).unwrap().1.picture.is_none());
        assert!(check(&format!("{token}x")).is_err());
        for (name, value) in [
            ("iss", json!("https://example.org")),
            ("aud", json!("other")),
            ("azp", json!("other")),
            ("nonce", json!("other")),
            ("email_verified", json!(false)),
            ("sub", json!("")),
            ("iat", json!(1161)),
            ("exp", json!(1100)),
            ("nbf", json!(1101)),
        ] {
            let mut invalid = claims.clone();
            invalid[name] = value;
            assert!(check(&sign(&invalid)).is_err(), "Accepted {name}");
        }
    }
}
