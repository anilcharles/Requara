//! The operations the web app calls (server/web/src/personal). Each takes and gives JSON.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use requara_engine::core::{
    self, OperationEdit, files, import,
    left_out::{Format, left_out},
    model::Collection,
    postman, spec_merge, yaml,
};
use requara_engine::runner::{auth, pipeline, spec as request};
use requara_engine::spec::{self, Spec, marshal};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::net::{Agent, LocalMock, Net};
use crate::page::Failure;

type Outcome = Result<Value, Failure>;

/// Runs the operation named op.
pub async fn run(op: &str, input: &[u8]) -> Result<String, Failure> {
    let out = match op {
        "parse" => parse(read(input)?),
        "blank" => blank(read(input)?),
        "requestsFor" => requests_for(read(input)?),
        "operations" => operations(read(input)?),
        "operation" => operation(read(input)?),
        "renamed" => renamed(read(input)?),
        "updateOperation" => update_operation(read(input)?),
        "publish" => publish(read(input)?),
        "changes" => changes(read(input)?),
        "sourcePlan" => source_plan(read(input)?),
        "sourceListed" => source_listed(read(input)?),
        "docs" => docs(read(input)?),
        "yaml" => to_yaml(read(input)?),
        "mock" => mock(read(input)?).await,
        "send" => send(read(input)?).await,
        "parsePostman" => parse_postman(read(input)?),
        "exportPostman" => {
            let c = read::<Collection>(input)?;
            Ok(
                json!({"text": postman::export_postman(&c), "leftOut": left_out(&c, Format::Postman)}),
            )
        }
        "parseCurl" => parse_curl(read(input)?),
        "oauth2Authorize" => oauth2_authorize(read(input)?),
        "oauth2Token" => oauth2_token(read(input)?).await,
        "exportFiles" => {
            let c = read::<Collection>(input)?;
            let zipped = files::export_files(&c)?;
            Ok(json!({"data": STANDARD.encode(zipped), "leftOut": left_out(&c, Format::Files)}))
        }
        "parseFiles" => parse_files(read(input)?),
        _ => Err(format!("unknown operation {op:?}").into()),
    };
    Ok(out?.to_string())
}

/// Reads an input. What the web app has stored can say null for a list or a text that isn't
/// there, so nulls are left out, but not those in an OpenAPI document.
fn read<T: DeserializeOwned>(input: &[u8]) -> Result<T, Failure> {
    let mut v: Value = serde_json::from_slice(input)?;
    drop_nulls(&mut v);
    Ok(serde_json::from_value(v)?)
}

fn drop_nulls(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.retain(|_, v| !v.is_null());
            for (k, v) in m.iter_mut() {
                if !matches!(
                    k.as_str(),
                    "doc" | "draft" | "published" | "base" | "file" | "merged"
                ) {
                    drop_nulls(v);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(drop_nulls),
        _ => {}
    }
}

/// A stored document, which was checked when it was saved.
pub fn document(doc: &Value) -> Spec {
    Spec::new(marshal::canonical(doc))
}

fn stored(doc: &Spec) -> Value {
    marshal::canonical(doc.root())
}

/// The document of an input; an operation can't do without it.
fn required(doc: Option<Value>) -> Result<Spec, Failure> {
    doc.as_ref()
        .map(document)
        .ok_or_else(|| "the document is missing".into())
}

fn validate(doc: &Spec) -> Result<(), Failure> {
    spec::validate_spec(doc).map_err(|e| format!("invalid OpenAPI: {e}").into())
}

/// A file as text: YAML, JSON, a curl command, or a zip in base64.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Data {
    data: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Doc {
    doc: Option<Value>,
}

fn parse(x: Data) -> Outcome {
    let doc = document(spec::parse(x.data.as_bytes())?.root());
    validate(&doc)?;
    let info = &doc.root()["info"];
    let title = spec::str_of(info, "title");
    let version = spec::str_of(info, "version");
    Ok(json!({
        "doc": stored(&doc),
        "name": if title.is_empty() { "Imported API".into() } else { title },
        "version": core::normalize_version(&version),
        "description": core::first_sentence(&spec::str_of(info, "description")),
        "baseUrl": spec::base_url(&doc),
        "operations": spec::operations(&doc).len(),
    }))
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Blank {
    name: String,
    base_url: String,
    version: String,
    description: String,
    template: bool,
}

fn blank(x: Blank) -> Outcome {
    let version = core::normalize_version(&x.version);
    let mut doc = spec::blank(&x.name, &version, x.base_url.trim());
    if !x.description.is_empty() {
        doc["info"]["description"] = x.description.clone().into();
    }
    if x.template {
        core::add_resource_template(&mut doc);
    }
    let doc = document(&doc);
    validate(&doc)?;
    Ok(json!({
        "doc": stored(&doc), "version": version, "baseUrl": spec::base_url(&doc),
        "description": core::first_sentence(&x.description),
    }))
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RequestsFor {
    doc: Option<Value>,
    existing: Vec<String>,
    url_prefix: String,
}

fn requests_for(x: RequestsFor) -> Outcome {
    let existing = x.existing.into_iter().collect();
    let fresh = core::requests_for(&required(x.doc)?, &existing, &x.url_prefix);
    Ok(serde_json::to_value(fresh)?)
}

fn operations(x: Doc) -> Outcome {
    Ok(serde_json::to_value(spec::operations(&required(x.doc)?))?)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct OperationOf {
    draft: Option<Value>,
    published: Option<Value>,
    key: String,
}

fn operation(x: OperationOf) -> Outcome {
    let published = x.published.as_ref().map(document);
    core::operation_detail(&required(x.draft)?, published.as_ref(), &x.key).map_err(|message| {
        Failure {
            status: 404,
            message,
        }
    })
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Renaming {
    before: Option<Value>,
    after: Option<Value>,
    /// The old and the new key of an endpoint that was moved.
    moved: Option<(String, String)>,
}

fn renamed(x: Renaming) -> Outcome {
    let moved = x.moved.as_ref().map(|(a, b)| (a.as_str(), b.as_str()));
    let list = core::renamed(&required(x.before)?, &required(x.after)?, moved);
    Ok(serde_json::to_value(list)?)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Update {
    doc: Option<Value>,
    edit: OperationEdit,
}

fn update_operation(x: Update) -> Outcome {
    let mut doc = required(x.doc)?;
    let key = core::update_operation(&mut doc, &x.edit).map_err(|e| Failure {
        status: e.status,
        message: e.msg,
    })?;
    Ok(json!({"doc": stored(&doc), "key": key, "baseUrl": spec::base_url(&doc)}))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Publish {
    doc: Option<Value>,
    version: String,
}

/// What worker.js found with oasdiff (server/spec-tools/wasm), and the versions compared.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ChangesIn {
    /// None when nothing is published yet.
    changes: Option<Vec<spec::Change>>,
    published: Option<Value>,
    draft: Option<Value>,
    published_version: String,
    draft_version: String,
}

fn changes(x: ChangesIn) -> Outcome {
    let Some(changes) = x.changes else {
        return Ok(json!({
            "from": "", "suggestedVersion": x.draft_version, "changes": [], "breaking": false,
        }));
    };
    let flags: Vec<core::ChangeFlag> = changes
        .iter()
        .map(|c| core::ChangeFlag {
            kind: c.kind.clone(),
            breaking: c.breaking,
        })
        .collect();
    // What the comparison passes over, such as a summary, is listed too, as on the server.
    let published = stored(&required(x.published)?);
    let draft = stored(&required(x.draft)?);
    let places = spec_merge::unpublished(&published, &draft);
    Ok(json!({
        "suggestedVersion": core::bump(&x.published_version, &flags),
        "from": x.published_version, "changes": spec_merge::listed(changes, places),
        "breaking": flags.iter().any(|c| c.breaking),
    }))
}

/// Updating an API from its OpenAPI file, as the server does (routes/apis_source.rs).
#[derive(Default, Deserialize)]
#[serde(default)]
struct SourcePlan {
    url: String,
    base: Option<Value>,
    draft: Option<Value>,
    /// The file as "parse" gave it, which also checked it.
    file: Option<Value>,
}

fn source_plan(x: SourcePlan) -> Outcome {
    let draft = stored(&required(x.draft)?);
    let file = stored(&required(x.file)?);
    let base = x.base.as_ref().map(|b| stored(&document(b)));
    let plan = spec_merge::plan(base.as_ref(), &draft, &file);
    let text = |v: &Value| v.to_string();
    let token = spec_merge::token(&[
        &x.url,
        &base.as_ref().map(text).unwrap_or_default(),
        &text(&draft),
        &text(&file),
    ]);
    Ok(json!({
        "upToDate": spec_merge::places(&draft, &plan.merged).is_empty(),
        "merged": plan.merged, "overwritten": plan.overwritten, "editsKnown": plan.edits_known,
        "token": token,
    }))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SourceListed {
    draft: Option<Value>,
    merged: Option<Value>,
    changes: Vec<spec::Change>,
}

fn source_listed(x: SourceListed) -> Outcome {
    let draft = stored(&required(x.draft)?);
    let merged = stored(&required(x.merged)?);
    let places = spec_merge::places(&draft, &merged);
    Ok(json!(spec_merge::listed(x.changes, places)))
}

fn publish(x: Publish) -> Outcome {
    let mut doc = required(x.doc)?;
    let version = x.version.strip_prefix('v').unwrap_or(&x.version);
    doc.root_mut()["info"]["version"] = version.into();
    Ok(json!({"doc": stored(&doc)}))
}

fn docs(x: Doc) -> Outcome {
    let doc = required(x.doc)?;
    Ok(json!({
        "baseUrl": spec::base_url(&doc),
        "description": spec::str_of(&doc.root()["info"], "description"),
        "operations": core::doc_operations(&doc),
    }))
}

fn to_yaml(x: Doc) -> Outcome {
    Ok(json!({"text": yaml::marshal_json(&x.doc.unwrap_or_default())}))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Mock {
    mock: LocalMock,
    method: String,
    path: String,
    prefer: String,
    body: String,
}

async fn mock(x: Mock) -> Outcome {
    let method = x.method.to_uppercase();
    let res = x.mock.answer(&method, &x.path, &x.prefer, &x.body).await;
    Ok(serde_json::to_value(res)?)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Send {
    spec: request::Spec,
    vars: pipeline::Vars,
    secrets: Vec<String>,
    mocks: Vec<LocalMock>,
    agent: Option<Agent>,
}

async fn send(x: Send) -> Outcome {
    let net = Net::new(x.mocks, x.agent);
    let res = pipeline::send(&net, x.spec, x.vars, x.secrets, None).await;
    // jarCookies: the real cookie values for the browser's cookie jar; result.cookies has
    // secrets masked for display (#404).
    Ok(json!({
        "result": res, "jarCookies": res.jar_cookies, "envChanges": res.env_changes,
        "globalChanges": res.global_changes, "collectionChanges": res.collection_changes,
        "mockCalls": net.into_calls(),
    }))
}

fn parse_postman(x: Data) -> Outcome {
    Ok(serde_json::to_value(import::parse(&x.data)?)?)
}

fn parse_curl(x: Data) -> Outcome {
    Ok(serde_json::to_value(core::curl::parse_curl(&x.data)?)?)
}

fn parse_files(x: Data) -> Outcome {
    let zipped = STANDARD
        .decode(&x.data)
        .map_err(|_| "that isn't a zip file")?;
    Ok(serde_json::to_value(import::parse_zip(&zipped)?)?)
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SignIn {
    auth: request::Auth,
    vars: pipeline::Vars,
    #[serde(alias = "redirectURI")]
    redirect_uri: String,
    state: String,
    code_verifier: String,
    code: String,
    agent: Option<Agent>,
}

fn oauth2_authorize(x: SignIn) -> Outcome {
    let url = auth::authorize_url(
        &auth::OAuth2::from_auth(&x.auth),
        &x.vars,
        &x.redirect_uri,
        &x.state,
        &x.code_verifier,
    )?;
    Ok(json!({"url": url}))
}

/// Trades the code with the browser's fetch (or the local agent).
async fn oauth2_token(x: SignIn) -> Outcome {
    let got = auth::exchange_code_with(
        &Net::new(Vec::new(), x.agent),
        &auth::OAuth2::from_auth(&x.auth),
        &x.vars,
        &x.code,
        &x.code_verifier,
        &x.redirect_uri,
        requara_engine::clock::now().timestamp(),
    )
    .await?;
    Ok(serde_json::to_value(got)?)
}
