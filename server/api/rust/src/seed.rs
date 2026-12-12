//! The demo workspace a dev server seeds on its first start ("Fieldline Logistics"):
//! six APIs with saved requests, environments with OpenBao-encrypted secrets and
//! mock servers. A port of internal/seed/seed.go. The rows, their order and the
//! texts are the same as the Go code's, and so is the rule that the whole seed is
//! one transaction. The saved requests of the other APIs come from the syncer the
//! caller passes in (the Go code's api.SyncRequests), as they do in Go.

use std::collections::HashMap;

use anyhow::{Context, Result};
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};

use crate::spec::{self, Spec};

/// The demo workspace's slug. A database that has it, or the demo from before the
/// rename (acme-payments), is not seeded again.
pub const SLUG: &str = "fieldline-logistics";
const LEGACY_SLUG: &str = "acme-payments";

/// The Shipments API's document. Go embeds internal/seed/specs/shipments.yaml; this
/// copy lives in the Rust crate so the release image's Rust stage has it. The Go
/// export test fails when the two differ.
const SHIPMENTS_YAML: &[u8] = include_bytes!("../fixtures/seed/shipments.yaml");

/// Encrypts a secret for storage (OpenBao Transit in production).
pub trait Encrypter: Sync {
    fn encrypt<'a>(&'a self, key: &'a str, plaintext: &'a str) -> BoxFuture<'a, Result<String>>;
}

impl Encrypter for crate::bao::Client {
    fn encrypt<'a>(&'a self, key: &'a str, plaintext: &'a str) -> BoxFuture<'a, Result<String>> {
        Box::pin(async move { crate::bao::Client::encrypt(self, key, plaintext).await })
    }
}

/// Saves the saved requests of an API from its document (Go: api.SyncRequests).
///
/// TEMPORARY: the real api.SyncRequests port is tracked in #783. Until it lands,
/// the tests pass a stand-in and the seed writes no saved requests of its own.
/// url_prefix is the variable the request URLs start with, "{{base_url}}" for the
/// Shipments API.
pub trait Syncer: Sync {
    fn sync<'a>(
        &'a self,
        conn: &'a mut PgConnection,
        ws: &'a str,
        api_id: &'a str,
        doc: &'a Value,
        url_prefix: &'a str,
    ) -> BoxFuture<'a, Result<()>>;
}

/// One API of the demo, as the seed writes it.
pub struct Api {
    pub name: &'static str,
    pub slug: &'static str,
    pub desc: &'static str,
    pub owner: &'static str,
    pub status: &'static str,
    pub version: &'static str,
    /// The variable the API's URLs are written with (Go: the varName, or base_url).
    pub url_prefix: String,
    pub draft: Spec,
    pub published: Option<Spec>,
}

/// The six APIs in the order the seed writes them. The Shipments API is first
/// and has unpublished changes.
pub fn catalog() -> Result<Vec<Api>> {
    let published = parse_doc(SHIPMENTS_YAML).context("shipments spec")?;
    let mut draft = parse_doc(SHIPMENTS_YAML).context("shipments spec")?;
    add_draft_changes(draft.root_mut());
    let mut out = vec![Api {
        name: "Shipments API",
        slug: "shipments-api",
        desc: "Book shipments, print labels and schedule pickups",
        owner: "Shipping",
        status: "published",
        version: "v2.4.0",
        url_prefix: "{{base_url}}".into(),
        draft,
        published: Some(published),
    }];
    let others = [
        (
            "Tracking API",
            "tracking-api",
            "Shipment status and scan events",
            "Platform",
            "published",
            "v1.9.2",
            "tracking_url",
            tracking_ops(),
        ),
        (
            "Notifications",
            "notifications",
            "Delivery emails, SMS and push",
            "Customer care",
            "published",
            "v3.1.0",
            "notifications_url",
            notification_ops(),
        ),
        (
            "Webhooks",
            "webhooks",
            "Event subscriptions and delivery logs",
            "Shipping",
            "published",
            "v2.0.0",
            "webhooks_url",
            webhook_ops(),
        ),
        (
            "Warehouse API",
            "warehouse-api",
            "Stock levels and pick lists",
            "Fulfilment",
            "draft",
            "v0.7.0",
            "warehouse_url",
            warehouse_ops(),
        ),
        (
            "Reports API",
            "reports-api",
            "CSV and scheduled delivery reports",
            "Operations",
            "deprecated",
            "v1.0.3",
            "reports_url",
            report_ops(),
        ),
    ];
    for (name, slug, desc, owner, status, version, var, ops) in others {
        let doc = build(name, version, "https://api.fieldline.example", &ops);
        let published = (status != "draft").then(|| doc.clone());
        out.push(Api {
            name,
            slug,
            desc,
            owner,
            status,
            version,
            url_prefix: format!("{{{{{var}}}}}"),
            draft: doc,
            published,
        });
    }
    Ok(out)
}

/// Makes the demo workspace unless the database has it, with the instance admins
/// (owners) invited as owners. Everything is written in one transaction.
pub async fn run(
    pool: &PgPool,
    enc: &dyn Encrypter,
    public_url: &str,
    owners: &[String],
    sync: &dyn Syncer,
) -> Result<()> {
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM workspaces WHERE slug IN ($1, $2))")
            .bind(SLUG)
            .bind(LEGACY_SLUG)
            .fetch_one(pool)
            .await
            .context("check for the demo workspace")?;
    if exists {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    let ws: String = sqlx::query_scalar(
        "INSERT INTO workspaces (name, slug, auto_join) VALUES ('Fieldline Logistics', $1, false) RETURNING id::text",
    )
    .bind(SLUG)
    .fetch_one(&mut *tx)
    .await?;
    for email in owners {
        sqlx::query(
            "INSERT INTO invites (workspace_id, email, role) VALUES ($1::uuid, lower($2), 'owner')
             ON CONFLICT (workspace_id, email) DO NOTHING",
        )
        .bind(&ws)
        .bind(email)
        .execute(&mut *tx)
        .await?;
    }

    // --- APIs: the Shipments API first, then the rest of the catalog ---
    let mut ids: HashMap<&'static str, String> = HashMap::new();
    for api in catalog()? {
        let published = api.published.as_ref();
        let id = insert_api(&mut tx, &ws, &api, published).await?;
        let sync_doc = published.unwrap_or(&api.draft);
        sync.sync(&mut tx, &ws, &id, sync_doc.root(), &api.url_prefix)
            .await?;
        if api.slug == "shipments-api" {
            customize_create_shipment(&mut tx, &id).await?;
        }
        ids.insert(api.slug, id);
    }

    // --- mock servers ---
    for (api, name, slug, enabled, latency) in [
        (
            "shipments-api",
            "Shipments sandbox",
            "shipments-sandbox",
            true,
            120_i64,
        ),
        ("tracking-api", "Tracking local", "tracking-local", true, 40),
        ("webhooks", "Webhooks replay", "webhooks-replay", false, 0),
    ] {
        sqlx::query(
            "INSERT INTO mock_servers (workspace_id, api_id, name, slug, enabled, latency_ms) VALUES ($1::uuid,$2::uuid,$3,$4,$5,$6)",
        )
        .bind(&ws)
        .bind(&ids[api])
        .bind(name)
        .bind(slug)
        .bind(enabled)
        .bind(latency)
        .execute(&mut *tx)
        .await?;
    }

    // --- environments; secrets are encrypted before they are stored ---
    let mock = |slug: &str| format!("{public_url}/mock/{slug}");
    let shipments_mock = mock("shipments-sandbox");
    let tracking_mock = mock("tracking-local");
    let webhooks_mock = mock("webhooks-replay");
    let fieldline = "https://api.fieldline.example";
    let envs: Vec<EnvPlan> = vec![
        (
            "Production",
            "#52C41A",
            false,
            vec![
                ("base_url", &shipments_mock, "default"),
                ("tracking_url", &tracking_mock, "default"),
                ("webhooks_url", &webhooks_mock, "default"),
                ("notifications_url", fieldline, "default"),
                ("warehouse_url", fieldline, "default"),
                ("reports_url", fieldline, "default"),
                ("secret_key", "demo-live-secret-not-a-real-key", "secret"),
                ("location_id", "loc_Rtd01", "default"),
                ("webhook_secret", "demo-webhook-secret-not-real", "secret"),
                ("timeout_ms", "30000", "default"),
            ],
        ),
        (
            "Staging",
            "#FAAD14",
            false,
            vec![
                ("base_url", &shipments_mock, "default"),
                ("tracking_url", &tracking_mock, "default"),
                ("secret_key", "demo-staging-secret-not-a-real-key", "secret"),
                ("location_id", "loc_Stg01", "default"),
            ],
        ),
        (
            "Local",
            "#BFBFBF",
            false,
            vec![
                ("base_url", "http://localhost:4010", "default"),
                ("tracking_url", "http://localhost:4011", "default"),
                ("secret_key", "demo-local-secret", "secret"),
                ("location_id", "loc_Local01", "default"),
            ],
        ),
        (
            "Globals",
            "#BFBFBF",
            true,
            vec![("fieldline_version", "2026-10-01", "default")],
        ),
    ];
    for (i, (name, color, global, vars)) in envs.into_iter().enumerate() {
        let env_id: String = sqlx::query_scalar(
            "INSERT INTO environments (workspace_id, name, color, is_global, sort) VALUES ($1::uuid,$2,$3,$4,$5) RETURNING id::text",
        )
        .bind(&ws)
        .bind(name)
        .bind(color)
        .bind(global)
        .bind(i as i64)
        .fetch_one(&mut *tx)
        .await?;
        for (j, (key, value, kind)) in vars.into_iter().enumerate() {
            let (value, ciphertext) = if kind == "secret" {
                (
                    String::new(),
                    enc.encrypt(&format!("ws-{ws}"), value).await?,
                )
            } else {
                (value.to_string(), String::new())
            };
            sqlx::query(
                "INSERT INTO env_vars (env_id, key, value, ciphertext, kind, sort) VALUES ($1::uuid,$2,$3,$4,$5,$6)",
            )
            .bind(&env_id)
            .bind(key)
            .bind(value)
            .bind(ciphertext)
            .bind(kind)
            .bind(j as i64)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Invites emails to the demo as owners, unless they are members or invited
/// already. It does nothing when there is no demo.
pub async fn invite(pool: &PgPool, emails: &[String]) -> Result<()> {
    if emails.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO invites (workspace_id, email, role)
         SELECT w.id, lower(e), 'owner' FROM workspaces w, unnest($2::text[]) AS e
         WHERE w.slug = $1 AND NOT EXISTS (
            SELECT 1 FROM members m JOIN users u ON u.id = m.user_id
            WHERE m.workspace_id = w.id AND lower(u.email) = lower(e))
         ON CONFLICT (workspace_id, email) DO NOTHING",
    )
    .bind(SLUG)
    .bind(emails)
    .execute(pool)
    .await?;
    Ok(())
}

fn parse_doc(data: &[u8]) -> Result<Spec> {
    spec::parse(data).map_err(anyhow::Error::msg)
}

async fn insert_api(
    tx: &mut PgConnection,
    ws: &str,
    api: &Api,
    published: Option<&Spec>,
) -> Result<String> {
    let draft_json = serde_json::to_string(api.draft.root())?;
    let current = if published.is_some() { api.version } else { "" };
    let draft_version = if published.is_some() && api.name == "Shipments API" {
        "v2.5.0"
    } else {
        api.version
    };
    let id: String = sqlx::query_scalar(
        "INSERT INTO apis (workspace_id, name, slug, description, owner, status, base_url, current_version, draft_spec, draft_version)
         VALUES ($1::uuid,$2,$3,$4,$5,$6,$7,$8,$9::text::jsonb,$10) RETURNING id::text",
    )
    .bind(ws)
    .bind(api.name)
    .bind(api.slug)
    .bind(api.desc)
    .bind(api.owner)
    .bind(api.status)
    .bind(spec::base_url(&api.draft))
    .bind(current)
    .bind(draft_json)
    .bind(draft_version)
    .fetch_one(&mut *tx)
    .await?;
    if let Some(p) = published {
        sqlx::query(
            "INSERT INTO api_versions (api_id, version, spec) VALUES ($1::uuid,$2,$3::text::jsonb)",
        )
        .bind(&id)
        .bind(api.version)
        .bind(serde_json::to_string(p.root())?)
        .execute(&mut *tx)
        .await?;
    }
    Ok(id)
}

/// The three unpublished changes shown in the design.
pub fn add_draft_changes(doc: &mut Value) {
    let schemas = &mut doc["components"]["schemas"];
    let sc = &mut schemas["ShipmentCreate"];
    sc["properties"]["signature_required"] = json!({
        "type": "boolean",
        "description": "Ask for a signature on delivery. Defaults to false",
        "example": true,
    });
    sc["x-order"] = json!([
        "service",
        "weight_grams",
        "origin",
        "destination",
        "signature_required",
        "reference",
        "metadata"
    ]);
    let post = &mut doc["paths"]["/v2/shipments"]["post"];
    let expand = json!({
        "name": "expand[]",
        "in": "query",
        "description": "Inline related objects in the response",
        "schema": {"type": "string", "enum": ["label"]},
    });
    match post["parameters"].as_array_mut() {
        Some(list) => list.push(expand),
        None => post["parameters"] = json!([expand]),
    }
    post["responses"]["422"] = json!({
        "description": "The destination can't be delivered to",
        "content": {"application/json": {
            "schema": {"$ref": "#/components/schemas/Problem"},
            "example": {
                "type": "https://docs.fieldline.example/errors/undeliverable",
                "title": "Address not deliverable",
                "status": 422,
                "detail": "unknown_postcode",
            },
        }},
    });
    post["description"] = json!(
        "Books a shipment from one of your locations to a destination address. Pass signature_required: true for parcels that need a signature on delivery."
    );
    doc["info"]["version"] = json!("2.5.0");
}

/// Fills in the saved "Create a shipment" request of the Shipments API.
async fn customize_create_shipment(tx: &mut PgConnection, api_id: &str) -> Result<()> {
    let headers = json!([
        {"key": "Content-Type", "value": "application/json", "enabled": true},
        {"key": "Idempotency-Key", "value": "{{$uuid}}", "description": "New value on every send", "enabled": true},
        {"key": "Fieldline-Version", "value": "{{fieldline_version}}", "description": "Pins the API version", "enabled": true},
        {"key": "Accept", "value": "application/json", "enabled": true},
    ]);
    let params = json!([
        {"key": "expand[]", "value": "label", "description": "Inline the shipping label", "enabled": true},
        {"key": "idempotent", "value": "true", "description": "Retry safely on network errors", "enabled": true},
        {"key": "livemode", "value": "false", "description": "Ignored by this endpoint", "enabled": false},
    ]);
    sqlx::query(
        "UPDATE requests SET headers=$2::text::jsonb, params=$3::text::jsonb, body=$4, body_mode='json', post_script=$5, sort=-1
         WHERE api_id=$1::uuid AND operation_key='POST /v2/shipments'",
    )
    .bind(api_id)
    .bind(headers.to_string())
    .bind(params.to_string())
    .bind(CREATE_SHIPMENT_BODY)
    .bind(CREATE_SHIPMENT_TESTS)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

const CREATE_SHIPMENT_BODY: &str = r#"{
  "service": "express",
  "weight_grams": 4200,
  "origin": "{{location_id}}",
  "destination": {
    "name": "Jo Park",
    "street": "Coolsingel 40",
    "postcode": "3011 AB",
    "city": "Rotterdam",
    "country": "NL"
  },
  "reference": "Order 1042",
  "metadata": {
    "order_id": "ord_8Kx2Lm",
    "channel": "web"
  }
}"#;

const CREATE_SHIPMENT_TESTS: &str = r#"test("returns 201", () => expect(res.status).toBe(201));
test("is booked", () => expect(res.json.status).toBe("booked"));
test("weight matches", () => expect(res.json.weight_grams).toBe(4200));
test("under 500 ms", () => expect(res.time).toBeLessThan(500));

env.set("shipment_id", res.json.id);"#;

/// An environment to write and its variables: name, colour, global, then (key, value, kind).
type EnvPlan<'a> = (&'a str, &'a str, bool, Vec<(&'a str, &'a str, &'a str)>);

/// One operation of the small generated specs.
struct Op {
    method: &'static str,
    path: &'static str,
    summary: &'static str,
    tag: &'static str,
    /// The request example; None when the operation has no body.
    body: Option<Value>,
    /// The 2xx example.
    resp: Value,
}

fn op(
    method: &'static str,
    path: &'static str,
    summary: &'static str,
    tag: &'static str,
    body: Option<Value>,
    resp: Value,
) -> Op {
    Op {
        method,
        path,
        summary,
        tag,
        body,
        resp,
    }
}

fn tracking_ops() -> Vec<Op> {
    vec![
        op(
            "GET",
            "/v1/trackers/{id}",
            "Retrieve a tracker",
            "Trackers",
            None,
            json!({"id": "FL482093311NL", "status": "in_transit", "eta": "2026-12-09"}),
        ),
        op(
            "GET",
            "/v1/trackers/{id}/events",
            "List scan events",
            "Trackers",
            None,
            json!({"data": [{"at": "Rotterdam hub", "event": "sorted"}]}),
        ),
        op(
            "POST",
            "/v1/trackers",
            "Create a tracker",
            "Trackers",
            Some(json!({"tracking_number": "FL482093311NL", "notify": true})),
            json!({"id": "FL482093311NL", "status": "booked"}),
        ),
        op(
            "POST",
            "/v1/proof_of_delivery",
            "Request proof of delivery",
            "Proof of delivery",
            Some(json!({"tracking_number": "FL482093311NL"})),
            json!({"id": "pod_Qx81", "status": "pending"}),
        ),
        op(
            "GET",
            "/v1/proof_of_delivery/{id}",
            "Retrieve proof of delivery",
            "Proof of delivery",
            None,
            json!({"id": "pod_Qx81", "signed_by": "J. Park"}),
        ),
    ]
}

fn notification_ops() -> Vec<Op> {
    vec![
        op(
            "POST",
            "/v3/messages",
            "Send a message",
            "Messages",
            Some(
                json!({"channel": "email", "to": "jo@example.com", "template": "out_for_delivery"}),
            ),
            json!({"id": "msg_91aZ", "status": "queued"}),
        ),
        op(
            "GET",
            "/v3/messages/{id}",
            "Retrieve a message",
            "Messages",
            None,
            json!({"id": "msg_91aZ", "status": "delivered"}),
        ),
        op(
            "GET",
            "/v3/templates",
            "List templates",
            "Templates",
            None,
            json!({"data": [{"id": "out_for_delivery", "channel": "email"}]}),
        ),
    ]
}

fn webhook_ops() -> Vec<Op> {
    vec![
        op(
            "POST",
            "/v2/webhook_endpoints",
            "Create an endpoint",
            "Endpoints",
            Some(json!({"url": "https://example.com/hooks", "events": ["shipment.delivered"]})),
            json!({"id": "we_12Lm", "url": "https://example.com/hooks"}),
        ),
        op(
            "GET",
            "/v2/webhook_endpoints",
            "List endpoints",
            "Endpoints",
            None,
            json!({"data": []}),
        ),
        op(
            "GET",
            "/v2/deliveries",
            "List deliveries",
            "Deliveries",
            None,
            json!({"data": [{"id": "dlv_8Kq", "status": 200}]}),
        ),
    ]
}

fn warehouse_ops() -> Vec<Op> {
    vec![
        op(
            "POST",
            "/v1/pick_lists",
            "Create a pick list",
            "Pick lists",
            Some(json!({"location": "loc_Rtd01", "orders": ["ord_8Kx2Lm"]})),
            json!({"id": "pl_1", "lines": 3}),
        ),
        op(
            "GET",
            "/v1/stock/{id}",
            "Get a stock level",
            "Stock",
            None,
            json!({"sku": "BOX-M", "on_hand": 420}),
        ),
    ]
}

fn report_ops() -> Vec<Op> {
    vec![
        op(
            "POST",
            "/v1/exports",
            "Create an export",
            "Exports",
            Some(json!({"type": "deliveries", "format": "csv"})),
            json!({"id": "exp_3", "status": "pending"}),
        ),
        op(
            "GET",
            "/v1/exports/{id}",
            "Retrieve an export",
            "Exports",
            None,
            json!({"id": "exp_3", "status": "ready"}),
        ),
    ]
}

/// The schema of an example value (Go: schemaOf).
fn schema_of(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let props: Map<String, Value> =
                m.iter().map(|(k, x)| (k.clone(), schema_of(x))).collect();
            json!({"type": "object", "properties": props})
        }
        Value::Array(a) => json!({
            "type": "array",
            "items": a.first().map(schema_of).unwrap_or_else(|| json!({"type": "string"})),
        }),
        Value::Number(_) => json!({"type": "integer"}),
        Value::Bool(_) => json!({"type": "boolean"}),
        _ => json!({"type": "string"}),
    }
}

/// "Create a tracker" becomes "createATracker" (Go: camel).
fn camel(s: &str) -> String {
    let lower = s.to_lowercase();
    let mut parts = lower.split_whitespace();
    let mut out = parts.next().unwrap_or("").to_string();
    for p in parts {
        let mut chars = p.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

/// A small generated document with the given operations (Go: build).
fn build(title: &str, version: &str, server: &str, ops: &[Op]) -> Spec {
    let mut root = spec::blank(title, version, server);
    let mut tags: Vec<Value> = Vec::new();
    for o in ops {
        if !tags.iter().any(|t| t["name"] == o.tag) {
            tags.push(json!({"name": o.tag}));
        }
        let paths = root["paths"].as_object_mut().expect("blank paths");
        if !paths.contains_key(o.path) {
            let mut item = Map::new();
            if o.path.contains("{id}") {
                item.insert(
                    "parameters".into(),
                    json!([{"name": "id", "in": "path", "required": true, "schema": {"type": "string"}}]),
                );
            }
            paths.insert(o.path.to_string(), Value::Object(item));
        }
        let (code, body_part) = match &o.body {
            Some(b) => (
                "201",
                Some(json!({
                    "required": true,
                    "content": {"application/json": {"schema": schema_of(b), "example": b}},
                })),
            ),
            None => ("200", None),
        };
        let mut operation = json!({
            "tags": [o.tag],
            "summary": o.summary,
            "operationId": camel(o.summary),
            "responses": {code: {
                "description": "OK",
                "content": {"application/json": {"schema": schema_of(&o.resp), "example": o.resp}},
            }},
        });
        if let Some(b) = body_part {
            operation["requestBody"] = b;
        }
        paths[o.path][o.method.to_lowercase()] = operation;
    }
    root["tags"] = Value::Array(tags);
    Spec::new(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camel_joins_words_like_go() {
        assert_eq!(camel("Create a tracker"), "createATracker");
        assert_eq!(camel("Get a stock level"), "getAStockLevel");
    }

    #[test]
    fn schema_of_examples() {
        assert_eq!(
            schema_of(&json!([])),
            json!({"type": "array", "items": {"type": "string"}})
        );
        assert_eq!(schema_of(&json!(3)), json!({"type": "integer"}));
    }
}
