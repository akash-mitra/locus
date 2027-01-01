use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type Time = DateTime<Utc>;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Sensitivity {
    Normal,
    Sensitive,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub value: Value,
    pub sensitivity: Sensitivity,
    pub provenance: String,
    pub valid_from: Option<Time>,
    pub valid_until: Option<Time>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Parameter {
    pub id: String,
    pub dimension: String,
    pub key: String,
    pub version: u64,
    pub created_at: Time,
    pub updated_at: Time,
    #[serde(flatten)]
    pub input: Input,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub created_at: Time,
    pub last_used_at: Option<Time>,
    pub revoked_at: Option<Time>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantInput {
    pub agent_id: String,
    pub dimension: String,
    pub key: Option<String>,
    #[serde(default)]
    pub include_sensitive: bool,
    pub expires_at: Option<Time>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Grant {
    pub id: String,
    pub created_at: Time,
    pub revoked_at: Option<Time>,
    #[serde(flatten)]
    pub input: GrantInput,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub id: String,
    pub at: Time,
    pub actor: String,
    pub channel: String,
    pub action: String,
    pub outcome: String,
    pub object_ids: Vec<String>,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    Owner,
    Agent(String),
    Anonymous,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("Authentication required")]
    Unauthorized,
    #[error("Owner authorization required")]
    Forbidden,
    #[error("Not found")]
    NotFound,
    #[error("{0}")]
    Conflict(&'static str),
    #[error("Storage failure")]
    Storage(#[from] rusqlite::Error),
    #[error("Internal server error")]
    Internal,
}
pub type Result<T> = std::result::Result<T, Error>;
