//! Single-vault store. All access checks are here, shared by REST and MCP.
//! The caller serializes operations on this connection. An immediate
//! transaction protects each read-modify-write even across processes.
mod access;
mod context;
#[cfg(test)]
mod tests;

use crate::model::*;
use chrono::{Datelike, SecondsFormat, Timelike, Utc};
use rusqlite::{Connection, OpenFlags, Row, TransactionBehavior, params};
use std::{collections::BTreeSet, path::Path};
use uuid::Uuid;

pub struct Store {
    db: Connection,
    audit_ok: Option<bool>,
}

fn looks_like_secret(s: &str) -> bool {
    s.contains("lc_owner_") || s.contains("lc_agent_") || s.contains("-----BEGIN PRIVATE KEY-----")
}

fn owner(actor: &Actor) -> Result<()> {
    match actor {
        Actor::Owner => Ok(()),
        Actor::Agent(_) => Err(Error::Forbidden),
        Actor::Anonymous => Err(Error::Unauthorized),
    }
}

// All dates used in SQL comparisons have the same UTC offset, precision and
// fixed-width year. The API can still accept any equivalent RFC 3339 offset.
fn stamp(t: Time) -> String {
    t.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

fn validate_time(t: Time) -> Result<()> {
    if !(1..=9999).contains(&t.year()) || t.nanosecond() >= 1_000_000_000 {
        return Err(Error::Invalid("Use years 0001–9999 and omit leap seconds"));
    }
    Ok(())
}

fn segment(s: &str) -> bool {
    let alnum = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    s.len() <= 64
        && s.bytes().next().is_some_and(alnum)
        && s.bytes().all(|b| alnum(b) || b"._-".contains(&b))
}

fn validate_path(path: &str) -> Result<()> {
    if path.len() > 253 || !path.split('/').all(segment) {
        return Err(Error::Invalid(
            "Use lowercase dimension segments of 1–64 letters, digits, dots, underscores or hyphens starting with a letter or digit. Maximum path length is 253.",
        ));
    }
    Ok(())
}

fn validate_target(path: &str, key: &str) -> Result<()> {
    validate_path(path)?;
    if !segment(key) || path.len() + key.len() + 1 > 255 {
        return Err(Error::Invalid(
            "Use a lowercase key of 1–64 letters, digits, dots, underscores or hyphens starting with a letter or digit. Maximum combined path length is 255.",
        ));
    }
    Ok(())
}

fn prefixes(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/')
        .map(|(i, _)| &path[..i])
        .chain(std::iter::once(path))
}

fn exists(db: &Connection, path: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM dimensions WHERE path = ?)",
        [path],
        |r| r.get(0),
    )?)
}

fn rows<T>(
    db: &Connection,
    sql: &str,
    args: impl rusqlite::Params,
    map: fn(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    Ok(db
        .prepare(sql)?
        .query_map(args, map)?
        .collect::<rusqlite::Result<_>>()?)
}

impl Store {
    pub fn open(path: &Path, key: &[u8; 32]) -> Result<Self> {
        let mut db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        // Raw 256-bit key. Never interpolate passphrases or caller strings.
        // Discard driver errors here since they can include the SQL text.
        db.execute_batch(&format!(r#"PRAGMA key = "x'{}'";"#, hex::encode(key)))
            .map_err(|_| Error::Internal)?;
        // Ordinary SQLite silently ignores the key pragma. Fail closed before
        // creating tables if linked to a library without SQLCipher.
        let _: String = db.query_row("PRAGMA cipher_version", [], |r| r.get(0))?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF;
             PRAGMA foreign_keys=ON;
             PRAGMA temp_store=MEMORY;
             PRAGMA secure_delete=ON;",
        )?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match tx.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? {
            0 => tx.execute_batch(include_str!("store/001_initial.sql"))?,
            1 => (),
            _ => return Err(Error::Invalid("Unsupported database schema version")),
        }
        tx.commit()?;
        Ok(Self { db, audit_ok: None })
    }

    /// Run one REST action. Keep the audit even on denial, but never commit
    /// data changes unless the handler recorded a successful audit entry.
    /// Methods nested inside this transaction use their own savepoints.
    pub fn audited<T>(&mut self, run: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.db.execute_batch("BEGIN IMMEDIATE")?;
        self.audit_ok = None;
        let result = (|| {
            self.db.execute_batch("SAVEPOINT request")?;
            let output = run(self);
            if self.audit_ok == Some(output.is_ok()) {
                self.db.execute_batch("COMMIT")?;
            } else if output.is_ok() {
                return Err(Error::Internal);
            }
            output
        })();
        if !self.db.is_autocommit() {
            self.db.execute_batch("ROLLBACK")?;
        }
        result
    }

    pub fn dimensions(&mut self, actor: &Actor) -> Result<Vec<String>> {
        if actor == &Actor::Owner {
            return rows(
                &self.db,
                "SELECT path FROM dimensions ORDER BY path",
                [],
                |r| r.get(0),
            );
        }
        // Empty and invisible branches are indistinguishable. An explicit
        // grant for one key must not reveal its siblings' dimensions.
        let visible = self.visible_dimensions(actor)?;
        let paths: BTreeSet<_> = visible.iter().flat_map(|p| prefixes(p)).collect();
        Ok(paths.into_iter().map(str::to_owned).collect())
    }

    pub fn add_dimension(&mut self, actor: &Actor, path: &str) -> Result<()> {
        owner(actor)?;
        validate_path(path)?;
        let tx = self.db.savepoint()?;
        if exists(&tx, path)? {
            return Err(Error::Conflict("Dimension already exists"));
        }
        for part in prefixes(path) {
            tx.execute("INSERT OR IGNORE INTO dimensions(path) VALUES (?)", [part])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delete_dimension(&mut self, actor: &Actor, path: &str) -> Result<()> {
        owner(actor)?;
        validate_path(path)?;
        let tx = self.db.savepoint()?;
        let occupied: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM dimensions WHERE instr(path, ?1 || '/') = 1)
                 OR EXISTS(SELECT 1 FROM parameters WHERE dimension = ?1)",
            [path],
            |r| r.get(0),
        )?;
        if occupied {
            return Err(Error::Conflict(
                "Remove this dimension's parameters and children first",
            ));
        }
        if tx.execute("DELETE FROM dimensions WHERE path = ?", [path])? == 0 {
            return Err(Error::NotFound);
        }
        tx.execute(
            "UPDATE grants SET revoked_at=? WHERE dimension=? AND revoked_at IS NULL",
            params![stamp(Utc::now()), path],
        )?;
        tx.commit()?;
        Ok(())
    }
}
