//! An isolated, disposable tour for UI testing. Never opens a real vault.
//! Every browser with access to this process can edit the same sample data.
use axum::{
    extract::Request,
    http::{HeaderValue, header},
    middleware::{self, Next},
};
use chrono::{Duration, SecondsFormat, Utc};
use locus::{api, model::*, store::Store};
use rusqlite::{Connection, params};
use serde_json::json;
use sha2::{Digest, Sha256};

fn fixture() -> anyhow::Result<(Store, tempfile::TempDir)> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("tour.db");
    let key = rand::random::<[u8; 32]>();
    let mut db = Store::open(&path, &key)?;
    let owner = Actor::Owner;
    for d in [
        "personal",
        "career",
        "finance",
        "health",
        "education",
        "family",
        "business",
        "career/goals",
    ] {
        db.add_dimension(&owner, d)?;
    }
    let data = [
        (
            "career",
            "current_role",
            json!("Product Designer"),
            false,
            2,
        ),
        ("personal", "preferred_name", json!("Alex"), false, 16),
        ("finance", "monthly_budget", json!(4200), true, 45),
        (
            "health",
            "dietary_preferences",
            json!(["Vegetarian", "Dairy-free"]),
            false,
            120,
        ),
        (
            "personal",
            "timezone",
            json!("America/New_York"),
            false,
            180,
        ),
        (
            "education",
            "learning_goals",
            json!(["Rust", "Data visualization"]),
            false,
            240,
        ),
        (
            "business",
            "company_name",
            json!("Forma Studio"),
            false,
            360,
        ),
        ("family", "household_size", json!(3), true, 480),
        ("career", "work_remote", json!(true), false, 600),
        (
            "career/goals",
            "next_role",
            json!("Design Lead"),
            false,
            720,
        ),
        ("personal", "pronouns", json!("they/them"), false, 1440),
        (
            "education",
            "degree",
            json!("Communication Design"),
            false,
            1600,
        ),
        ("finance", "currency", json!("USD"), false, 2200),
        ("health", "allergies", json!(["Pollen"]), true, 2600),
        ("finance", "savings_target", json!(12000), true, 3000),
        ("career", "experience_years", json!(6), false, 4100),
        ("family", "emergency_contact", json!("Jordan"), true, 5000),
        (
            "education",
            "preferred_format",
            json!("Hands-on exercises"),
            false,
            6000,
        ),
        (
            "business",
            "studio_hours",
            json!({"start":"09:00","end":"17:00"}),
            false,
            7000,
        ),
        (
            "personal",
            "languages",
            json!(["English", "Spanish"]),
            false,
            8000,
        ),
        (
            "career",
            "skills",
            json!(["Prototyping", "Design systems"]),
            false,
            9000,
        ),
        (
            "health",
            "exercise_goal",
            json!("3 runs a week"),
            false,
            10000,
        ),
        ("personal", "city", json!("Brooklyn"), false, 11000),
        ("career/goals", "learning_budget", json!(1800), true, 12000),
    ];
    let now = Utc::now();
    // Use a second fixture-only connection to date the example records.
    let writer = Connection::open(&path)?;
    writer.execute_batch(&format!(r#"PRAGMA key = "x'{}'";"#, hex::encode(key)))?;
    let stamp = |mins| (now - Duration::minutes(mins)).to_rfc3339_opts(SecondsFormat::Nanos, true);
    for (d, k, v, sensitive, mins) in data {
        let input = Input {
            value: v,
            sensitivity: if sensitive {
                Sensitivity::Sensitive
            } else {
                Sensitivity::Normal
            },
            provenance: "Self-reported".into(),
            valid_from: None,
            valid_until: None,
        };
        let mut row = db.create(&owner, d, k, input.clone())?;
        let mut created = mins;
        if k == "current_role" {
            created += 23000;
            writer.execute(
                "UPDATE revisions SET updated_at=?,value=? WHERE parameter_id=?",
                params![stamp(created), json!("UX Designer").to_string(), row.id],
            )?;
            row = db.update(&owner, d, k, 1, input)?;
        }
        writer.execute(
            "UPDATE parameters SET created_at=? WHERE id=?",
            params![stamp(created), row.id],
        )?;
        writer.execute(
            "UPDATE revisions SET updated_at=? WHERE parameter_id=? AND version=?",
            params![stamp(mins), row.id, row.version],
        )?;
    }
    for (name, d) in [
        ("Claude Desktop", "career"),
        ("Cursor", "business"),
        ("Travel planner", "personal"),
    ] {
        let (agent, token) = db.create_agent(&owner, name)?;
        db.grant(
            &owner,
            GrantInput {
                agent_id: agent.id.clone(),
                dimension: d.into(),
                key: None,
                include_sensitive: false,
                expires_at: Some(now + Duration::days(7)),
            },
        )?;
        let actor = db.authenticate(&token)?;
        let ids = db
            .list(&actor, None)?
            .into_iter()
            .map(|p| p.id)
            .collect::<Vec<_>>();
        db.audit(&actor, "mcp", "memory_list", "ok", &ids, ids.len())?;
    }
    // Retain the temporary directory for this process only.
    Ok((db, dir))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let host = std::env::var("CODEX_PREVIEW_HOST").ok();
    let origin = host
        .map(|h| format!("https://{h}"))
        .unwrap_or_else(|| "http://localhost:3000".into());
    let token = hex::encode(rand::random::<[u8; 32]>());
    let owner = Sha256::digest(token.as_bytes()).into();
    let bearer = HeaderValue::from_str(&format!("Bearer {token}"))?;
    let (db, _tmp) = fixture()?;
    let app = api::router(db, owner, origin).layer(middleware::from_fn(
        move |mut req: Request, next: Next| {
            let bearer = bearer.clone();
            async move {
                if req.uri().path().starts_with("/api/v1/")
                    && req
                        .headers()
                        .get("x-locus-client")
                        .is_some_and(|v| v == "dashboard")
                    && !req.headers().contains_key(header::AUTHORIZATION)
                {
                    req.headers_mut().insert(header::AUTHORIZATION, bearer);
                }
                let mut res = next.run(req).await;
                res.headers_mut()
                    .insert("x-locus-demo", HeaderValue::from_static("true"));
                res
            }
        },
    ));
    let bind = if std::env::var_os("CODEX_PREVIEW_HOST").is_some() {
        "0.0.0.0:3000"
    } else {
        "127.0.0.1:3000"
    };
    let listener = tokio::net::TcpListener::bind(bind).await?;
    eprintln!("Disposable demo at {bind}. Do not enter personal data.");
    axum::serve(listener, app).await?;
    Ok(())
}
