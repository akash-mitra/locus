//! A tenant's encrypted SQLCipher file and its credential routing index are
//! committed as one PostgreSQL transaction. Call only from blocking workers.
use crate::{
    model::{Actor, Error, Result},
    store::Store,
};
use axum::response::Response;
use native_tls::{Certificate, TlsConnector};
use postgres::{
    Config, Transaction,
    config::{Host, SslMode},
};
use postgres_native_tls::MakeTlsConnector;
use r2d2::Pool;
use r2d2_postgres::PostgresConnectionManager;
use rand::{RngCore, rngs::OsRng};
use ring::hkdf;
use sha2::{Digest, Sha256};
use std::{env, fs, time::Duration};
use uuid::Uuid;

const MAX_VAULT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Default, serde::Serialize)]
pub struct Profile {
    pub name: Option<String>,
    pub picture: Option<String>,
}

#[derive(Clone)]
pub struct Storage {
    pool: Pool<PostgresConnectionManager<MakeTlsConnector>>,
    master: [u8; 32],
}

fn database_error(_: postgres::Error) -> Error {
    Error::Internal
}

impl Storage {
    pub fn new(url: &str, master: [u8; 32]) -> anyhow::Result<Self> {
        let mut config: Config = url.parse()?;
        let local_socket = config
            .get_hosts()
            .iter()
            .all(|host| matches!(host, Host::Unix(_)));
        if !local_socket || !config.get_hostaddrs().is_empty() {
            config.ssl_mode(SslMode::Require);
        }
        config.connect_timeout(Duration::from_secs(5));
        let mut tls = TlsConnector::builder();
        if let Some(path) = env::var_os("LOCUS_DATABASE_CA") {
            for certificate in Certificate::stack_from_pem(&fs::read(path)?)? {
                tls.add_root_certificate(certificate);
            }
        }
        let manager = PostgresConnectionManager::new(config, MakeTlsConnector::new(tls.build()?));
        let pool = Pool::builder()
            .max_size(8)
            .min_idle(Some(1))
            .connection_timeout(Duration::from_secs(5))
            .build(manager)?;
        let mut connection = pool.get()?;
        let mut tx = connection.transaction()?;
        // Multiple ECS tasks can start together. Serialize schema installation.
        tx.batch_execute("SELECT pg_advisory_xact_lock(670085287244841962)")?;
        tx.batch_execute(include_str!("schema.sql"))?;
        tx.commit()?;
        Ok(Self { pool, master })
    }

    fn key(&self, tenant: &str) -> Result<[u8; 32]> {
        let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, b"locus hosted vault v1");
        let prk = salt.extract(&self.master);
        let info = [tenant.as_bytes()];
        let mut key = [0; 32];
        prk.expand(&info, hkdf::HKDF_SHA256)
            .map_err(|_| Error::Internal)?
            .fill(&mut key)
            .map_err(|_| Error::Internal)?;
        Ok(key)
    }

    pub fn login(&self, subject: &str, profile: Profile) -> Result<String> {
        if subject.is_empty() || subject.len() > 255 {
            return Err(Error::Unauthorized);
        }
        let subject_hash = Sha256::digest(subject);
        let mut random = [0; 32];
        OsRng
            .try_fill_bytes(&mut random)
            .map_err(|_| Error::Internal)?;
        let token = hex::encode(random);
        let digest = Sha256::digest(&token);
        let mut connection = self.pool.get().map_err(|_| Error::Internal)?;
        let mut tx = connection.transaction().map_err(database_error)?;
        let tenant = tx
            .query_one(
                "INSERT INTO locus_tenants (id, subject_hash) VALUES ($1, $2)
             ON CONFLICT (subject_hash) DO UPDATE SET subject_hash = EXCLUDED.subject_hash
             RETURNING id",
                &[&Uuid::new_v4().to_string(), &&subject_hash[..]],
            )
            .map_err(database_error)?
            .get::<_, String>(0);
        tx.execute(
            "DELETE FROM locus_sessions WHERE digest IN (
                SELECT digest FROM locus_sessions WHERE expires_at <= clock_timestamp()
                ORDER BY expires_at LIMIT 100 FOR UPDATE SKIP LOCKED
             )",
            &[],
        )
        .map_err(database_error)?;
        tx.execute(
            "INSERT INTO locus_sessions (tenant_id, digest, expires_at, display_name, picture)
             VALUES ($1, $2, clock_timestamp() + interval '8 hours', $3, $4)",
            &[&tenant, &&digest[..], &profile.name, &profile.picture],
        )
        .map_err(database_error)?;
        tx.commit().map_err(database_error)?;
        Ok(token)
    }

    pub fn profile(&self, session: Option<[u8; 32]>) -> Result<Profile> {
        let digest = session.ok_or(Error::Unauthorized)?;
        let mut connection = self.pool.get().map_err(|_| Error::Internal)?;
        let row = connection
            .query_opt(
                "SELECT display_name, picture FROM locus_sessions
             WHERE digest = $1 AND expires_at > clock_timestamp()",
                &[&&digest[..]],
            )
            .map_err(database_error)?
            .ok_or(Error::Unauthorized)?;
        Ok(Profile {
            name: row.get(0),
            picture: row.get(1),
        })
    }

    pub fn request(
        &self,
        session: Option<[u8; 32]>,
        bearer: Option<&str>,
        logout: bool,
        run: impl FnOnce(&mut Store, Actor, Option<u64>) -> Result<Response>,
    ) -> Result<Response> {
        if logout && bearer.is_some() {
            return Err(Error::Forbidden);
        }
        let digest = match bearer {
            Some(token) if token.starts_with("lc_agent_") && token.len() == 73 => {
                Sha256::digest(token).into()
            }
            Some(_) => return Err(Error::Unauthorized),
            None => session.ok_or(Error::Unauthorized)?,
        };
        let mut connection = self.pool.get().map_err(|_| Error::Internal)?;
        let mut tx = connection.transaction().map_err(database_error)?;
        let (tenant, snapshot) = lock_vault(&mut tx, &digest, bearer.is_some())?;
        let dir = tempfile::tempdir().map_err(|_| Error::Internal)?;
        let path = dir
            .path()
            .canonicalize()
            .map_err(|_| Error::Internal)?
            .join("vault.db");
        if let Some(bytes) = snapshot {
            fs::write(&path, bytes).map_err(|_| Error::Internal)?;
        }
        let mut store = Store::open(&path, &self.key(&tenant)?)?;
        // Recheck credentials after locking: the initial lookup could have
        // observed a session or token that was revoked while waiting.
        let (actor, ttl) =
            match bearer {
                Some(token) => (store.authenticate(token)?, None),
                None => {
                    let row = tx.query_opt(
                    "SELECT floor(extract(epoch FROM expires_at - clock_timestamp()))::bigint
                     FROM locus_sessions WHERE digest = $1 AND tenant_id = $2",
                    &[&&digest[..], &tenant],
                ).map_err(database_error)?.ok_or(Error::Unauthorized)?;
                    let seconds: i64 = row.get(0);
                    if seconds <= 0 {
                        return Err(Error::Unauthorized);
                    }
                    (Actor::Owner, Some(seconds as u64))
                }
            };
        let previous = store.active_token_hashes()?;
        let result = run(&mut store, actor, ttl);
        // Store::audited preserves the denial record while rolling back writes.
        // Commit those records even when the API returns an error response.
        let current = store.active_token_hashes()?;
        drop(store);
        let bytes = fs::read(&path).map_err(|_| Error::Internal)?;
        if logout && result.is_ok() {
            tx.execute(
                "DELETE FROM locus_sessions WHERE digest = $1 AND tenant_id = $2",
                &[&&digest[..], &tenant],
            )
            .map_err(database_error)?;
            // Even a full vault must allow signing out. Discard only the
            // logout audit entry if it would exceed the snapshot quota.
            if bytes.len() > MAX_VAULT_BYTES {
                tx.commit().map_err(database_error)?;
                return result;
            }
        }
        if bytes.len() > MAX_VAULT_BYTES {
            return Err(Error::Conflict("This vault has reached its 8 MiB limit"));
        }
        tx.execute(
            "UPDATE locus_tenants SET vault = $1 WHERE id = $2",
            &[&bytes, &tenant],
        )
        .map_err(database_error)?;
        for hash in previous.difference(&current) {
            tx.execute(
                "DELETE FROM locus_agents WHERE digest = $1 AND tenant_id = $2",
                &[hash, &tenant],
            )
            .map_err(database_error)?;
        }
        for hash in current.difference(&previous) {
            tx.execute(
                "INSERT INTO locus_agents (digest, tenant_id) VALUES ($1, $2)",
                &[hash, &tenant],
            )
            .map_err(database_error)?;
        }
        tx.commit().map_err(database_error)?;
        result
    }
}

fn lock_vault(
    tx: &mut Transaction<'_>,
    digest: &[u8; 32],
    agent: bool,
) -> Result<(String, Option<Vec<u8>>)> {
    let query = if agent {
        "SELECT id, vault FROM locus_tenants
         WHERE id = (SELECT tenant_id FROM locus_agents WHERE digest = $1) FOR UPDATE"
    } else {
        "SELECT id, vault FROM locus_tenants
         WHERE id = (SELECT tenant_id FROM locus_sessions
                     WHERE digest = $1 AND expires_at > clock_timestamp()) FOR UPDATE"
    };
    let row = tx
        .query_opt(query, &[&&digest[..]])
        .map_err(database_error)?
        .ok_or(Error::Unauthorized)?;
    Ok((row.get(0), row.get(1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::StatusCode, response::IntoResponse};
    use std::thread;

    fn fixture() -> Storage {
        let url =
            env::var("LOCUS_TEST_DATABASE_URL").expect("Use a disposable PostgreSQL database");
        Storage::new(&url, [37; 32]).unwrap()
    }

    fn login(storage: &Storage, subject: &str) -> Option<[u8; 32]> {
        Some(Sha256::digest(storage.login(subject, Profile::default()).unwrap()).into())
    }

    fn empty() -> Response {
        StatusCode::NO_CONTENT.into_response()
    }

    #[test]
    #[ignore = "requires LOCUS_TEST_DATABASE_URL pointing at disposable PostgreSQL"]
    fn tenant_isolation_and_revocation() {
        let storage = fixture();
        let subject = Uuid::new_v4().to_string();
        let token = storage
            .login(
                &subject,
                Profile {
                    name: Some("Alex".into()),
                    picture: Some("https://lh3.googleusercontent.com/avatar".into()),
                },
            )
            .unwrap();
        let first = Some(Sha256::digest(token).into());
        let other = login(&storage, &Uuid::new_v4().to_string());
        let profile = storage.profile(first).unwrap();
        assert_eq!(profile.name.as_deref(), Some("Alex"));
        assert_eq!(
            profile.picture.as_deref(),
            Some("https://lh3.googleusercontent.com/avatar")
        );
        assert!(storage.profile(other).unwrap().name.is_none());
        let mut agent = None;
        storage
            .request(first, None, false, |store, actor, ttl| {
                assert_eq!(actor, Actor::Owner);
                assert!((1..=28800).contains(&ttl.unwrap()));
                store.add_dimension(&actor, "private")?;
                agent = Some(store.create_agent(&actor, "Planner")?);
                Ok(empty())
            })
            .unwrap();
        let (agent, token) = agent.unwrap();
        storage
            .request(other, None, false, |store, actor, _| {
                assert!(store.dimensions(&actor)?.is_empty());
                store.add_dimension(&actor, "other")?;
                Ok(empty())
            })
            .unwrap();

        let restarted = fixture();
        let second = login(&restarted, &subject);
        assert!(restarted.profile(second).unwrap().name.is_none());
        restarted
            .request(second, None, false, |store, actor, _| {
                assert_eq!(store.dimensions(&actor)?, ["private"]);
                Ok(empty())
            })
            .unwrap();
        restarted
            .request(other, Some(&token), false, |store, actor, ttl| {
                assert_eq!(actor, Actor::Agent(agent.id.clone()));
                assert!(ttl.is_none());
                assert!(store.dimensions(&actor)?.is_empty());
                Ok(empty())
            })
            .unwrap();
        for invalid in ["lc_owner_invalid", "lc_agent_invalid"] {
            assert!(matches!(
                restarted.request(first, Some(invalid), false, |_, _, _| unreachable!()),
                Err(Error::Unauthorized)
            ));
        }
        restarted
            .request(second, None, false, |store, actor, _| {
                store.revoke_agent(&actor, &agent.id)?;
                Ok(empty())
            })
            .unwrap();
        assert!(matches!(
            restarted.request(other, Some(&token), false, |_, _, _| unreachable!()),
            Err(Error::Unauthorized)
        ));
        assert!(
            restarted
                .request(first, None, true, |_, _, _| Err(Error::Internal))
                .is_err()
        );
        restarted
            .request(first, None, true, |_, _, _| Ok(empty()))
            .unwrap();
        assert!(matches!(restarted.profile(first), Err(Error::Unauthorized)));
        assert!(matches!(
            restarted.request(first, None, false, |_, _, _| unreachable!()),
            Err(Error::Unauthorized)
        ));

        let mut connection = restarted.pool.get().unwrap();
        let row = connection
            .query_one(
                "SELECT vault FROM locus_tenants WHERE subject_hash = $1",
                &[&&Sha256::digest(&subject)[..]],
            )
            .unwrap();
        let bytes: Vec<u8> = row.get(0);
        assert!(!bytes.starts_with(b"SQLite format 3"));
        assert!(!bytes.windows(7).any(|window| window == b"private"));
        connection
            .execute(
                "UPDATE locus_sessions SET expires_at = clock_timestamp() WHERE digest = $1",
                &[&&second.unwrap()[..]],
            )
            .unwrap();
        assert!(matches!(
            restarted.profile(second),
            Err(Error::Unauthorized)
        ));
        assert!(matches!(
            restarted.request(second, None, false, |_, _, _| unreachable!()),
            Err(Error::Unauthorized)
        ));
    }

    #[test]
    #[ignore = "requires LOCUS_TEST_DATABASE_URL pointing at disposable PostgreSQL"]
    fn revocation_wins_over_in_flight_authentication() {
        let storage = fixture();
        let session = login(&storage, &Uuid::new_v4().to_string());
        let mut agent = None;
        storage
            .request(session, None, false, |store, actor, _| {
                agent = Some(store.create_agent(&actor, "Planner")?);
                Ok(empty())
            })
            .unwrap();
        let (agent, token) = agent.unwrap();
        let mut observer = storage.pool.get().unwrap();
        thread::scope(|scope| {
            let mut pending = None;
            storage
                .request(session, None, false, |store, actor, _| {
                    store.revoke_agent(&actor, &agent.id)?;
                    pending = Some(scope.spawn(|| {
                        storage.request(None, Some(&token), false, |_, _, _| unreachable!())
                    }));
                    // Wait until the agent has resolved the old routing row and
                    // is blocked on the tenant row held by this transaction.
                    let deadline = std::time::Instant::now() + Duration::from_secs(5);
                    loop {
                        let row = observer
                            .query_one(
                                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
                          WHERE datname = current_database() AND wait_event_type = 'Lock'
                            AND query LIKE 'SELECT id, vault FROM locus_tenants%locus_agents%')",
                                &[],
                            )
                            .unwrap();
                        if row.get::<_, bool>(0) {
                            break;
                        }
                        assert!(std::time::Instant::now() < deadline);
                        thread::sleep(Duration::from_millis(10));
                    }
                    Ok(empty())
                })
                .unwrap();
            assert!(matches!(
                pending.unwrap().join().unwrap(),
                Err(Error::Unauthorized)
            ));
        });
    }

    #[test]
    #[ignore = "requires LOCUS_TEST_DATABASE_URL pointing at disposable PostgreSQL"]
    fn quota_preserves_existing_data_and_permits_logout() {
        let storage = fixture();
        let session = login(&storage, &Uuid::new_v4().to_string());
        let oversized = "a".repeat(MAX_VAULT_BYTES);
        let write = |store: &mut Store, actor: Actor, _: Option<u64>| {
            store.audit(&actor, "test", &oversized, "ok", &[], 0)?;
            Ok(empty())
        };
        assert!(matches!(
            storage.request(session, None, false, write),
            Err(Error::Conflict(_))
        ));
        storage
            .request(session, None, false, |store, actor, _| {
                assert!(store.events(&actor, 1)?.is_empty());
                Ok(empty())
            })
            .unwrap();
        storage.request(session, None, true, write).unwrap();
        assert!(matches!(
            storage.request(session, None, false, |_, _, _| unreachable!()),
            Err(Error::Unauthorized)
        ));
    }

    #[test]
    #[ignore = "requires LOCUS_TEST_DATABASE_URL pointing at disposable PostgreSQL"]
    fn concurrent_requests_commit_without_lost_updates() {
        let storage = fixture();
        let session = login(&storage, &Uuid::new_v4().to_string());
        thread::scope(|scope| {
            for name in ["first", "second", "third"] {
                let storage = &storage;
                scope.spawn(move || {
                    storage
                        .request(session, None, false, |store, actor, _| {
                            store.add_dimension(&actor, name)?;
                            Ok(empty())
                        })
                        .unwrap();
                });
            }
        });
        storage
            .request(session, None, false, |store, actor, _| {
                assert_eq!(store.dimensions(&actor)?, ["first", "second", "third"]);
                Ok(empty())
            })
            .unwrap();
    }
}
