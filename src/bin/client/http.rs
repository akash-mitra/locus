use anyhow::{Context, Result, bail, ensure};
use reqwest::{
    Certificate, Method, Url,
    blocking::Client,
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
    redirect::Policy,
};
use serde_json::Value;
use std::{env, fs, net::IpAddr, path::Path, time::Duration};

pub struct Api {
    client: Client,
    base: Url,
}

fn origin(input: &str) -> Result<Url> {
    let url = Url::parse(input).context("Invalid server URL")?;
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/",
        "Use the server origin alone, e.g. https://localhost:8443"
    );
    let host = url.host_str().context("Missing server hostname")?;
    let loopback = host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && loopback),
        "HTTPS is required except on loopback"
    );
    Ok(url)
}

impl Api {
    pub fn new(url: &str, token_file: Option<&Path>, ca: Option<&Path>) -> Result<Self> {
        let base = origin(url)?;
        // Never put the token in clap's options, help or diagnostics.
        let raw = match token_file {
            Some(path) => fs::read_to_string(path).context("Cannot read token file")?,
            None => env::var("LOCUS_TOKEN")
                .context("Use --token-file, LOCUS_TOKEN_FILE or LOCUS_TOKEN to authenticate")?,
        };
        let token = raw.trim();
        ensure!(!token.is_empty(), "Empty token");
        let mut bearer =
            HeaderValue::from_str(&format!("Bearer {token}")).context("Invalid token format")?;
        bearer.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, bearer);
        let mut builder = Client::builder()
            .default_headers(headers)
            .user_agent(concat!("locus/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .redirect(Policy::none());

        if base.scheme() == "http" {
            // A loopback bearer token must never travel through an HTTP proxy.
            builder = builder.no_proxy();
        }
        if let Some(path) = ca {
            let pem = fs::read(path).context("Cannot read CA certificate")?;
            let cert = Certificate::from_pem(&pem).context("Invalid PEM certificate")?;
            builder = builder.add_root_certificate(cert);
        }
        Ok(Self {
            client: builder.build()?,
            base,
        })
    }

    pub fn request(
        &self,
        method: Method,
        endpoint: &str,
        query: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<Value> {
        let mut url = self.base.clone();
        url.set_path(&format!("/api/v1/{endpoint}"));
        let mut request = self.client.request(method, url);
        if !query.is_empty() {
            request = request.query(query);
        }
        if let Some(data) = body {
            request = request.json(&data);
        }
        let response = request
            .send()
            .map_err(reqwest::Error::without_url)
            .context("Request failed. Check --url and the TLS certificate (--ca)")?;
        let status = response.status();
        if !status.is_success() {
            let data = response.json::<Value>().unwrap_or_default();
            let detail = data["error"].as_str().unwrap_or("Request refused");
            bail!("{status} · {}", detail.escape_debug());
        }
        if status == reqwest::StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        response
            .json()
            .map_err(reqwest::Error::without_url)
            .context("Expected a JSON response from Locus")
    }

    pub fn get(&self, endpoint: &str, query: &[(&str, &str)]) -> Result<Value> {
        self.request(Method::GET, endpoint, query, None)
    }

    pub fn post(&self, endpoint: &str, body: Value) -> Result<Value> {
        self.request(Method::POST, endpoint, &[], Some(body))
    }

    pub fn delete(&self, endpoint: &str, query: &[(&str, &str)]) -> Result<Value> {
        self.request(Method::DELETE, endpoint, query, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_only_origins_and_protect_cleartext_credentials() {
        for good in [
            "http://localhost:8080",
            "http://127.0.0.1",
            "http://[::1]",
            "https://example.org/",
        ] {
            assert!(origin(good).is_ok(), "{good}");
        }
        for bad in [
            "http://localhost.example",
            "http://192.168.1.1",
            "http://localhost@evil.org",
            "ftp://localhost",
            "https://user:pw@host",
            "https://host/path",
            "https://host?query",
            "https://host/#fragment",
        ] {
            assert!(origin(bad).is_err(), "{bad}");
        }
    }
}
