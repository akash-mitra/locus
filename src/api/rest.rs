use super::*;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    dimension: String,
    key: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Deletion {
    dimension: String,
    key: String,
    version: u64,
    id: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dimension {
    path: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    dimension: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LogQuery {
    limit: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewAgent {
    name: String,
}
#[derive(Deserialize)]
struct NewParameter {
    dimension: String,
    key: String,
    #[serde(flatten)]
    input: Input,
}
#[derive(Deserialize)]
struct NewGrant {
    parameter_id: Option<String>,
    #[serde(flatten)]
    input: GrantInput,
}
#[derive(Deserialize)]
struct Edit {
    version: u64,
    id: Option<String>,
    #[serde(flatten)]
    input: Input,
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    serde_json::from_slice(body).map_err(|_| {
        Error::Invalid("Invalid JSON body. Check required fields, types and RFC 3339 timestamps.")
    })
}

fn query<T: DeserializeOwned>(uri: &Uri) -> Result<T> {
    serde_urlencoded::from_str(uri.query().unwrap_or(""))
        .map_err(|_| Error::Invalid("Invalid query parameters"))
}

struct Output {
    response: Response,
    ids: Vec<String>,
    count: usize,
}
fn ok(value: impl Serialize, ids: Vec<String>, count: usize) -> Result<Output> {
    Ok(Output {
        response: Json(value).into_response(),
        ids,
        count,
    })
}
fn empty(ids: Vec<String>) -> Result<Output> {
    Ok(Output {
        response: StatusCode::NO_CONTENT.into_response(),
        ids,
        count: 1,
    })
}

fn one(p: Parameter) -> Result<Output> {
    ok(&p, vec![p.id.clone()], 1)
}

fn check_id(current: &Parameter, expected: Option<String>) -> Result<()> {
    if expected.is_some_and(|id| id != current.id) {
        return Err(Error::Conflict(
            "Parameter has been replaced. Refresh before trying again.",
        ));
    }
    Ok(())
}

pub(super) fn execute(
    db: &mut Store,
    actor: &Actor,
    method: &Method,
    uri: &Uri,
    body: &[u8],
) -> Result<Response> {
    let path = uri.path().strip_prefix("/api/v1/").ok_or(Error::NotFound)?;
    let (resource, id) = path
        .split_once('/')
        .map_or((path, None), |(r, i)| (r, Some(i)));
    let action = match (method, resource, id) {
        (&Method::GET, "dimensions", None) => "dimension.list",
        (&Method::POST, "dimensions", None) => "dimension.create",
        (&Method::DELETE, "dimensions", None) => "dimension.delete",
        (&Method::GET, "parameters", None) => "parameter.list",
        (&Method::GET, "parameter", None) => "parameter.read",
        (&Method::POST, "parameters", None) => "parameter.create",
        (&Method::PUT, "parameter", None) => "parameter.update",
        (&Method::DELETE, "parameter", None) => "parameter.delete",
        (&Method::GET, "history", None) => "parameter.history",
        (&Method::GET, "agents", None) => "agent.list",
        (&Method::POST, "agents", None) => "agent.create",
        (&Method::DELETE, "agents", Some(_)) => "agent.revoke",
        (&Method::GET, "grants", None) => "grant.list",
        (&Method::POST, "grants", None) => "grant.create",
        (&Method::DELETE, "grants", Some(_)) => "grant.revoke",
        (&Method::GET, "events", None) => "audit.list",
        _ => return Err(Error::NotFound),
    };
    let result = (|| {
        if !matches!(
            action,
            "dimension.list" | "parameter.list" | "parameter.read"
        ) && actor != &Actor::Owner
        {
            return Err(Error::Forbidden);
        }
        match action {
            "dimension.list" => {
                let rows = db.dimensions(actor)?;
                ok(&rows, vec![], rows.len())
            }
            "dimension.create" => {
                db.add_dimension(actor, &parse::<Dimension>(body)?.path)?;
                empty(vec![])
            }
            "dimension.delete" => {
                db.delete_dimension(actor, &query::<Dimension>(uri)?.path)?;
                empty(vec![])
            }
            "parameter.list" => {
                let rows = db.list(actor, query::<Filter>(uri)?.dimension.as_deref())?;
                ok(
                    &rows,
                    rows.iter().map(|p| p.id.clone()).collect(),
                    rows.len(),
                )
            }
            "parameter.read" => {
                let t: Target = query(uri)?;
                one(db.get(actor, &t.dimension, &t.key)?)
            }
            "parameter.create" => {
                let create: NewParameter = parse(body)?;
                one(db.create(actor, &create.dimension, &create.key, create.input)?)
            }
            "parameter.update" => {
                let t: Target = query(uri)?;
                let edit: Edit = parse(body)?;
                check_id(&db.get(actor, &t.dimension, &t.key)?, edit.id)?;
                one(db.update(actor, &t.dimension, &t.key, edit.version, edit.input)?)
            }
            "parameter.delete" => {
                let t: Deletion = query(uri)?;
                let current = db.get(actor, &t.dimension, &t.key)?;
                check_id(&current, t.id)?;
                db.delete(actor, &t.dimension, &t.key, t.version)?;
                empty(vec![current.id])
            }
            "parameter.history" => {
                let t: Target = query(uri)?;
                let rows = db.history(actor, &t.dimension, &t.key)?;
                ok(
                    &rows,
                    rows.first().map(|r| r.id.clone()).into_iter().collect(),
                    rows.len(),
                )
            }
            "agent.list" => {
                let rows = db.agents(actor)?;
                ok(&rows, vec![], rows.len())
            }
            "agent.create" => {
                let (agent, token) = db.create_agent(actor, &parse::<NewAgent>(body)?.name)?;
                ok(json!({"agent":agent,"token":token}), vec![agent.id], 1)
            }
            "agent.revoke" => {
                let id = id.ok_or(Error::NotFound)?;
                db.revoke_agent(actor, id)?;
                empty(vec![id.to_owned()])
            }
            "grant.list" => {
                let rows = db.grants(actor)?;
                ok(&rows, vec![], rows.len())
            }
            "grant.create" => {
                let requested: NewGrant = parse(body)?;
                if let Some(id) = requested.parameter_id {
                    let key = requested
                        .input
                        .key
                        .as_deref()
                        .ok_or(Error::Invalid("A parameter ID requires a key"))?;
                    let current = db.get(actor, &requested.input.dimension, key)?;
                    check_id(&current, Some(id))?;
                }
                let grant = db.grant(actor, requested.input)?;
                ok(&grant, vec![grant.id.clone()], 1)
            }
            "grant.revoke" => {
                let id = id.ok_or(Error::NotFound)?;
                db.revoke_grant(actor, id)?;
                empty(vec![id.to_owned()])
            }
            "audit.list" => {
                let limit = query::<LogQuery>(uri)?.limit.unwrap_or(100);
                if !(1..=1000).contains(&limit) {
                    return Err(Error::Invalid("Limit must be between 1 and 1000"));
                }
                let rows = db.events(actor, limit)?;
                ok(&rows, vec![], rows.len())
            }
            _ => Err(Error::NotFound),
        }
    })();
    let channel = if actor == &Actor::Owner {
        "management"
    } else {
        "rest"
    };
    match result {
        Ok(out) => {
            db.audit(actor, channel, action, "ok", &out.ids, out.count)?;
            Ok(out.response)
        }
        Err(err) => {
            let outcome = match err {
                Error::Invalid(_) => "invalid_input",
                Error::Conflict(_) => "conflict",
                Error::NotFound => "not_found",
                Error::Forbidden | Error::Unauthorized => "denied",
                _ => "internal",
            };
            db.audit(actor, channel, action, outcome, &[], 0)?;
            Err(err)
        }
    }
}
