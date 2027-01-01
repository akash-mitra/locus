//! Self-contained schemas for the fields this projection accepts and returns.
//! See docs/pcp.md for the upstream definitions and validation command.

use serde_json::{Value, json};

pub const READ: &str = "memory_read";
pub const LIST: &str = "memory_list";
pub const BRIEF: &str = "context_brief";

fn tool(name: &str, title: &str, description: &str, inputs: Value, output: Value) -> Value {
    json!({
        "name": name, "title": title, "description": description,
        "annotations": {
            "readOnlyHint": true, "destructiveHint": false,
            "idempotentHint": true, "openWorldHint": false
        },
        "inputSchema": {
            "type": "object", "properties": inputs, "additionalProperties": false
        },
        "outputSchema": output
    })
}

pub fn catalog() -> Value {
    let path = json!({
        "type": "string", "maxLength": 255,
        "pattern": "^[A-Za-z0-9_][A-Za-z0-9._-]{0,63}(/[A-Za-z0-9_][A-Za-z0-9._-]{0,63})*$"
    });
    let cursor = json!({"type": "string", "maxLength": 512});
    let instant = json!({"type": "string", "format": "date-time"});
    let mut metadata = json!({
        "id": {"type":"string"}, "title": {"type":"string"}, "updated": instant,
        "type": {"type":"string", "enum":["semantic"]},
        "sensitivity": {"type":"string", "enum":["normal","sensitive"]},
        "valid_from": instant, "valid_until": instant
    });
    let mut summary = json!({
        "type":"object", "required":["path","title","updated"], "properties": metadata
    });
    summary["properties"]["path"] = path.clone();
    metadata["recorded_at"] = instant;
    metadata["source"] = json!({"type":"object"});
    metadata["x_locus"] = json!({
        "type":"object",
        "properties":{"version":{"type":"integer"},"provenance":{"type":"string"}}
    });
    let read = tool(
        READ,
        "Read memory page",
        "Supply exactly one path (dimension/key) or id. Parse body as a JSON value. Only current values are available.",
        json!({"path": path, "id":{"type":"string"}, "revision":{"type":"string","description":"Pending revisions are unsupported."}}),
        json!({
            "type":"object", "required":["path","frontmatter","body"],
            "properties":{
                "path": path,
                "frontmatter":{"type":"object","properties":metadata,"required":["title","updated"]},
                "body":{"type":"string"}, "pending_revisions":{"type":"integer","minimum":0}
            }
        }),
    );
    let list = tool(
        LIST,
        "List memory pages",
        "List shared parameter summaries by path. Include the trailing slash in a prefix to select a dimension and its descendants.",
        json!({
            "prefix":{"type":"string","maxLength":255},
            "partition":{"type":"string","pattern":"^[a-z0-9][a-z0-9_-]{0,63}$"},
            "include_archived":{"type":"boolean","default":false},
            "include_stale":{"type":"boolean","default":true},
            "include_review":{"type":"array","items":{"type":"string","enum":["proposed","rejected"]}},
            "type":{"type":"string","enum":["episodic","semantic","procedural"]},
            "limit":{"type":"integer","minimum":1,"maximum":100,"default":50}, "cursor":cursor
        }),
        json!({
            "type":"object","required":["pages"],
            "properties":{"pages":{"type":"array","items":summary},"next_cursor":cursor}
        }),
    );
    summary["properties"]["excerpt"] = json!({"type":"string"});
    let brief = tool(
        BRIEF,
        "Get context brief",
        "Start here for a compact overview of shared personal context. Focus prioritizes literal matches in paths.",
        json!({"focus":{"type":"string","maxLength":2000},"token_budget":{"type":"integer","minimum":200,"maximum":50000}}),
        json!({
            "type":"object","required":["kind","profile_type","memory","omitted"],
            "properties":{
                "kind":{"type":"string","enum":["personal"]},
                "profile_type":{"type":"string","enum":["none"]},
                "memory":{"type":"array","items":summary},
                "omitted":{"type":"array","items":{"type":"string"}}, "truncated":{"type":"boolean"}
            }
        }),
    );
    json!({"tools":[brief, list, read]})
}
