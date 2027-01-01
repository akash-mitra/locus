use super::{AgentAction, Command, DimensionAction};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde_json::Value;

// Human-readable output must not interpret controls in stored text.
fn text(value: &Value) -> String {
    match value {
        Value::Null => "—".into(),
        Value::String(s) => s.escape_debug().to_string(),
        _ => value.to_string(),
    }
}

fn time(value: &Value) -> String {
    value
        .as_str()
        .and_then(|s| s.parse::<DateTime<Utc>>().ok())
        .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
        .unwrap_or_else(|| text(value))
}

fn kind(value: &Value) -> String {
    match value {
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
        Value::Null => "null",
    }
    .to_owned()
}

fn path(item: &Value) -> String {
    format!("{}/{}", text(&item["dimension"]), text(&item["key"]))
}

fn record(item: &Value) -> Result<()> {
    println!(
        "{}   v{} · {} · {}",
        path(item),
        text(&item["version"]),
        kind(&item["value"]),
        text(&item["sensitivity"])
    );
    println!("Source    {}", text(&item["provenance"]));
    println!("Updated   {}", text(&item["updated_at"]));
    if !item["valid_from"].is_null() || !item["valid_until"].is_null() {
        println!(
            "Valid     {} → {}",
            text(&item["valid_from"]),
            text(&item["valid_until"])
        );
    }
    println!("\n{}", serde_json::to_string_pretty(&item["value"])?);
    Ok(())
}

fn table<const N: usize>(
    data: &Value,
    headers: [&str; N],
    row: impl Fn(&Value) -> [String; N],
) -> Result<()> {
    let items = data.as_array().context("Expected a list from Locus")?;
    if items.is_empty() {
        println!("No entries.");
        return Ok(());
    }
    let mut rows = vec![headers.map(str::to_owned)];
    rows.extend(items.iter().map(row));
    let widths = headers.map(|h| h.len());
    let widths = rows.iter().fold(widths, |mut widths, row| {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
        widths
    });
    for cells in rows {
        for (i, (cell, width)) in cells.iter().zip(widths).enumerate() {
            if i + 1 == N {
                println!("{cell}");
            } else {
                print!("{cell:width$}  ");
            }
        }
    }
    Ok(())
}

fn grant(item: &Value) -> [String; 5] {
    let scope = if item["key"].is_null() {
        format!("{}/**", text(&item["dimension"]))
    } else {
        path(item)
    };
    let expires = &item["expires_at"];
    let status = if !item["revoked_at"].is_null() {
        "revoked".to_owned()
    } else if expires.is_null() {
        "no expiry".to_owned()
    } else if expires
        .as_str()
        .and_then(|s| s.parse::<DateTime<Utc>>().ok())
        .is_some_and(|t| t <= Utc::now())
    {
        "expired".to_owned()
    } else {
        time(expires)
    };
    let sensitive = if item["include_sensitive"] == true {
        "yes"
    } else {
        "no"
    };
    [
        text(&item["id"]),
        text(&item["agent_id"]),
        scope,
        sensitive.into(),
        status,
    ]
}

pub fn print(command: &Command, data: &Value) -> Result<()> {
    match command {
        Command::List { .. } => table(
            data,
            ["PATH", "TYPE", "SENSITIVITY", "VERSION", "UPDATED"],
            |p| {
                [
                    path(p),
                    kind(&p["value"]),
                    text(&p["sensitivity"]),
                    text(&p["version"]),
                    time(&p["updated_at"]),
                ]
            },
        )?,
        Command::Get { .. } => record(data)?,
        Command::Put { .. } | Command::Update { .. } => {
            println!("Saved {} at v{}.", path(data), text(&data["version"]))
        }
        Command::History { .. } => {
            for (i, p) in data
                .as_array()
                .context("Expected version history")?
                .iter()
                .enumerate()
            {
                if i > 0 {
                    println!();
                }
                record(p)?;
            }
        }
        Command::Delete { .. } => println!("Parameter deleted."),
        Command::Dimensions { action } => match action {
            None => table(data, ["DIMENSION"], |d| [text(d)])?,
            Some(DimensionAction::Create { .. }) => println!("Dimension created."),
            Some(DimensionAction::Delete { .. }) => println!("Dimension deleted."),
        },
        Command::Agents { action } => match action {
            None => table(data, ["ID", "AGENT", "STATUS", "LAST USED"], |a| {
                [
                    text(&a["id"]),
                    text(&a["name"]),
                    if a["revoked_at"].is_null() {
                        "active"
                    } else {
                        "revoked"
                    }
                    .to_owned(),
                    time(&a["last_used_at"]),
                ]
            })?,
            Some(AgentAction::Create { .. }) => {
                println!("Agent ID   {}", text(&data["agent"]["id"]));
                println!("Token      {}", text(&data["token"]));
                eprintln!(
                    "Copy the token now. It cannot be recovered. Use 'locus grant' to share context."
                );
            }
            Some(AgentAction::Revoke { .. }) => println!("Agent revoked."),
        },
        Command::Grant(_) => {
            let [id, agent, scope, sensitive, expiry] = grant(data);
            println!("Grant ID   {id}");
            println!("Agent ID   {agent}");
            println!("Read       {scope}");
            println!("Sensitive  {sensitive}");
            println!("Expires    {expiry}");
            eprintln!("To revoke this grant, run 'locus revoke {id}'.");
        }
        Command::Grants => table(
            data,
            ["GRANT ID", "AGENT ID", "SCOPE", "SENSITIVE", "EXPIRES"],
            grant,
        )?,
        Command::Revoke { .. } => println!("Grant revoked."),
        Command::Logs { .. } => table(
            data,
            ["TIME", "ACTOR", "CHANNEL", "ACTION", "OUTCOME", "COUNT"],
            |e| {
                [
                    time(&e["at"]),
                    text(&e["actor"]),
                    text(&e["channel"]),
                    text(&e["action"]),
                    text(&e["outcome"]),
                    text(&e["count"]),
                ]
            },
        )?,
    }
    Ok(())
}
