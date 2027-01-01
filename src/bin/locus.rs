//! A standalone REST client. All authorization and data validation run server-side.
#[path = "client/http.rs"]
mod http;
#[path = "client/output.rs"]
mod output;

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, TimeDelta, Utc};
use clap::{Args, Parser, Subcommand, ValueEnum};
use http::Api;
use reqwest::Method;
use serde_json::{Value, json};
use std::{
    io::{self, IsTerminal, Read, Write},
    path::PathBuf,
};

#[derive(Parser)]
#[command(
    version,
    about = "Manage your personal context and read-only agent access",
    after_help = "Authenticate with LOCUS_TOKEN_FILE or LOCUS_TOKEN.\n\
        Examples\n  locus dimensions create career\n  locus put career/role 'Data analyst'\n  \
        locus get career/role --json\n  locus agents create Planner\n  \
        locus grant AGENT_ID --parameter career/role --for 2h"
)]
struct Cli {
    /// Locus server origin (HTTPS required outside loopback)
    #[arg(
        long,
        global = true,
        help_heading = "Connection",
        env = "LOCUS_URL",
        hide_env_values = true,
        default_value = "https://localhost:8443"
    )]
    url: String,

    /// Read the bearer token from this file instead of LOCUS_TOKEN
    #[arg(
        long,
        global = true,
        env = "LOCUS_TOKEN_FILE",
        hide_env_values = true,
        help_heading = "Connection"
    )]
    token_file: Option<PathBuf>,

    /// Trust an additional PEM certificate
    #[arg(
        long,
        global = true,
        env = "LOCUS_CA",
        hide_env_values = true,
        help_heading = "Connection"
    )]
    ca: Option<PathBuf>,

    /// Print the complete API response as JSON
    #[arg(long, short, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// List visible parameters, optionally under one dimension
    #[command(visible_alias = "ls")]
    List { dimension: Option<String> },
    /// Read a parameter and its metadata
    Get { path: String },
    /// Create a parameter at DIMENSION/KEY. Use - to read a value from stdin
    #[command(visible_alias = "create")]
    Put {
        path: String,
        #[arg(allow_negative_numbers = true)]
        value: String,
        #[command(flatten)]
        fields: Fields,
    },
    /// Edit a parameter. Omitted fields retain their previous values
    Update {
        path: String,
        /// New value or - for stdin. Omit for metadata-only edits
        #[arg(allow_negative_numbers = true)]
        value: Option<String>,
        /// Refuse to update a different version
        #[arg(long)]
        if_version: Option<u64>,
        #[command(flatten)]
        fields: Fields,
    },
    /// Review previous values and metadata
    History { path: String },
    /// Delete a parameter and its history
    Delete {
        path: String,
        #[arg(long)]
        if_version: Option<u64>,
        /// Skip the interactive confirmation
        #[arg(long, short)]
        yes: bool,
    },
    /// List or manage dimensions
    Dimensions {
        #[command(subcommand)]
        action: Option<DimensionAction>,
    },
    /// List or manage read-only agent credentials
    Agents {
        #[command(subcommand)]
        action: Option<AgentAction>,
    },
    /// Issue a read-only grant for one parameter or a dimension subtree
    Grant(Grant),
    /// List access grants
    Grants,
    /// Revoke a grant immediately
    Revoke { grant_id: String },
    /// Inspect recent access events
    Logs {
        #[arg(long, short, default_value_t = 50, value_parser = clap::value_parser!(u32).range(1..=1000))]
        limit: u32,
    },
}

#[derive(Subcommand)]
enum DimensionAction {
    /// Create a dimension, e.g. career/projects
    Create { path: String },
    /// Remove an empty dimension
    Delete { path: String },
}

#[derive(Subcommand)]
enum AgentAction {
    /// Issue an agent token. The token is displayed only once
    Create { name: String },
    /// Disable an agent and its access immediately
    Revoke { agent_id: String },
}

#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    String,
    Number,
    Boolean,
    Json,
}

#[derive(Args)]
struct Fields {
    /// Value format. JSON accepts objects, arrays and all JSON scalars
    #[arg(long = "type", value_enum, default_value = "string")]
    kind: Kind,
    #[arg(long, value_parser = ["normal", "sensitive"])]
    sensitivity: Option<String>,
    /// Source of the information (default on create is Self-reported)
    #[arg(long)]
    provenance: Option<String>,
    /// Inclusive RFC 3339 start timestamp, or 'none' to clear
    #[arg(long, value_name = "TIME")]
    valid_from: Option<String>,
    /// Exclusive RFC 3339 end timestamp, or 'none' to clear
    #[arg(long, value_name = "TIME")]
    valid_until: Option<String>,
}

#[derive(Args)]
#[command(group = clap::ArgGroup::new("scope").required(true).args(["dimension", "parameter"]))]
struct Grant {
    agent_id: String,
    /// Share this dimension and its descendants, including future parameters
    #[arg(long)]
    dimension: Option<String>,
    /// Share just DIMENSION/KEY
    #[arg(long)]
    parameter: Option<String>,
    /// Explicitly include sensitive data within this scope
    #[arg(long)]
    include_sensitive: bool,
    /// Duration, e.g. 30m, 8h, 7d (default 1d)
    #[arg(long = "for", value_name = "DURATION", group = "expiry")]
    duration: Option<String>,
    /// Absolute expiry (RFC 3339)
    #[arg(long, value_name = "TIME", group = "expiry")]
    until: Option<DateTime<Utc>>,
    /// Keep access until revoked
    #[arg(long, group = "expiry")]
    forever: bool,
}

fn split_path(path: &str) -> Result<(&str, &str)> {
    path.rsplit_once('/')
        .filter(|(dimension, key)| !dimension.is_empty() && !key.is_empty())
        .context("Expected DIMENSION/KEY, e.g. career/role")
}

fn parameter_query(path: &str) -> Result<[(&'static str, &str); 2]> {
    let (dimension, key) = split_path(path)?;
    Ok([("dimension", dimension), ("key", key)])
}

fn read_value(text: &str, kind: Kind) -> Result<Value> {
    let mut input = String::new();
    let raw = if text == "-" {
        io::stdin().read_to_string(&mut input)?;
        &input
    } else {
        text
    };
    match kind {
        Kind::String => Ok(json!(raw)),
        Kind::Number => Ok(Value::Number(
            raw.trim().parse().context("Expected a JSON number")?,
        )),
        Kind::Boolean => Ok(Value::Bool(
            raw.trim().parse().context("Expected true or false")?,
        )),
        Kind::Json => Ok(serde_json::from_str(raw).context("Expected valid JSON")?),
    }
}

impl Fields {
    fn apply(&self, body: &mut Value, value: Option<&str>) -> Result<()> {
        if let Some(text) = value {
            body["value"] = read_value(text, self.kind)?;
        }
        if let Some(level) = &self.sensitivity {
            body["sensitivity"] = json!(level);
        }
        if let Some(source) = &self.provenance {
            body["provenance"] = json!(source);
        }
        for (name, time) in [
            ("valid_from", &self.valid_from),
            ("valid_until", &self.valid_until),
        ] {
            if let Some(time) = time {
                body[name] = if time == "none" {
                    Value::Null
                } else {
                    json!(
                        time.parse::<DateTime<Utc>>()
                            .context("Expected RFC 3339 timestamp or 'none'")?
                    )
                };
            }
        }
        Ok(())
    }
}

fn duration(text: &str) -> Result<TimeDelta> {
    let (digits, seconds) = if let Some(n) = text.strip_suffix('m') {
        (n, 60)
    } else if let Some(n) = text.strip_suffix('h') {
        (n, 3600)
    } else if let Some(n) = text.strip_suffix('d') {
        (n, 86400)
    } else {
        bail!("Use minutes, hours or days, e.g. 30m, 8h, 7d")
    };
    digits
        .parse::<i64>()
        .ok()
        .filter(|n| *n > 0)
        .and_then(|n| n.checked_mul(seconds))
        .and_then(TimeDelta::try_seconds)
        .context("Invalid duration")
}

impl Grant {
    fn body(&self) -> Result<Value> {
        let (dimension, key) = if let Some(path) = &self.parameter {
            let (dimension, key) = split_path(path)?;
            (dimension, Some(key))
        } else {
            (
                self.dimension.as_deref().context("Missing dimension")?,
                None,
            )
        };
        let expires_at = if self.forever {
            None
        } else if let Some(end) = self.until {
            Some(end)
        } else {
            let ttl = duration(self.duration.as_deref().unwrap_or("1d"))?;
            Some(
                Utc::now()
                    .checked_add_signed(ttl)
                    .context("Expiry is out of range")?,
            )
        };
        Ok(json!({
            "agent_id": self.agent_id, "dimension": dimension, "key": key,
            "expires_at": expires_at, "include_sensitive": self.include_sensitive,
        }))
    }
}

fn check_version(record: &Value, expected: Option<u64>) -> Result<u64> {
    let current = record["version"].as_u64().context("Missing version")?;
    if let Some(expected) = expected {
        ensure!(
            expected == current,
            "Expected version {expected}, found {current}"
        );
    }
    Ok(current)
}

fn confirm_delete(path: &str, version: u64) -> Result<()> {
    ensure!(
        io::stdin().is_terminal(),
        "Use --yes to confirm deletion without a terminal"
    );
    eprint!(
        "Permanently delete {} (v{version}) and its history? [y/N] ",
        path.escape_debug()
    );
    io::stderr().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    ensure!(matches!(line.trim(), "y" | "Y" | "yes"), "Cancelled");
    Ok(())
}

fn revoke(api: &Api, collection: &str, id: &str) -> Result<Value> {
    ensure!(
        !id.is_empty()
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')),
        "Invalid ID"
    );
    api.delete(&format!("{collection}/{id}"), &[])
}

impl Command {
    fn execute(&self, api: &Api) -> Result<Value> {
        match self {
            Self::List {
                dimension: Some(path),
            } => api.get("parameters", &[("dimension", path)]),
            Self::List { dimension: None } => api.get("parameters", &[]),
            Self::Get { path } => api.get("parameter", &parameter_query(path)?),
            Self::History { path } => api.get("history", &parameter_query(path)?),
            Self::Put {
                path,
                value,
                fields,
            } => {
                let (dimension, key) = split_path(path)?;
                let mut body = json!({
                    "dimension": dimension, "key": key,
                    "sensitivity": "normal", "provenance": "Self-reported",
                });
                fields.apply(&mut body, Some(value))?;
                api.post("parameters", body)
            }
            Self::Update {
                path,
                value,
                fields,
                if_version,
            } => {
                let query = parameter_query(path)?;
                let current = api.get("parameter", &query)?;
                check_version(&current, *if_version)?;
                let mut body = json!({
                    "id": current["id"],
                    "version": current["version"],
                    "value": current["value"],
                    "sensitivity": current["sensitivity"],
                    "provenance": current["provenance"],
                    "valid_from": current["valid_from"],
                    "valid_until": current["valid_until"],
                });
                let before = body.clone();
                fields.apply(&mut body, value.as_deref())?;
                ensure!(body != before, "No changes to save");
                api.request(Method::PUT, "parameter", &query, Some(body))
            }
            Self::Delete {
                path,
                if_version,
                yes,
            } => {
                let [dimension, key] = parameter_query(path)?;
                let current = api.get("parameter", &[dimension, key])?;
                let version = check_version(&current, *if_version)?;
                let id = current["id"].as_str().context("Missing parameter ID")?;
                if !yes {
                    confirm_delete(path, version)?;
                }
                api.delete(
                    "parameter",
                    &[
                        dimension,
                        key,
                        ("id", id),
                        ("version", &version.to_string()),
                    ],
                )
            }
            Self::Dimensions { action } => match action {
                None => api.get("dimensions", &[]),
                Some(DimensionAction::Create { path }) => {
                    api.post("dimensions", json!({"path": path}))
                }
                Some(DimensionAction::Delete { path }) => {
                    api.delete("dimensions", &[("path", path)])
                }
            },
            Self::Agents { action } => match action {
                None => api.get("agents", &[]),
                Some(AgentAction::Create { name }) => api.post("agents", json!({"name": name})),
                Some(AgentAction::Revoke { agent_id }) => revoke(api, "agents", agent_id),
            },
            Self::Grant(grant) => api.post("grants", grant.body()?),
            Self::Grants => api.get("grants", &[]),
            Self::Revoke { grant_id } => revoke(api, "grants", grant_id),
            Self::Logs { limit } => api.get("events", &[("limit", &limit.to_string())]),
        }
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let api = Api::new(&cli.url, cli.token_file.as_deref(), cli.ca.as_deref())?;
    let data = cli.command.execute(&api)?;
    if cli.json {
        println!("{data}");
    } else {
        output::print(&cli.command, &data)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_requires_exactly_one_scope_and_defaults_to_one_day() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from(
                ["locus", "grant", "agent"]
                    .into_iter()
                    .chain(args.iter().copied()),
            )
        };
        assert!(parse(&[]).is_err());
        assert!(parse(&["--dimension", "career", "--parameter", "career/role"]).is_err());
        assert!(parse(&["--dimension", "career", "--for", "1h", "--forever"]).is_err());

        let Command::Grant(grant) = parse(&["--parameter", "career/role"]).unwrap().command else {
            panic!("Expected grant");
        };
        let before = Utc::now();
        let body = grant.body().unwrap();
        let expiry: DateTime<Utc> = serde_json::from_value(body["expires_at"].clone()).unwrap();
        assert!((before + TimeDelta::days(1)..=Utc::now() + TimeDelta::days(1)).contains(&expiry));
        assert_eq!(body["include_sensitive"], false);
        for bad in ["0d", "15", "never", "-1m", "9223372036854775807d"] {
            assert!(duration(bad).is_err());
        }
    }

    #[test]
    fn keep_strings_distinct_from_typed_json() {
        assert_eq!(read_value("0012", Kind::String).unwrap(), "0012");
        assert_eq!(read_value("-42", Kind::Number).unwrap(), -42);
        assert_eq!(read_value("null", Kind::Json).unwrap(), Value::Null);
        assert!(read_value("1", Kind::Boolean).is_err());
        assert!(read_value("NaN", Kind::Number).is_err());
    }
}
