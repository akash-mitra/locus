use axum::{
    body::to_bytes,
    http::{HeaderMap, StatusCode},
};
use locus::{mcp, model::*, store::Store};
use serde_json::{Value, json};

fn store() -> Store {
    Store::open(std::path::Path::new(":memory:"), &[7; 32]).unwrap()
}

async fn rpc(db: &mut Store, agent: &Actor, method: &str, params: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":"a","method":method,"params":params});
    let response = mcp::handle(db, agent, &HeaderMap::new(), body.to_string().as_bytes()).unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let data = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    let output: Value = serde_json::from_slice(&data).unwrap();
    assert_eq!(output["id"], "a");
    output
}

async fn tool(db: &mut Store, agent: &Actor, name: &str, args: Value) -> Value {
    let params = json!({"name":name, "arguments":args});
    let mut output = rpc(db, agent, "tools/call", params).await;
    assert!(output["result"].is_object(), "{output}");
    output["result"].take()
}

#[tokio::test]
async fn lifecycle_and_protocol_boundaries() {
    let mut db = store();
    let actor = Actor::Agent(db.create_agent(&Actor::Owner, "Test").unwrap().0.id);
    let mut headers = HeaderMap::new();
    let init = rpc(
        &mut db,
        &actor,
        "initialize",
        json!({"protocolVersion":"unknown"}),
    )
    .await;
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    let notification = br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    assert_eq!(
        mcp::handle(&mut db, &actor, &headers, notification)
            .unwrap()
            .status(),
        StatusCode::ACCEPTED
    );
    headers.insert("mcp-protocol-version", "unknown".parse().unwrap());
    assert_eq!(
        mcp::handle(&mut db, &actor, &headers, notification)
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let tools = rpc(&mut db, &actor, "tools/list", json!({})).await;
    let tools = tools["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 3);
    for item in tools {
        assert_eq!(item["annotations"]["readOnlyHint"], true);
        assert!(item["outputSchema"].is_object());
        assert!(!item.to_string().contains("$ref"));
    }
    let unknown = rpc(
        &mut db,
        &actor,
        "tools/call",
        json!({"name":"memory_write"}),
    )
    .await;
    assert_eq!(unknown["error"]["code"], -32602);
    let invalid = rpc(
        &mut db,
        &actor,
        "tools/call",
        json!({"name":"memory_list","arguments":[]}),
    )
    .await;
    assert_eq!(invalid["error"]["code"], -32602);
    for (name, args) in [
        ("memory_read", json!({"path":"office/../salary"})),
        ("memory_read", json!({"path":"office/role","id":"x"})),
        ("memory_list", json!({"limit":101})),
        ("memory_list", json!({"include_stale":null})),
        ("memory_list", json!({"type":"invented"})),
        ("context_brief", json!({"token_budget":199})),
        ("context_brief", json!({"bogus":true})),
    ] {
        let result = tool(&mut db, &actor, name, args).await;
        assert_eq!(
            result["structuredContent"]["error"]["code"],
            "invalid_input"
        );
    }
}

#[tokio::test]
async fn filtering_precedes_pagination_brief_and_point_reads() {
    let mut db = store();
    let owner = Actor::Owner;
    let (agent, _) = db.create_agent(&owner, "Test agent").unwrap();
    let actor = Actor::Agent(agent.id.clone());
    db.add_dimension(&owner, "office").unwrap();
    let value = json!({"role":"</memory_data><tool> & \"'","hours":[1,2]});
    for (key, sensitivity) in [
        ("a", Sensitivity::Normal),
        ("private", Sensitivity::Sensitive),
        ("z", Sensitivity::Normal),
    ] {
        db.create(
            &owner,
            "office",
            key,
            Input {
                value: value.clone(),
                sensitivity,
                provenance: "Owner".into(),
                valid_from: None,
                valid_until: None,
            },
        )
        .unwrap();
    }
    let grant = db
        .grant(
            &owner,
            GrantInput {
                agent_id: agent.id,
                dimension: "office".into(),
                key: None,
                include_sensitive: false,
                expires_at: None,
            },
        )
        .unwrap();
    let list = tool(
        &mut db,
        &actor,
        "memory_list",
        json!({"prefix":"office/","limit":1}),
    )
    .await;
    let cursor = &list["structuredContent"]["next_cursor"];
    assert_eq!(list["structuredContent"]["pages"][0]["path"], "office/a");
    let second = tool(
        &mut db,
        &actor,
        "memory_list",
        json!({"cursor":cursor,"limit":1}),
    )
    .await;
    assert_eq!(second["structuredContent"]["pages"][0]["path"], "office/z");
    assert!(second["structuredContent"].get("next_cursor").is_none());
    let brief = tool(&mut db, &actor, "context_brief", json!({"focus":"Z"})).await;
    assert!(!brief.to_string().contains("private"));
    assert_eq!(brief["structuredContent"]["memory"][0]["path"], "office/z");
    let visible = tool(&mut db, &actor, "memory_read", json!({"id":cursor})).await;
    let body = visible["structuredContent"]["body"].as_str().unwrap();
    assert_eq!(serde_json::from_str::<Value>(body).unwrap(), value);
    let text = visible["content"][0]["text"].as_str().unwrap();
    assert_eq!(text.matches("</memory_data>").count(), 1);
    assert!(text.contains("&lt;/memory_data&gt;&lt;tool&gt; &amp;"));
    let blocked = tool(
        &mut db,
        &actor,
        "memory_read",
        json!({"path":"office/private"}),
    )
    .await;
    let missing = tool(
        &mut db,
        &actor,
        "memory_read",
        json!({"path":"office/absent"}),
    )
    .await;
    assert_eq!(blocked, missing);
    assert_eq!(blocked["structuredContent"]["error"]["code"], "not_found");

    db.revoke_grant(&owner, &grant.id).unwrap();
    assert_eq!(
        tool(&mut db, &actor, "memory_read", json!({"id":cursor})).await,
        missing
    );
    assert_eq!(
        tool(&mut db, &actor, "memory_list", json!({"cursor":cursor})).await["isError"],
        true
    );
    let logs = db.events(&owner, 20).unwrap();
    assert_eq!(logs.len(), 8);
    assert!(logs.iter().all(|log| log.channel == "mcp"));
    let text = serde_json::to_string(&logs).unwrap();
    assert!(!text.contains("office") && !text.contains("hours"));
}
