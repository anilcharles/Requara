//! A collection as a folder of plain YAML files, for keeping in Git next to the code
//! (core/files.go). ExportFiles writes the zip; ParseFiles reads one back.

use super::model::{
    Auth, Collection, Example, FormField, Kv, Message, Request, RequestFile, RequestSettings,
};
use super::yaml::{self, Y};
use super::yaml_size::{self, Refused, Size};
use std::collections::HashMap;
use std::io::{Cursor, Read, Write};

const FILES_VERSION: i64 = 1;
/// The most one file in a zip may hold once unpacked.
const MAX_FILE: u64 = 20 << 20;
/// The most all files read from a zip may hold once unpacked.
const MAX_UNPACKED: u64 = 50 << 20;
/// The most files read from a zip.
const MAX_FILES: usize = 20_000;
/// The most YAML values (texts, numbers, lists and mappings) read from a zip: each takes a few
/// hundred bytes, however short it is written.
const MAX_VALUES: u64 = 1_000_000;

/// A Git-friendly name: lower case, runs of other characters become "-", at most 60.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    let mut s = out.trim_matches('-').to_string();
    if s.len() > 60 {
        s.truncate(60);
        s = s.trim_end_matches('-').to_string();
    }
    if s.is_empty() {
        s = "untitled".into();
    }
    s
}

fn kvs_to_file(list: &[Kv]) -> Vec<FileKv> {
    list.iter()
        .filter(|kv| !(kv.key.is_empty() && kv.value.is_empty()))
        .map(|kv| FileKv {
            key: kv.key.clone(),
            value: kv.value.clone(),
            description: kv.description.clone(),
            disabled: !kv.enabled,
        })
        .collect()
}

fn kvs_from_file(list: &[FileKv]) -> Vec<Kv> {
    list.iter()
        .map(|kv| Kv {
            key: kv.key.clone(),
            value: kv.value.clone(),
            description: kv.description.clone(),
            enabled: !kv.disabled,
        })
        .collect()
}

#[derive(Debug, Clone, Default)]
struct FileKv {
    key: String,
    value: String,
    description: String,
    disabled: bool,
}

fn kv_y(kv: &FileKv) -> Y {
    let mut m = vec![
        ("key".to_string(), Y::Str(kv.key.clone())),
        ("value".to_string(), Y::Str(kv.value.clone())),
    ];
    if !kv.description.is_empty() {
        m.push(("description".into(), Y::Str(kv.description.clone())));
    }
    if kv.disabled {
        m.push(("disabled".into(), Y::Bool(true)));
    }
    Y::Map(m)
}

fn kvs_y(list: &[FileKv]) -> Option<Y> {
    (!list.is_empty()).then(|| Y::Seq(list.iter().map(kv_y).collect()))
}

/// The auth block, or None when the request inherits or has none.
fn auth_or_nil(a: &Auth) -> Option<Y> {
    if a.kind.is_empty() || a.kind == "inherit" {
        return None;
    }
    let mut x = a.clone();
    x.refresh_token = String::new();
    x.expires_at = 0;
    if x.grant_type == "authorization_code" {
        x.token = String::new();
    }
    let fields: [(&str, &str); 26] = [
        ("type", &x.kind),
        ("token", &x.token),
        ("username", &x.username),
        ("password", &x.password),
        ("key", &x.key),
        ("value", &x.value),
        ("in", &x.location),
        ("grantType", &x.grant_type),
        ("authUrl", &x.auth_url),
        ("tokenUrl", &x.token_url),
        ("clientId", &x.client_id),
        ("clientSecret", &x.client_secret),
        ("scope", &x.scope),
        ("clientAuth", &x.client_auth),
        ("pkce", &x.pkce),
        ("audience", &x.audience),
        ("accessKey", &x.access_key),
        ("secretKey", &x.secret_key),
        ("sessionToken", &x.session_token),
        ("region", &x.region),
        ("service", &x.service),
        ("algorithm", &x.algorithm),
        ("secret", &x.secret),
        ("payload", &x.payload),
        ("headerPrefix", &x.header_prefix),
        ("", ""),
    ];
    let m: Vec<(String, Y)> = fields
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| (k.to_string(), Y::Raw(v.to_string())))
        .collect();
    Some(Y::Map(m))
}

/// Reads the auth block back into an Auth (the file's own keys, as Go's UnmarshalYAML).
fn auth_from_file(map: &serde_json::Map<String, serde_json::Value>) -> Auth {
    let t = |k: &str| map.get(k).map(text).unwrap_or_default();
    Auth {
        kind: t("type"),
        token: t("token"),
        username: t("username"),
        password: t("password"),
        key: t("key"),
        value: t("value"),
        location: t("in"),
        grant_type: t("grantType"),
        auth_url: t("authUrl"),
        token_url: t("tokenUrl"),
        client_id: t("clientId"),
        client_secret: t("clientSecret"),
        scope: t("scope"),
        client_auth: t("clientAuth"),
        pkce: t("pkce"),
        audience: t("audience"),
        access_key: t("accessKey"),
        secret_key: t("secretKey"),
        session_token: t("sessionToken"),
        region: t("region"),
        service: t("service"),
        algorithm: t("algorithm"),
        secret: t("secret"),
        payload: t("payload"),
        header_prefix: t("headerPrefix"),
        ..Auth::default()
    }
}

/// A YAML scalar read as text, the way yaml.v3 decodes scalars into strings.
fn text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// Writes c as a zip of YAML files under a folder named after it.
pub fn export_files(c: &Collection) -> Result<Vec<u8>, String> {
    let root = slug(&c.name);
    let mut folders: Vec<String> = Vec::new();
    let mut dirs: HashMap<String, String> = HashMap::new();
    let mut used: HashMap<String, bool> = HashMap::new();
    let mut count: HashMap<String, usize> = HashMap::new();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for r in &c.requests {
        let mut dir = String::new();
        if !r.folder.is_empty() {
            let d = match dirs.get(&r.folder) {
                Some(d) => d.clone(),
                None => {
                    let mut d = slug(&r.folder);
                    let mut i = 2;
                    while used.get(&d).copied().unwrap_or(false) {
                        d = format!("{}-{}", slug(&r.folder), i);
                        i += 1;
                    }
                    dirs.insert(r.folder.clone(), d.clone());
                    used.insert(d.clone(), true);
                    folders.push(r.folder.clone());
                    d
                }
            };
            dir = d;
        }
        *count.entry(dir.clone()).or_insert(0) += 1;
        let n = count[&dir];
        let data = request_yaml(r);
        let name = join_path(&[&root, &dir, &format!("{:03}-{}.yaml", n, slug(&r.name))]);
        files.push((name, data.into_bytes()));
    }
    let head = collection_yaml(c, folders);
    let mut buf = Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        z.start_file(join_path(&[&root, "collection.yaml"]), options)
            .map_err(|e| e.to_string())?;
        z.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
        for (name, data) in &files {
            z.start_file(name.clone(), options)
                .map_err(|e| e.to_string())?;
            z.write_all(data).map_err(|e| e.to_string())?;
        }
        z.finish().map_err(|e| e.to_string())?;
    }
    Ok(buf.into_inner())
}

/// path.Join: slash-separated, empty parts skipped.
fn join_path(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("/")
}

fn collection_yaml(c: &Collection, folders: Vec<String>) -> String {
    let mut m: Vec<(String, Y)> = vec![
        ("requara".into(), Y::Int(FILES_VERSION)),
        ("name".into(), Y::Str(c.name.clone())),
    ];
    if !c.description.is_empty() {
        m.push(("description".into(), Y::Str(c.description.clone())));
    }
    let variables = kvs_to_file(&c.variables);
    if let Some(v) = kvs_y(&variables) {
        m.push(("variables".into(), v));
    }
    if let Some(a) = auth_or_nil(&c.auth) {
        m.push(("auth".into(), a));
    }
    if !c.pre_script.is_empty() {
        m.push(("preRequestScript".into(), Y::Str(c.pre_script.clone())));
    }
    if !c.post_script.is_empty() {
        m.push(("testScript".into(), Y::Str(c.post_script.clone())));
    }
    if !folders.is_empty() {
        m.push((
            "folders".into(),
            Y::Seq(folders.into_iter().map(Y::Str).collect()),
        ));
    }
    yaml::document(&Y::Map(m))
}

fn request_yaml(r: &Request) -> String {
    let mut m: Vec<(String, Y)> = vec![("name".into(), Y::Str(r.name.clone()))];
    if !r.folder.is_empty() {
        m.push(("folder".into(), Y::Str(r.folder.clone())));
    }
    if r.is_websocket() {
        m.push(("kind".into(), Y::Str(r.kind.clone())));
    }
    m.push(("method".into(), Y::Str(r.method.to_uppercase())));
    m.push(("url".into(), Y::Str(r.url.clone())));
    let params: Vec<FileKv> = kvs_to_file(&r.params);
    if let Some(v) = kvs_y(&params) {
        m.push(("params".into(), v));
    }
    let headers: Vec<FileKv> = kvs_to_file(&r.headers);
    if let Some(v) = kvs_y(&headers) {
        m.push(("headers".into(), v));
    }
    if let Some(a) = auth_or_nil(&r.auth) {
        m.push(("auth".into(), a));
    }
    if !r.body_mode.is_empty() && r.body_mode != "none" {
        let mut body: Vec<(String, Y)> = vec![("mode".into(), Y::Str(r.body_mode.clone()))];
        let mut content = r.body.clone();
        let mut form: Vec<Y> = Vec::new();
        if r.body_mode == "form-data" {
            content.clear();
            for f in &r.form_data {
                form.push(form_y(f));
            }
        }
        if !content.is_empty() {
            body.push(("content".into(), Y::Str(content)));
        }
        if !form.is_empty() {
            body.push(("formData".into(), Y::Seq(form)));
        }
        if let Some(f) = r.body_file.as_ref().filter(|_| r.body_mode == "binary") {
            // As with form files, the contents stay in Requara.
            let file = strings_y(&[("name", &f.name), ("contentType", &f.content_type)]);
            if !file.is_empty() {
                body.push(("file".into(), Y::Map(file)));
            }
        }
        m.push(("body".into(), Y::Map(body)));
    }
    if !r.pre_script.is_empty() {
        m.push(("preRequestScript".into(), Y::Str(r.pre_script.clone())));
    }
    if !r.post_script.is_empty() {
        m.push(("testScript".into(), Y::Str(r.post_script.clone())));
    }
    let settings = settings_y(&r.settings);
    if !settings.is_empty() {
        m.push(("settings".into(), Y::Map(settings)));
    }
    if !r.messages.is_empty() {
        m.push((
            "messages".into(),
            Y::Seq(r.messages.iter().map(message_y).collect()),
        ));
    }
    if !r.examples.is_empty() {
        m.push((
            "examples".into(),
            Y::Seq(r.examples.iter().map(example_y).collect()),
        ));
    }
    yaml::document(&Y::Map(m))
}

/// The fields that have a text.
fn strings_y(fields: &[(&str, &String)]) -> Vec<(String, Y)> {
    fields
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| (k.to_string(), Y::Str(v.to_string())))
        .collect()
}

fn settings_y(s: &RequestSettings) -> Vec<(String, Y)> {
    let mut m: Vec<(String, Y)> = [
        ("followRedirects", s.follow_redirects),
        ("verifySSL", s.verify_ssl),
        ("encodeURL", s.encode_url),
    ]
    .into_iter()
    .filter_map(|(k, v)| Some((k.to_string(), Y::Bool(v?))))
    .collect();
    if s.timeout_ms != 0 {
        m.push(("timeoutMs".into(), Y::Int(s.timeout_ms)));
    }
    m.extend(strings_y(&[
        ("proxy", &s.proxy),
        ("clientCert", &s.client_cert),
        ("clientKey", &s.client_key),
        ("caCert", &s.ca_cert),
    ]));
    m
}

fn settings_from_file(v: Option<&serde_json::Value>) -> RequestSettings {
    let field = |k: &str| v.and_then(|v| v.get(k));
    let flag = |k: &str| field(k).and_then(|x| x.as_bool());
    let string = |k: &str| field(k).map(text).unwrap_or_default();
    RequestSettings {
        follow_redirects: flag("followRedirects"),
        verify_ssl: flag("verifySSL"),
        encode_url: flag("encodeURL"),
        timeout_ms: field("timeoutMs").and_then(|x| x.as_i64()).unwrap_or(0),
        proxy: string("proxy"),
        client_cert: string("clientCert"),
        client_key: string("clientKey"),
        ca_cert: string("caCert"),
    }
}

fn message_y(msg: &Message) -> Y {
    Y::Map(vec![
        ("id".into(), Y::Str(msg.id.clone())),
        ("name".into(), Y::Str(msg.name.clone())),
        ("body".into(), Y::Str(msg.body.clone())),
    ])
}

fn message_from_file(v: &serde_json::Value) -> Message {
    let string = |k: &str| v.get(k).map(text).unwrap_or_default();
    Message {
        id: string("id"),
        name: string("name"),
        body: string("body"),
    }
}

fn form_y(f: &FormField) -> Y {
    let mut m: Vec<(String, Y)> = vec![("key".into(), Y::Str(f.key.clone()))];
    let mut value = f.value.clone();
    if f.kind == "file" {
        value.clear(); // file contents stay in Requara
    }
    if !value.is_empty() {
        m.push(("value".into(), Y::Str(value)));
    }
    let kind = if f.kind == "text" {
        String::new()
    } else {
        f.kind.clone()
    };
    if !kind.is_empty() {
        m.push(("type".into(), Y::Str(kind)));
    }
    if !f.file_name.is_empty() {
        m.push(("fileName".into(), Y::Str(f.file_name.clone())));
    }
    if !f.content_type.is_empty() {
        m.push(("contentType".into(), Y::Str(f.content_type.clone())));
    }
    if !f.enabled {
        m.push(("disabled".into(), Y::Bool(true)));
    }
    Y::Map(m)
}

fn example_y(e: &Example) -> Y {
    let mut m: Vec<(String, Y)> = vec![
        ("name".into(), Y::Str(e.name.clone())),
        ("status".into(), Y::Int(e.status)),
    ];
    let headers: Vec<FileKv> = kvs_to_file(&e.headers);
    if let Some(v) = kvs_y(&headers) {
        m.push(("headers".into(), v));
    }
    if !e.body.is_empty() {
        m.push(("body".into(), Y::Str(e.body.clone())));
    }
    Y::Map(m)
}

/// Reads a zip written by export_files (possibly re-zipped from a Git checkout).
pub fn parse_files(data: &[u8]) -> Result<Collection, String> {
    parse_files_within(data, MAX_UNPACKED, MAX_FILES)
}

fn parse_files_within(
    data: &[u8],
    max_unpacked: u64,
    max_files: usize,
) -> Result<Collection, String> {
    let mut budget = Budget::within(max_unpacked, max_files);
    let mut archive =
        zip::ZipArchive::new(Cursor::new(data)).map_err(|_| "that isn't a zip file".to_string())?;
    // The shallowest collection.yaml is the collection's root.
    let mut head: Option<String> = None;
    for i in 0..archive.len() {
        let name = entry_name(&archive.by_index(i).map_err(|e| e.to_string())?)?;
        if name.rsplit('/').next() == Some("collection.yaml") {
            let depth = name.matches('/').count();
            if head.as_ref().is_none_or(|h| depth < h.matches('/').count()) {
                head = Some(name);
            }
        }
    }
    let Some(head) = head else {
        return Err(
            "no collection.yaml in the zip: export a collection as files from Requara first".into(),
        );
    };
    let root = match head.rfind('/') {
        Some(i) => head[..i].to_string(),
        None => ".".to_string(),
    };
    let head_bytes = read_entry(&mut archive, &head, &mut budget)?;
    let fc: serde_json::Value =
        yaml_value(&head_bytes, &mut budget).map_err(|e| format!("collection.yaml: {e}"))?;
    let mut c = Collection {
        name: fc.get("name").map(text).unwrap_or_default(),
        description: fc.get("description").map(text).unwrap_or_default(),
        variables: kvs_from_file(&file_kvs(fc.get("variables"))),
        auth: Auth {
            kind: "inherit".into(),
            ..Auth::default()
        },
        pre_script: fc.get("preRequestScript").map(text).unwrap_or_default(),
        post_script: fc.get("testScript").map(text).unwrap_or_default(),
        requests: Vec::new(),
    };
    if let Some(a) = fc.get("auth").and_then(|a| a.as_object()) {
        c.auth = auth_from_file(a);
    }
    if c.name.is_empty() {
        c.name = "Imported collection".into();
    }
    let folder_order: Vec<String> = fc
        .get("folders")
        .and_then(|f| f.as_array())
        .map(|a| a.iter().map(text).collect())
        .unwrap_or_default();

    let mut entries: Vec<(String, String, Request)> = Vec::new();
    for i in 0..archive.len() {
        let (name, is_dir) = {
            let f = archive.by_index(i).map_err(|e| e.to_string())?;
            (entry_name(&f)?, f.is_dir())
        };
        if is_dir || name == head || !name.ends_with(".yaml") {
            continue;
        }
        let rel = if root == "." {
            name.clone()
        } else {
            match name.strip_prefix(&format!("{root}/")) {
                Some(r) => r.to_string(),
                None => continue,
            }
        };
        if rel.matches('/').count() > 1 || rel.rsplit('/').next() == Some("collection.yaml") {
            continue;
        }
        let bytes = read_entry(&mut archive, &name, &mut budget)?;
        let fr: serde_json::Value =
            yaml_value(&bytes, &mut budget).map_err(|e| format!("{rel}: {e}"))?;
        let base = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        let folder = fr.get("folder").map(text).unwrap_or_default();
        let mut r = Request {
            folder: folder.clone(),
            name: fr.get("name").map(text).unwrap_or_default(),
            method: fr
                .get("method")
                .map(text)
                .unwrap_or_default()
                .to_uppercase(),
            url: fr.get("url").map(text).unwrap_or_default(),
            params: kvs_from_file(&file_kvs(fr.get("params"))),
            headers: kvs_from_file(&file_kvs(fr.get("headers"))),
            body_mode: "none".into(),
            auth: Auth {
                kind: "inherit".into(),
                ..Auth::default()
            },
            pre_script: fr.get("preRequestScript").map(text).unwrap_or_default(),
            post_script: fr.get("testScript").map(text).unwrap_or_default(),
            form_data: Vec::new(),
            examples: Vec::new(),
            settings: settings_from_file(fr.get("settings")),
            messages: fr
                .get("messages")
                .and_then(|m| m.as_array())
                .into_iter()
                .flatten()
                .map(message_from_file)
                .collect(),
            ..Request::default()
        };
        if fr.get("kind").map(text).as_deref() == Some("websocket") {
            r.kind = "websocket".into();
        }
        if r.method.is_empty() {
            r.method = "GET".into();
        }
        if r.name.is_empty() {
            r.name = base.strip_suffix(".yaml").unwrap_or(&base).to_string();
        }
        if let Some(a) = fr.get("auth").and_then(|a| a.as_object()) {
            r.auth = auth_from_file(a);
        }
        if let Some(b) = fr.get("body").filter(|b| b.is_object()) {
            r.body_mode = b.get("mode").map(text).unwrap_or_default();
            r.body = b.get("content").map(text).unwrap_or_default();
            r.body_file = b
                .get("file")
                .filter(|f| f.is_object())
                .map(|f| RequestFile {
                    name: f.get("name").map(text).unwrap_or_default(),
                    content_type: f.get("contentType").map(text).unwrap_or_default(),
                    data: String::new(),
                });
            for ff in b
                .get("formData")
                .and_then(|f| f.as_array())
                .into_iter()
                .flatten()
            {
                let mut kind = ff.get("type").map(text).unwrap_or_default();
                if kind.is_empty() {
                    kind = "text".into();
                }
                r.form_data.push(FormField {
                    key: ff.get("key").map(text).unwrap_or_default(),
                    value: ff.get("value").map(text).unwrap_or_default(),
                    kind,
                    file_name: ff.get("fileName").map(text).unwrap_or_default(),
                    content_type: ff.get("contentType").map(text).unwrap_or_default(),
                    enabled: !ff
                        .get("disabled")
                        .and_then(|d| d.as_bool())
                        .unwrap_or(false),
                });
            }
        }
        for e in fr
            .get("examples")
            .and_then(|e| e.as_array())
            .into_iter()
            .flatten()
        {
            r.examples.push(Example {
                name: e.get("name").map(text).unwrap_or_default(),
                status: e.get("status").and_then(|s| s.as_i64()).unwrap_or(0),
                headers: kvs_from_file(&file_kvs(e.get("headers"))),
                body: e.get("body").map(text).unwrap_or_default(),
            });
        }
        entries.push((folder, base, r));
    }
    // Folders in collection.yaml's order, then any others; files by name.
    let mut rank: HashMap<String, usize> = HashMap::new();
    for (i, f) in folder_order.iter().enumerate() {
        rank.insert(f.clone(), i);
    }
    let unknown = rank.len() + 1;
    let rank_of = |f: &str| -> i64 {
        if f.is_empty() {
            return -1;
        }
        rank.get(f).map(|&i| i as i64).unwrap_or(unknown as i64)
    };
    entries.sort_by(|a, b| {
        rank_of(&a.0)
            .cmp(&rank_of(&b.0))
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.cmp(&b.1))
    });
    c.requests = entries.into_iter().map(|(_, _, r)| r).collect();
    Ok(c)
}

fn file_kvs(v: Option<&serde_json::Value>) -> Vec<FileKv> {
    v.and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .map(|kv| FileKv {
                    key: kv.get("key").map(text).unwrap_or_default(),
                    value: kv.get("value").map(text).unwrap_or_default(),
                    description: kv.get("description").map(text).unwrap_or_default(),
                    disabled: kv
                        .get("disabled")
                        .and_then(|d| d.as_bool())
                        .unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn yaml_value(bytes: &[u8], budget: &mut Budget) -> Result<serde_json::Value, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    budget.count_values(text)?;
    let v: serde_json::Value = serde_yaml_ng::from_str(text).map_err(|e| e.to_string())?;
    Ok(if v.is_null() {
        serde_json::Value::Object(Default::default())
    } else {
        v
    })
}

pub(crate) fn entry_name(f: &zip::read::ZipFile<'_, Cursor<&[u8]>>) -> Result<String, String> {
    f.name().map(|n| n.to_string()).map_err(|e| e.to_string())
}

/// What parse_files may still read from one zip. A small zip can unpack to a lot, so it counts
/// the bytes read, not the sizes the zip states.
pub(crate) struct Budget {
    max_unpacked: u64,
    max_files: usize,
    unpacked: u64,
    files: usize,
    values: Size,
}

impl Budget {
    pub(crate) fn new() -> Self {
        Self::within(MAX_UNPACKED, MAX_FILES)
    }

    fn within(max_unpacked: u64, max_files: usize) -> Self {
        Budget {
            max_unpacked,
            max_files,
            unpacked: 0,
            files: 0,
            values: Size::default(),
        }
    }

    /// Counts the lines of a text as values, for a format that holds about one on each.
    pub(crate) fn count_lines(&mut self, text: &str) -> Result<(), ()> {
        self.values.nodes += text.bytes().filter(|&b| b == b'\n' || b == b',').count() as u64;
        (self.values.nodes <= MAX_VALUES).then_some(()).ok_or(())
    }

    fn too_large(&self) -> String {
        format!(
            "the zip is too large: its files may hold at most {} MB once unpacked",
            self.max_unpacked >> 20
        )
    }

    /// Refuses a document that would take far more memory than its text, by many tiny values or
    /// by aliases that repeat a large one.
    pub(crate) fn count_values(&mut self, text: &str) -> Result<(), String> {
        let left = Size {
            nodes: MAX_VALUES.saturating_sub(self.values.nodes),
            text: self.max_unpacked.saturating_sub(self.values.text),
        };
        let size = yaml_size::measure(text, left).map_err(|e| match e {
            Refused::Values => {
                format!("the zip holds too much: at most {MAX_VALUES} values can be imported")
            }
            Refused::Text => self.too_large(),
            Refused::Endless => "an alias refers to itself".to_string(),
        })?;
        self.values.add(size);
        Ok(())
    }
}

pub(crate) fn read_entry(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    name: &str,
    budget: &mut Budget,
) -> Result<Vec<u8>, String> {
    if budget.files >= budget.max_files {
        return Err(format!(
            "the zip has too many files: at most {} can be imported",
            budget.max_files
        ));
    }
    budget.files += 1;
    let f = archive.by_name(name).map_err(|e| e.to_string())?;
    let left = budget.max_unpacked - budget.unpacked;
    let mut out = Vec::new();
    // One byte more than allowed, to tell a file at the limit from one past it.
    f.take(MAX_FILE.min(left) + 1)
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    let read = out.len() as u64;
    if read > MAX_FILE {
        return Err(format!("{name} is too large"));
    }
    if read > left {
        return Err(budget.too_large());
    }
    budget.unpacked += read;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A collection of n requests, each file holding size bytes or a little more.
    fn zipped(n: usize, size: usize) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut buf);
        let options = zip::write::SimpleFileOptions::default();
        z.start_file("big/collection.yaml", options).unwrap();
        z.write_all(b"requara: 1\nname: Big\n").unwrap();
        for i in 0..n {
            z.start_file(format!("big/{i:05}.yaml"), options).unwrap();
            z.write_all(b"name: r\n#").unwrap();
            z.write_all(&vec![b'x'; size]).unwrap();
        }
        z.finish().unwrap();
        buf.into_inner()
    }

    #[test]
    fn a_small_zip_that_unpacks_to_too_much_is_refused() {
        let zip = zipped(4, 15 << 20);
        assert!(zip.len() < 1 << 20, "the zip itself is small");
        let e = parse_files(&zip).unwrap_err();
        assert!(e.contains("at most 50 MB once unpacked"), "{e}");
        assert_eq!(parse_files(&zipped(3, 15 << 20)).unwrap().requests.len(), 3);
    }

    #[test]
    fn a_file_past_its_own_limit_is_refused_whatever_size_it_states() {
        let mut zip = zipped(1, 21 << 20);
        let e = parse_files(&zip).unwrap_err();
        assert_eq!(e, "big/00000.yaml is too large");
        // The size the zip states, in the local header and the central directory, is made small.
        let real = ((21u32 << 20) + 9).to_le_bytes();
        let at: Vec<usize> = (0..zip.len() - 4)
            .filter(|&i| zip[i..i + 4] == real)
            .collect();
        assert!(!at.is_empty());
        for i in at {
            zip[i..i + 4].copy_from_slice(&10u32.to_le_bytes());
        }
        assert!(parse_files(&zip).is_err());
    }

    #[test]
    fn a_file_that_grows_when_read_is_refused() {
        let zip = |yaml: &str| {
            let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
            let options = zip::write::SimpleFileOptions::default();
            z.start_file("collection.yaml", options).unwrap();
            z.write_all(b"name: Big\n").unwrap();
            z.start_file("001-r.yaml", options).unwrap();
            z.write_all(yaml.as_bytes()).unwrap();
            z.finish().unwrap().into_inner()
        };
        let tiny = format!("params: [{}]", "a,".repeat(1_000_000));
        let e = parse_files(&zip(&tiny)).unwrap_err();
        assert!(e.contains("at most 1000000 values"), "{e}");
        let repeated = format!("x: &x {}\ny: [{}]", "x".repeat(1 << 20), "*x,".repeat(100));
        let e = parse_files(&zip(&repeated)).unwrap_err();
        assert!(e.contains("at most 50 MB once unpacked"), "{e}");
        let shared = "x: &x [{key: a, value: b}]\nparams: *x\nheaders: *x\n";
        let c = parse_files(&zip(shared)).unwrap();
        assert_eq!(c.requests[0].headers[0].key, "a");
    }

    #[test]
    fn a_zip_with_too_many_files_is_refused() {
        let zip = zipped(5, 0);
        let e = parse_files_within(&zip, MAX_UNPACKED, 5).unwrap_err();
        assert!(e.contains("too many files: at most 5"), "{e}");
        // collection.yaml is one of the files.
        let c = parse_files_within(&zip, MAX_UNPACKED, 6).unwrap();
        assert_eq!(c.requests.len(), 5);
    }
}
