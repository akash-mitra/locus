use super::*;
use rusqlite::{OptionalExtension, types::Type};
use serde_json::Value;

// One visibility predicate for discovery, lists, point reads and all MCP
// tools. ?1 is NULL only for the owner. instr(..., prefix || '/') compares a
// literal boundary even when a segment contains an underscore.
const VISIBLE: &str = "
    FROM parameters p
    JOIN revisions r ON p.id = r.parameter_id AND p.version = r.version
    WHERE (?1 IS NULL OR (
        (r.valid_from IS NULL OR r.valid_from <= ?2)
        AND (r.valid_until IS NULL OR r.valid_until > ?2)
        AND EXISTS (
            SELECT 1 FROM grants g JOIN agents a ON a.id = g.agent_id
            WHERE a.id = ?1 AND a.revoked_at IS NULL AND g.revoked_at IS NULL
              AND (g.expires_at IS NULL OR g.expires_at > ?2)
              AND (r.sensitive = 0 OR g.include_sensitive = 1)
              AND (
                g.parameter_id = p.id
                OR (g.parameter_id IS NULL AND
                    (g.dimension = p.dimension OR instr(p.dimension, g.dimension || '/') = 1))
              )
        )
    ))";

const FIELDS: &str = "p.id, p.dimension, p.key, p.created_at, r.version,
    r.updated_at, r.value, r.provenance, r.sensitive, r.valid_from, r.valid_until";

fn identity(actor: &Actor) -> Result<Option<&str>> {
    match actor {
        Actor::Owner => Ok(None),
        Actor::Agent(id) => Ok(Some(id)),
        Actor::Anonymous => Err(Error::Unauthorized),
    }
}

fn read_parameter(r: &Row<'_>) -> rusqlite::Result<Parameter> {
    Ok(Parameter {
        id: r.get(0)?,
        dimension: r.get(1)?,
        key: r.get(2)?,
        created_at: r.get(3)?,
        version: r.get(4)?,
        updated_at: r.get(5)?,
        input: Input {
            value: serde_json::from_str(&r.get::<_, String>(6)?).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(6, Type::Text, Box::new(e))
            })?,
            provenance: r.get(7)?,
            sensitivity: if r.get(8)? {
                Sensitivity::Sensitive
            } else {
                Sensitivity::Normal
            },
            valid_from: r.get(9)?,
            valid_until: r.get(10)?,
        },
    })
}

// Guardrails for common mistakes, including JSON nested inside arrays.
// Free text cannot be classified reliably. This is not a secret scanner.
fn credential_field(name: &str) -> bool {
    let normalized = name.to_ascii_lowercase().replace(['.', '_', '-', ' '], "");
    [
        "password",
        "passwd",
        "apikey",
        "accesstoken",
        "refreshtoken",
        "clientsecret",
        "privatekey",
        "credentials",
        "bearertoken",
    ]
    .iter()
    .any(|s| normalized.ends_with(s))
}

fn has_credential(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(has_credential),
        Value::Object(fields) => fields
            .iter()
            .any(|(k, v)| looks_like_secret(k) || credential_field(k) || has_credential(v)),
        Value::String(s) => looks_like_secret(s),
        _ => false,
    }
}

fn validate_input(key: &str, input: &Input) -> Result<()> {
    if input.provenance.trim().is_empty() || input.provenance.chars().count() > 256 {
        return Err(Error::Invalid("Provide a source of 1–256 characters"));
    }
    if looks_like_secret(&input.provenance) || credential_field(key) || has_credential(&input.value)
    {
        return Err(Error::Invalid(
            "Do not store passwords, credentials or private keys",
        ));
    }
    for t in [input.valid_from, input.valid_until].into_iter().flatten() {
        validate_time(t)?;
    }
    if input
        .valid_from
        .zip(input.valid_until)
        .is_some_and(|(start, end)| start >= end)
    {
        return Err(Error::Invalid("Validity must end after it starts"));
    }
    Ok(())
}

fn save_revision(db: &Connection, p: &Parameter) -> Result<()> {
    db.execute(
        "INSERT INTO revisions(parameter_id,version,updated_at,value,provenance,sensitive,valid_from,valid_until)
         VALUES (?,?,?,?,?,?,?,?)",
        params![p.id, p.version, stamp(p.updated_at), p.input.value.to_string(), p.input.provenance,
        p.input.sensitivity == Sensitivity::Sensitive, p.input.valid_from.map(stamp), p.input.valid_until.map(stamp)]
    )?;
    Ok(())
}

// Mutations call this only inside an immediate transaction. It rejects
// stale edits before touching either the current version or its history.
fn current(db: &Connection, path: &str, key: &str, version: u64) -> Result<(String, Time)> {
    let (id, created_at, stored): (String, Time, u64) = db
        .query_row(
            "SELECT id,created_at,version FROM parameters WHERE dimension=? AND key=?",
            [path, key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    if version != stored {
        return Err(Error::Conflict(
            "Version changed. Reload this parameter and retry.",
        ));
    }
    Ok((id, created_at))
}

impl Store {
    pub(super) fn visible_dimensions(&self, actor: &Actor) -> Result<Vec<String>> {
        rows(
            &self.db,
            &format!("SELECT DISTINCT p.dimension {VISIBLE}"),
            params![identity(actor)?, stamp(Utc::now())],
            |r| r.get(0),
        )
    }

    pub fn list(&mut self, actor: &Actor, dimension: Option<&str>) -> Result<Vec<Parameter>> {
        let id = identity(actor)?;
        if let Some(d) = dimension {
            validate_path(d)?;
        }
        rows(
            &self.db,
            &format!(
                "SELECT {FIELDS} {VISIBLE}
                 AND (?3 IS NULL OR p.dimension = ?3 OR instr(p.dimension, ?3 || '/') = 1)
                 ORDER BY p.dimension, p.key"
            ),
            params![id, stamp(Utc::now()), dimension],
            read_parameter,
        )
    }

    pub fn get(&mut self, actor: &Actor, dimension: &str, key: &str) -> Result<Parameter> {
        let id = identity(actor)?;
        validate_target(dimension, key)?;
        self.db
            .query_row(
                &format!("SELECT {FIELDS} {VISIBLE} AND p.dimension=?3 AND p.key=?4"),
                params![id, stamp(Utc::now()), dimension, key],
                read_parameter,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn create(
        &mut self,
        actor: &Actor,
        dimension: &str,
        key: &str,
        input: Input,
    ) -> Result<Parameter> {
        owner(actor)?;
        validate_target(dimension, key)?;
        validate_input(key, &input)?;
        let tx = self.db.savepoint()?;
        if !exists(&tx, dimension)? {
            return Err(Error::NotFound);
        }
        let now = Utc::now();
        let p = Parameter {
            id: Uuid::new_v4().to_string(),
            dimension: dimension.into(),
            key: key.into(),
            input,
            version: 1,
            created_at: now,
            updated_at: now,
        };
        if tx.execute(
            "INSERT INTO parameters(id,dimension,key,created_at,version)
             VALUES (?,?,?,?,1) ON CONFLICT(dimension,key) DO NOTHING",
            params![p.id, dimension, key, stamp(now)],
        )? == 0
        {
            return Err(Error::Conflict("A parameter with this key already exists"));
        }
        save_revision(&tx, &p)?;
        tx.commit()?;
        Ok(p)
    }

    pub fn update(
        &mut self,
        actor: &Actor,
        dimension: &str,
        key: &str,
        version: u64,
        input: Input,
    ) -> Result<Parameter> {
        owner(actor)?;
        validate_target(dimension, key)?;
        validate_input(key, &input)?;
        let tx = self.db.savepoint()?;
        let (id, created_at) = current(&tx, dimension, key, version)?;
        let p = Parameter {
            id,
            dimension: dimension.into(),
            key: key.into(),
            input,
            version: version + 1,
            created_at,
            updated_at: Utc::now(),
        };
        save_revision(&tx, &p)?;
        tx.execute(
            "UPDATE parameters SET version=? WHERE id=?",
            params![p.version, p.id],
        )?;
        tx.commit()?;
        Ok(p)
    }

    pub fn delete(
        &mut self,
        actor: &Actor,
        dimension: &str,
        key: &str,
        version: u64,
    ) -> Result<()> {
        owner(actor)?;
        validate_target(dimension, key)?;
        let tx = self.db.savepoint()?;
        let (id, _) = current(&tx, dimension, key, version)?;
        tx.execute("DELETE FROM parameters WHERE id=?", [&id])?;
        tx.execute(
            "UPDATE grants SET revoked_at=? WHERE parameter_id=? AND revoked_at IS NULL",
            params![stamp(Utc::now()), id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn history(&mut self, actor: &Actor, dimension: &str, key: &str) -> Result<Vec<Parameter>> {
        owner(actor)?;
        validate_target(dimension, key)?;
        let entries = rows(
            &self.db,
            &format!(
                "SELECT {FIELDS} FROM parameters p JOIN revisions r ON p.id=r.parameter_id
             WHERE p.dimension=? AND p.key=? ORDER BY r.version DESC"
            ),
            [dimension, key],
            read_parameter,
        )?;
        if entries.is_empty() {
            return Err(Error::NotFound);
        }
        Ok(entries)
    }
}
