use super::*;
use chrono::Duration;
use serde_json::json;

const OWNER: Actor = Actor::Owner;
const NORMAL: Sensitivity = Sensitivity::Normal;
const SENSITIVE: Sensitivity = Sensitivity::Sensitive;

fn fresh() -> Store {
    Store::open(Path::new(":memory:"), &[55; 32]).unwrap()
}

fn value(sensitivity: Sensitivity) -> Input {
    Input {
        value: json!({"payments":[3.5,null,true,"private-marker"]}),
        provenance: "Example".into(),
        sensitivity,
        valid_from: None,
        valid_until: None,
    }
}

fn read_access(agent: &Agent, dimension: &str, key: Option<&str>) -> GrantInput {
    GrantInput {
        agent_id: agent.id.clone(),
        dimension: dimension.into(),
        key: key.map(str::to_owned),
        include_sensitive: false,
        expires_at: None,
    }
}

#[test]
fn encrypted_restart_rejects_wrong_key_and_retains_typed_history() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vault");
    let key = [81; 32];
    let mut s = Store::open(&path, &key).unwrap();
    s.add_dimension(&OWNER, "private-branch/accounts").unwrap();
    let id = s
        .create(&OWNER, "private-branch", "account", value(NORMAL))
        .unwrap()
        .id;
    let mut update = value(SENSITIVE);
    update.value = json!(42);
    s.update(&OWNER, "private-branch", "account", 1, update)
        .unwrap();
    let (agent, token) = s.create_agent(&OWNER, "Tool").unwrap();
    let actor = s.authenticate(&token).unwrap();
    assert_eq!(actor, Actor::Agent(agent.id));
    let hash: Vec<u8> =
        s.db.query_row("SELECT token_hash FROM agents", [], |r| r.get(0))
            .unwrap();
    use sha2::{Digest, Sha256};
    assert_eq!(&hash, &Sha256::digest(&token)[..]);
    s.audit(
        &actor,
        "mcp",
        "memory_read",
        "ok",
        std::slice::from_ref(&id),
        1,
    )
    .unwrap();
    drop(s);
    let bytes = std::fs::read(&path).unwrap();
    assert!(!bytes.starts_with(b"SQLite format"));
    let text = String::from_utf8_lossy(&bytes);
    for needle in [
        &token[..],
        "private-branch",
        "private-marker",
        "memory_read",
    ] {
        assert!(!text.contains(needle));
    }
    assert!(Store::open(&path, &[90; 32]).is_err());
    let mut s = Store::open(&path, &key).unwrap();
    let h = s.history(&OWNER, "private-branch", "account").unwrap();
    assert_eq!(h.len(), 2);
    assert_eq!(h[0].id, h[1].id);
    assert_eq!(h[0].created_at, h[1].created_at);
    assert_eq!(h[0].input.value, json!(42));
    assert_eq!(h[1].input.value, value(NORMAL).value);
    let logs = s.events(&OWNER, 1).unwrap();
    assert_eq!(logs[0].object_ids, vec![id]);
    assert!(
        !serde_json::to_string(&logs)
            .unwrap()
            .contains("private-branch")
    );
    assert_eq!(s.authenticate(&token).unwrap(), actor);
}

#[test]
fn visibility_is_literal_bound_to_one_grant_and_checked_on_every_read() {
    let mut s = fresh();
    for path in ["a_b/nested", "axb", "a_b2", "a_b/empty", "a_b/private"] {
        s.add_dimension(&OWNER, path).unwrap();
    }
    for path in ["a_b", "a_b/nested", "axb", "a_b2"] {
        s.create(&OWNER, path, "key", value(NORMAL)).unwrap();
    }
    s.create(&OWNER, "a_b/private", "key", value(SENSITIVE))
        .unwrap();
    let (agent, token) = s.create_agent(&OWNER, "Tool").unwrap();
    let actor = s.authenticate(&token).unwrap();
    assert!(s.dimensions(&actor).unwrap().is_empty());
    assert!(s.list(&actor, None).unwrap().is_empty());
    assert!(matches!(s.get(&actor, "a_b", "key"), Err(Error::NotFound)));
    let g = s.grant(&OWNER, read_access(&agent, "a_b", None)).unwrap();
    assert_eq!(s.dimensions(&actor).unwrap(), ["a_b", "a_b/nested"]);
    assert_eq!(s.list(&actor, None).unwrap().len(), 2);
    assert!(matches!(
        s.get(&actor, "a_b/private", "key"),
        Err(Error::NotFound)
    ));
    let mut extra = read_access(&agent, "a_b/private", Some("key"));
    assert!(s.grant(&OWNER, extra.clone()).is_err());
    extra.include_sensitive = true;
    let g2 = s.grant(&OWNER, extra).unwrap();
    assert_eq!(s.list(&actor, Some("a_b")).unwrap().len(), 3);
    s.update(&OWNER, "a_b", "key", 1, value(SENSITIVE)).unwrap();
    // A sensitive permission on a different grant cannot combine with this one.
    assert!(matches!(s.get(&actor, "a_b", "key"), Err(Error::NotFound)));
    s.revoke_grant(&OWNER, &g.id).unwrap();
    assert_eq!(s.dimensions(&actor).unwrap(), ["a_b", "a_b/private"]);
    assert!(s.get(&actor, "a_b/private", "key").is_ok());
    s.revoke_grant(&OWNER, &g2.id).unwrap();
    assert!(s.list(&actor, None).unwrap().is_empty());
}

#[test]
fn validity_expiry_and_revocation_hide_keys_and_dimensions() {
    let mut s = fresh();
    s.add_dimension(&OWNER, "health").unwrap();
    let (agent, token) = s.create_agent(&OWNER, "Tool").unwrap();
    let actor = s.authenticate(&token).unwrap();
    let now = Utc::now();
    let mut grant = read_access(&agent, "health", None);
    grant.expires_at = Some(now);
    assert!(s.grant(&OWNER, grant.clone()).is_err());
    grant.expires_at = Some(now + Duration::hours(1));
    s.grant(&OWNER, grant.clone()).unwrap();
    let mut input = value(NORMAL);
    input.valid_from = Some(now + Duration::hours(1));
    s.create(&OWNER, "health", "test", input.clone()).unwrap();
    input.valid_from = None;
    input.valid_until = Some(now);
    s.create(&OWNER, "health", "old", input).unwrap();
    assert_eq!(s.list(&OWNER, None).unwrap().len(), 2);
    assert!(s.dimensions(&actor).unwrap().is_empty());
    assert!(s.list(&actor, None).unwrap().is_empty());
    assert!(matches!(
        s.get(&actor, "health", "test"),
        Err(Error::NotFound)
    ));
    s.update(&OWNER, "health", "test", 1, value(NORMAL))
        .unwrap();
    assert_eq!(s.list(&actor, None).unwrap().len(), 1);
    // Advance the grant to a known elapsed timestamp without relying on sleeps.
    s.db.execute("UPDATE grants SET expires_at=?", [stamp(now)])
        .unwrap();
    assert!(s.list(&actor, None).unwrap().is_empty());
    assert!(s.dimensions(&actor).unwrap().is_empty());
    assert!(matches!(
        s.get(&actor, "health", "test"),
        Err(Error::NotFound)
    ));
    s.grant(&OWNER, grant.clone()).unwrap();
    s.revoke_agent(&OWNER, &agent.id).unwrap();
    assert!(matches!(s.authenticate(&token), Err(Error::Unauthorized)));
    assert!(s.list(&actor, None).unwrap().is_empty());
    assert!(s.grant(&OWNER, grant).is_err());
    assert!(
        s.grants(&OWNER)
            .unwrap()
            .iter()
            .all(|g| g.revoked_at.is_some())
    );
}

#[test]
fn conflicts_and_reused_paths_do_not_widen_grants() {
    let mut s = fresh();
    s.add_dimension(&OWNER, "home/car").unwrap();
    assert!(s.delete_dimension(&OWNER, "home").is_err());
    let p = s.create(&OWNER, "home/car", "year", value(NORMAL)).unwrap();
    let (agent, token) = s.create_agent(&OWNER, "Tool").unwrap();
    let actor = s.authenticate(&token).unwrap();
    s.grant(&OWNER, read_access(&agent, "home/car", Some("year")))
        .unwrap();
    assert!(s.get(&actor, "home/car", "year").is_ok());
    assert!(s.delete_dimension(&OWNER, "home/car").is_err());
    assert!(matches!(
        s.create(&OWNER, "home/car", "year", value(NORMAL)),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        s.update(&OWNER, "home/car", "year", 2, value(NORMAL)),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        s.delete(&OWNER, "home/car", "year", 0),
        Err(Error::Conflict(_))
    ));
    assert_eq!(s.history(&OWNER, "home/car", "year").unwrap().len(), 1);
    s.delete(&OWNER, "home/car", "year", 1).unwrap();
    assert_eq!(
        s.db.query_row("SELECT count(*) FROM revisions", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    let p2 = s.create(&OWNER, "home/car", "year", value(NORMAL)).unwrap();
    assert_ne!(p.id, p2.id);
    assert!(s.list(&actor, None).unwrap().is_empty());
    s.grant(&OWNER, read_access(&agent, "home/car", None))
        .unwrap();
    s.delete(&OWNER, "home/car", "year", 1).unwrap();
    s.delete_dimension(&OWNER, "home/car").unwrap();
    s.add_dimension(&OWNER, "home/car").unwrap();
    s.create(&OWNER, "home/car", "year", value(NORMAL)).unwrap();
    assert!(s.list(&actor, None).unwrap().is_empty());
}

#[test]
fn validation_and_owner_only_actions() {
    let mut s = fresh();
    for path in [
        "", "a/", "/a", "a//b", "a/..", "a/%", "A", "a/_x", "a/\0x", "a/☀",
    ] {
        assert!(s.add_dimension(&OWNER, path).is_err());
    }
    s.add_dimension(&OWNER, "work").unwrap();
    let mut input = value(NORMAL);
    input.value = json!([{"API_KEY":"test"}]);
    assert!(s.create(&OWNER, "work", "test", input).is_err());
    assert!(
        s.create(&OWNER, "work", "db-password", value(NORMAL))
            .is_err()
    );
    let mut input = value(NORMAL);
    input.valid_from = Some(Utc::now());
    input.valid_until = input.valid_from;
    assert!(s.create(&OWNER, "work", "test", input).is_err());
    let (agent, token) = s.create_agent(&OWNER, "Tool").unwrap();
    let actor = s.authenticate(&token).unwrap();
    let mut input = value(NORMAL);
    input.provenance = token.clone();
    assert!(s.create(&OWNER, "work", "test", input).is_err());
    let mut input = value(NORMAL);
    input.value = json!({"some":[{"nested":token}]});
    assert!(s.create(&OWNER, "work", "test", input).is_err());
    assert!(s.create_agent(&OWNER, &token).is_err());
    assert!(matches!(
        s.create_agent(&OWNER, "tool"),
        Err(Error::Conflict(_))
    ));
    s.grant(&OWNER, read_access(&agent, "work", None)).unwrap();
    s.create(&OWNER, "work", "test", value(NORMAL)).unwrap();
    for who in [&actor, &Actor::Anonymous] {
        assert!(s.history(who, "work", "test").is_err());
        assert!(s.add_dimension(who, "other").is_err());
        assert!(s.delete_dimension(who, "work").is_err());
        assert!(s.create(who, "work", "new", value(NORMAL)).is_err());
        assert!(s.update(who, "work", "test", 1, value(NORMAL)).is_err());
        assert!(s.delete(who, "work", "test", 1).is_err());
        assert!(s.grant(who, read_access(&agent, "work", None)).is_err());
        assert!(s.create_agent(who, "Another").is_err());
        assert!(s.revoke_agent(who, &agent.id).is_err());
        assert!(s.agents(who).is_err());
        assert!(s.grants(who).is_err());
        assert!(s.events(who, 10).is_err());
    }
    assert!(s.list(&Actor::Anonymous, None).is_err());
}

#[test]
fn mutations_commit_only_with_matching_successful_audit() {
    let mut s = fresh();
    let absent = s.audited(|db| db.add_dimension(&OWNER, "should-rollback"));
    assert!(matches!(absent, Err(Error::Internal)));
    assert!(s.dimensions(&OWNER).unwrap().is_empty());
    let denied = s.audited(|db| -> Result<()> {
        db.add_dimension(&OWNER, "also-rollback")?;
        db.audit(&OWNER, "management", "dimension.create", "denied", &[], 0)?;
        Err(Error::Forbidden)
    });
    assert!(matches!(denied, Err(Error::Forbidden)));
    assert!(s.dimensions(&OWNER).unwrap().is_empty());
    assert_eq!(s.events(&OWNER, 10).unwrap()[0].outcome, "denied");
    s.audited(|db| {
        db.add_dimension(&OWNER, "home")?;
        db.audit(&OWNER, "management", "dimension.create", "ok", &[], 1)
    })
    .unwrap();
    assert_eq!(s.dimensions(&OWNER).unwrap(), ["home"]);
    s.db.execute_batch(
        "CREATE TEMP TRIGGER no_audit BEFORE INSERT ON audit
            BEGIN SELECT RAISE(ABORT,'disk full'); END;",
    )
    .unwrap();
    let failed = s.audited(|db| {
        db.delete_dimension(&OWNER, "home")?;
        db.audit(&OWNER, "management", "dimension.delete", "ok", &[], 1)
    });
    assert!(matches!(failed, Err(Error::Storage(_))));
    assert_eq!(s.dimensions(&OWNER).unwrap(), ["home"]);
    assert_eq!(s.events(&OWNER, 10).unwrap().len(), 2);
}
