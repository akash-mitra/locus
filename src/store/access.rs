use super::*;
use rand::{RngCore, rngs::OsRng};
use rusqlite::{OptionalExtension, types::Type};
use sha2::{Digest, Sha256};

impl Store {
    /// Hosted routing uses hashes only. The vault remains authoritative for
    /// authentication, even if a request started before an agent was revoked.
    pub(crate) fn active_token_hashes(&self) -> Result<BTreeSet<Vec<u8>>> {
        let hashes = rows(
            &self.db,
            "SELECT token_hash FROM agents WHERE revoked_at IS NULL",
            [],
            |r| r.get(0),
        )?;
        Ok(hashes.into_iter().collect())
    }

    pub fn authenticate(&mut self, token: &str) -> Result<Actor> {
        if !token
            .strip_prefix("lc_agent_")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(Error::Unauthorized);
        }
        let digest = Sha256::digest(token);
        let id = self
            .db
            .query_row(
                "UPDATE agents SET last_used_at=?
             WHERE token_hash=? AND revoked_at IS NULL RETURNING id",
                params![stamp(Utc::now()), &digest[..]],
                |r| r.get(0),
            )
            .optional()?
            .ok_or(Error::Unauthorized)?;
        Ok(Actor::Agent(id))
    }

    pub fn agents(&mut self, actor: &Actor) -> Result<Vec<Agent>> {
        owner(actor)?;
        rows(
            &self.db,
            "SELECT id,name,created_at,last_used_at,revoked_at FROM agents ORDER BY created_at DESC",
            [],
            |r| {
                Ok(Agent {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    created_at: r.get(2)?,
                    last_used_at: r.get(3)?,
                    revoked_at: r.get(4)?,
                })
            },
        )
    }

    pub fn create_agent(&mut self, actor: &Actor, name: &str) -> Result<(Agent, String)> {
        owner(actor)?;
        let name = name.trim();
        if looks_like_secret(name) {
            return Err(Error::Invalid("Do not store credentials in agent names"));
        }
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err(Error::Invalid(
                "Use an agent name of 1–80 printable characters",
            ));
        }
        let duplicate: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM agents WHERE name = ? COLLATE NOCASE AND revoked_at IS NULL)",
            [name], |row| row.get(0)
        )?;
        if duplicate {
            return Err(Error::Conflict("An active agent already uses this name"));
        }
        let agent = Agent {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            created_at: Utc::now(),
            last_used_at: None,
            revoked_at: None,
        };
        let mut random = [0_u8; 32];
        OsRng
            .try_fill_bytes(&mut random)
            .map_err(|_| Error::Internal)?;
        let token = format!("lc_agent_{}", hex::encode(random));
        let digest = Sha256::digest(&token);
        self.db.execute(
            "INSERT INTO agents(id,name,created_at,token_hash) VALUES(?,?,?,?)",
            params![agent.id, agent.name, stamp(agent.created_at), &digest[..]],
        )?;
        Ok((agent, token))
    }

    pub fn revoke_agent(&mut self, actor: &Actor, id: &str) -> Result<()> {
        owner(actor)?;
        let tx = self.db.savepoint()?;
        let now = stamp(Utc::now());
        if tx.execute(
            "UPDATE agents SET revoked_at=?,token_hash=NULL WHERE id=? AND revoked_at IS NULL",
            [&now, id],
        )? == 0
        {
            return Err(Error::NotFound);
        }
        tx.execute(
            "UPDATE grants SET revoked_at=? WHERE agent_id=? AND revoked_at IS NULL",
            [&now, id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn grants(&mut self, actor: &Actor) -> Result<Vec<Grant>> {
        owner(actor)?;
        rows(
            &self.db,
            "SELECT id, created_at, revoked_at, agent_id, dimension, key,
                    include_sensitive, expires_at
             FROM grants ORDER BY created_at DESC",
            [],
            |r| {
                Ok(Grant {
                    id: r.get(0)?,
                    created_at: r.get(1)?,
                    revoked_at: r.get(2)?,
                    input: GrantInput {
                        agent_id: r.get(3)?,
                        dimension: r.get(4)?,
                        key: r.get(5)?,
                        include_sensitive: r.get(6)?,
                        expires_at: r.get(7)?,
                    },
                })
            },
        )
    }

    pub fn grant(&mut self, actor: &Actor, input: GrantInput) -> Result<Grant> {
        owner(actor)?;
        let tx = self.db.savepoint()?;
        let now = Utc::now();
        if let Some(t) = input.expires_at {
            validate_time(t)?;
            if t <= now {
                return Err(Error::Invalid("Grant expiry must be in the future"));
            }
        }
        let active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM agents WHERE id=? AND revoked_at IS NULL)",
            [&input.agent_id],
            |r| r.get(0),
        )?;
        if !active {
            return Err(Error::NotFound);
        }
        let parameter_id: Option<String> = if let Some(key) = &input.key {
            validate_target(&input.dimension, key)?;
            let (id, sensitive): (String, bool) = tx
                .query_row(
                    "SELECT p.id, r.sensitive FROM parameters p
                 JOIN revisions r ON r.parameter_id=p.id AND r.version=p.version
                 WHERE p.dimension=? AND p.key=?",
                    [&input.dimension, key],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or(Error::NotFound)?;
            if sensitive && !input.include_sensitive {
                return Err(Error::Invalid(
                    "Explicitly include sensitive data to share this parameter",
                ));
            }
            Some(id)
        } else {
            validate_path(&input.dimension)?;
            if !exists(&tx, &input.dimension)? {
                return Err(Error::NotFound);
            }
            None
        };
        let id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO grants(id,agent_id,dimension,key,parameter_id,include_sensitive,created_at,expires_at)
             VALUES(?,?,?,?,?,?,?,?)",
            params![id, input.agent_id, input.dimension, input.key, parameter_id,
                input.include_sensitive, stamp(now), input.expires_at.map(stamp)])?;
        tx.commit()?;
        Ok(Grant {
            id,
            created_at: now,
            input,
            revoked_at: None,
        })
    }

    pub fn revoke_grant(&mut self, actor: &Actor, id: &str) -> Result<()> {
        owner(actor)?;
        if self.db.execute(
            "UPDATE grants SET revoked_at=? WHERE id=? AND revoked_at IS NULL",
            params![stamp(Utc::now()), id],
        )? == 0
        {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    /// Callers supply fixed action and outcome names, never paths, queries,
    /// user data, or credentials. PCP limits an entry to 100 opaque ids.
    pub fn audit(
        &mut self,
        actor: &Actor,
        channel: &str,
        action: &str,
        outcome: &str,
        object_ids: &[String],
        count: usize,
    ) -> Result<()> {
        let who = match actor {
            Actor::Agent(id) => id,
            Actor::Owner => "owner",
            Actor::Anonymous => "anonymous",
        };
        let ids = &object_ids[..object_ids.len().min(100)];
        if outcome != "ok" && !self.db.is_autocommit() {
            // Keep the unsuccessful audit entry, discarding any earlier
            // writes from this request.
            self.db.execute_batch("ROLLBACK TO request")?;
        }
        let inserted = self.db.execute(
            "INSERT INTO audit(at,actor,channel,action,outcome,object_ids,count)
            VALUES(?,?,?,?,?,?,?)",
            params![
                stamp(Utc::now()),
                who,
                channel,
                action,
                outcome,
                serde_json::to_string(ids).map_err(|_| Error::Internal)?,
                count
            ],
        )?;
        if inserted != 1 {
            return Err(Error::Internal);
        }
        self.audit_ok = Some(outcome == "ok");
        Ok(())
    }

    pub fn events(&mut self, actor: &Actor, limit: usize) -> Result<Vec<Event>> {
        owner(actor)?;
        rows(
            &self.db,
            "SELECT id,at,actor,channel,action,outcome,object_ids,count
            FROM audit ORDER BY id DESC LIMIT ?",
            [limit],
            |r| {
                Ok(Event {
                    id: r.get::<_, i64>(0)?.to_string(),
                    at: r.get(1)?,
                    actor: r.get(2)?,
                    channel: r.get(3)?,
                    action: r.get(4)?,
                    outcome: r.get(5)?,
                    object_ids: serde_json::from_str(&r.get::<_, String>(6)?).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(6, Type::Text, Box::new(e))
                    })?,
                    count: r.get(7)?,
                })
            },
        )
    }
}
