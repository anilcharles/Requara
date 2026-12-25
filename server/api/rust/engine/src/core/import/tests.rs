//! Bruno's samples in tests/fixtures/import were written by Bruno's own packages
//! (@usebruno/filestore and converters), one collection in each of its formats.

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use super::*;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/import")
}

fn read(name: &str) -> String {
    std::fs::read_to_string(fixtures().join(name)).unwrap()
}

fn zipped(files: &[(&str, &str)]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, text) in files {
        z.start_file(*name, options).unwrap();
        z.write_all(text.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}

/// A fixture folder as the .zip a person would make of it.
fn zip_of(folder: &str) -> Vec<u8> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, out);
            } else {
                let name = path.strip_prefix(root).unwrap().to_str().unwrap();
                out.push((
                    name.replace('\\', "/"),
                    std::fs::read_to_string(&path).unwrap(),
                ));
            }
        }
    }
    let mut files = Vec::new();
    walk(&fixtures().join(folder), &fixtures(), &mut files);
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    zipped(&files)
}

fn find<'a>(i: &'a Imported, name: &str) -> &'a Request {
    i.collection
        .requests
        .iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("no request {name}"))
}

fn pairs(rows: &[Kv]) -> Vec<(&str, &str, bool)> {
    rows.iter()
        .map(|r| (r.key.as_str(), r.value.as_str(), r.enabled))
        .collect()
}

fn check_bruno(i: &Imported, format: &str) {
    let c = &i.collection;
    assert_eq!(c.name, "Shop API", "{format}");
    assert_eq!(pairs(&c.variables), [("region", "eu", true)], "{format}");
    assert_eq!(
        (c.auth.kind.as_str(), c.auth.token.as_str()),
        ("bearer", "{{token}}")
    );
    let names: Vec<(&str, &str)> = c
        .requests
        .iter()
        .map(|r| (r.folder.as_str(), r.name.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("Orders", "List orders"),
            ("Orders", "Create order"),
            ("Orders", "Get one order"),
            ("Account", "Sign in"),
            ("Account", "Upload"),
            ("Account", "Search"),
        ],
        "{format}"
    );

    let list = find(i, "List orders");
    assert_eq!(list.url, "{{base_url}}/orders", "{format}");
    assert_eq!(
        pairs(&list.params),
        [("limit", "10", true), ("cursor", "abc", false)],
        "{format}"
    );
    // The collection's header, then the folder's, then its own.
    assert_eq!(
        pairs(&list.headers),
        [
            ("X-Client", "bruno", true),
            ("X-Team", "orders", true),
            ("Accept", "application/json", true),
            ("X-Debug", "1", false),
        ],
        "{format}"
    );
    // The folder's auth.
    assert_eq!(list.auth.kind, "bearer", "{format}");
    assert!(list.pre_script.contains("orders folder"), "{format}");
    for part in [
        "expect(res.status).to.equal(200)",
        "expect(pm.response.json().items)",
        "test(\"res.status eq 200\", () => expect(res.status).to.eql(200));",
        "to.be.a(\"array\")",
        "pm.environment.set(\"first_id\", pm.response.json().items[0].id);",
    ] {
        assert!(
            list.post_script.contains(part),
            "{format}: {part}\n{}",
            list.post_script
        );
    }

    let create = find(i, "Create order");
    assert_eq!(
        (create.method.as_str(), create.body_mode.as_str()),
        ("POST", "json")
    );
    assert!(create.body.contains("\"sku\": \"A1\""), "{}", create.body);
    assert_eq!(
        (create.auth.kind.as_str(), create.auth.password.as_str()),
        ("basic", "{{password}}")
    );
    assert!(
        create
            .pre_script
            .contains("pm.variables.set(\"channel\", \"web\");")
    );
    assert!(create.pre_script.contains(
        "pm.request.headers.upsert({ key: \"X-Request-Id\", value: pm.variables.get(\"requestId\") })"
    ), "{}", create.pre_script);
    assert!(
        create
            .post_script
            .contains("pm.environment.set(\"orderId\", pm.response.json().id);")
    );

    let one = find(i, "Get one order");
    assert_eq!(one.url, "{{base_url}}/orders/{{orderId}}", "{format}");
    assert_eq!(
        (
            one.auth.kind.as_str(),
            one.auth.key.as_str(),
            one.auth.location.as_str()
        ),
        ("apikey", "api_key", "query")
    );

    let sign_in = find(i, "Sign in");
    assert_eq!(sign_in.auth.kind, "none", "{format}");
    assert_eq!(sign_in.body_mode, "form-urlencoded");
    assert_eq!(sign_in.body, "user=ada+lovelace");

    let upload = find(i, "Upload");
    assert_eq!(upload.body_mode, "form-data", "{format}");
    let file = &upload.form_data[1];
    assert_eq!(
        (file.kind.as_str(), file.file_name.as_str()),
        ("file", "invoice.pdf"),
        "{format}"
    );
    let a = &upload.auth;
    assert_eq!(
        (
            a.kind.as_str(),
            a.grant_type.as_str(),
            a.client_id.as_str(),
            a.client_secret.as_str()
        ),
        ("oauth2", "client_credentials", "cid", "shh"),
        "{format}"
    );
    assert_eq!(
        (a.scope.as_str(), a.client_auth.as_str()),
        ("orders:write", "body"),
        "{format}"
    );

    let search = find(i, "Search");
    assert_eq!(search.body_mode, "graphql", "{format}");
    let body: Value = serde_json::from_str(&search.body).unwrap();
    assert_eq!(body["variables"]["q"], "a", "{format}");
    // Inherits the collection's.
    assert_eq!(search.auth.kind, "inherit", "{format}");

    let envs: Vec<&str> = i.environments.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(envs, ["Development", "Production"], "{format}");
    let dev = &i.environments[0].variables;
    assert_eq!(
        (dev[0].key.as_str(), dev[0].value.as_str()),
        ("base_url", "https://dev.example.com")
    );
    assert_eq!(
        (dev[1].key.as_str(), dev[1].secret, dev[1].value.as_str()),
        ("token", true, "")
    );
    let left = i.left_out.join("\n");
    assert!(
        left.contains("Values of secret variables"),
        "{format}: {left}"
    );
    assert!(
        left.contains("Files attached to a body"),
        "{format}: {left}"
    );
    assert!(left.contains("Documentation"), "{format}: {left}");
    assert!(!left.contains("Scripts to check"), "{format}: {left}");
}

#[test]
fn a_bruno_collection_imports_the_same_from_each_of_its_formats() {
    check_bruno(&parse(&read("bruno-export.json")).unwrap(), "export");
    check_bruno(
        &parse(&read("bruno-opencollection.yml")).unwrap(),
        "opencollection",
    );
    check_bruno(&parse_zip(&zip_of("bruno-bru")).unwrap(), "bru zip");
    check_bruno(&parse_zip(&zip_of("bruno-yml")).unwrap(), "yml zip");
}

#[test]
fn an_insomnia_v5_export_imports() {
    let i = parse(&read("insomnia-v5.yaml")).unwrap();
    assert_eq!(i.collection.name, "Shop API");
    assert_eq!(
        pairs(&i.collection.variables),
        [("product.sku", "A1", true)]
    );
    let one = find(&i, "Get one order");
    assert_eq!(
        (one.folder.as_str(), one.url.as_str()),
        ("Orders", "{{base_url}}/orders/42")
    );
    assert_eq!(pairs(&one.params), [("expand", "items", true)]);
    assert_eq!(
        pairs(&one.headers),
        [
            ("X-Team", "orders", true),
            ("X-Request-Id", "{{$uuid}}", true)
        ]
    );
    assert_eq!(
        (one.auth.kind.as_str(), one.auth.token.as_str()),
        ("bearer", "{{token}}")
    );
    assert_eq!(one.pre_script, "pm.environment.set(\"seen\", \"1\");");
    assert_eq!(
        one.post_script,
        "pm.test(\"is ok\", () => pm.response.to.have.status(200));"
    );
    let create = find(&i, "Create order");
    assert_eq!(
        (create.auth.kind.as_str(), create.auth.password.as_str()),
        ("basic", "{{vault.password}}")
    );
    assert_eq!(create.body, "{\"sku\": \"{{product.sku}}\"}");
    assert_eq!(create.settings.encode_url, Some(false));
    assert_eq!(create.settings.follow_redirects, Some(false));
    let sign_in = find(&i, "Sign in");
    assert_eq!(
        (sign_in.auth.kind.as_str(), sign_in.body.as_str()),
        ("none", "user=ada+lovelace")
    );
    assert!(find(&i, "Feed").is_websocket());
    assert_eq!(i.collection.requests.len(), 4);
    let envs: Vec<&str> = i.environments.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(envs, ["Development", "Production"]);
    let left = i.left_out.join("\n");
    assert!(left.contains("gRPC requests: Stream"), "{left}");
    assert!(left.contains("Saved WebSocket messages: Feed"), "{left}");
    assert!(left.contains("Descriptions"), "{left}");
}

#[test]
fn an_insomnia_v4_export_imports() {
    let i = parse(&read("insomnia-v4.json")).unwrap();
    assert_eq!(i.collection.name, "Shop API");
    assert_eq!(pairs(&i.collection.variables), [("region", "eu", true)]);
    let names: Vec<&str> = i
        .collection
        .requests
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    // The folder and the WebSocket request have no sort key: they stay in the file's order.
    assert_eq!(names, ["List orders", "Create order", "Feed"]);
    let list = find(&i, "List orders");
    assert_eq!(
        (list.folder.as_str(), list.auth.kind.as_str()),
        ("Orders", "bearer")
    );
    assert_eq!(
        (list.url.as_str(), list.params[0].value.as_str()),
        ("{{base_url}}/orders", "10")
    );
    let create = find(&i, "Create order");
    assert_eq!(
        (create.auth.kind.as_str(), create.auth.value.as_str()),
        ("apikey", "{{key}}")
    );
    assert_eq!(create.pre_script, "pm.environment.set(\"a\", \"1\");");
    assert_eq!(find(&i, "Feed").messages[0].body, "{\"hi\": true}");
    assert_eq!(i.environments[0].name, "Development");
}

/// Insomnia sends the query written in the URL and the listed parameters, both.
#[test]
fn an_insomnia_url_keeps_its_query_beside_the_listed_parameters() {
    let data = r#"{"_type": "export", "__export_format": 4, "resources": [
        {"_id": "wrk_1", "_type": "workspace", "name": "W"},
        {"_id": "req_1", "_type": "request", "parentId": "wrk_1", "name": "Search", "method": "GET",
         "url": "https://api.test/search?version=2&q=a",
         "parameters": [{"name": "page", "value": "1"}, {"name": "debug", "value": "1", "disabled": true}]}
    ]}"#;
    let i = parse(data).unwrap();
    let r = find(&i, "Search");
    assert_eq!(r.url, "https://api.test/search");
    assert_eq!(
        pairs(&r.params),
        [
            ("version", "2", true),
            ("q", "a", true),
            ("page", "1", true),
            ("debug", "1", false)
        ]
    );
}

/// A script with a number JavaScript refuses would lose all of its tests.
#[test]
fn a_bruno_assertion_with_leading_zeros_is_a_number_javascript_reads() {
    let bru = "meta {\n  name: Codes\n  type: http\n}\n\nget {\n  url: https://api.test\n}\n\nassert {\n  res.body.a: eq 007\n  res.body.b: eq -010.5\n  res.body.c: eq 0.5\n  res.body.d: eq 0\n}\n";
    let i = parse_zip(&zipped(&[
        (
            "c/bruno.json",
            r#"{"version": "1", "name": "C", "type": "collection"}"#,
        ),
        ("c/Codes.bru", bru),
    ]))
    .unwrap();
    let code = &find(&i, "Codes").post_script;
    for want in ["eql(7)", "eql(-10.5)", "eql(0.5)", "eql(0)"] {
        assert!(code.contains(want), "{want} in {code}");
    }
}

#[test]
fn postman_and_requara_files_still_import() {
    let pm = r#"{"info":{"name":"P","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},"item":[{"name":"r","request":"https://x.test"}]}"#;
    let i = parse(pm).unwrap();
    assert_eq!(
        (i.collection.name.as_str(), i.collection.requests.len()),
        ("P", 1)
    );
    let zip = files::export_files(&i.collection).unwrap();
    assert_eq!(parse_zip(&zip).unwrap().collection.requests.len(), 1);
    assert!(
        parse("not a collection")
            .unwrap_err()
            .starts_with("this isn't a Postman, Bruno or Insomnia collection")
    );
    assert!(
        parse("{}")
            .unwrap_err()
            .starts_with("this isn't a Postman, Bruno or Insomnia collection")
    );
}

#[test]
fn a_file_that_can_not_be_read_says_why() {
    let error = parse("{\"info\": oops").unwrap_err();
    assert!(error.contains("Bruno or Insomnia"), "{error}");
    assert!(error.contains("isn't valid JSON"), "{error}");
    let half = parse(r#"{"item": 1}"#).unwrap_err();
    assert!(half.starts_with("not a Postman collection"), "{half}");
}

#[test]
fn what_would_take_too_much_memory_is_refused() {
    let tiny = format!("{{\"name\":\"x\",\"items\":[{}0]}}", "0,".repeat(1_100_000));
    assert!(parse(&tiny).unwrap_err().contains("at most 1000000 values"));
    let aliases = format!(
        "opencollection: 1.0.0\nx: &x {}\ny: [{}]\n",
        "x".repeat(1 << 20),
        "*x,".repeat(100)
    );
    assert!(parse(&aliases).unwrap_err().contains("at most 50 MB"));
    // A folder's script is copied onto each request: the copies count.
    let requests =
        vec![r#"{"type":"http-request","name":"r","request":{"url":"u"}}"#; 200].join(",");
    let copied = format!(
        r#"{{"name":"x","items":[{{"type":"folder","name":"f","root":{{"request":{{"script":{{"req":"{}"}}}}}},"items":[{requests}]}}]}}"#,
        "a".repeat(400_000)
    );
    assert!(parse(&copied).unwrap_err().contains("at most 50 MB"));
    let lines = format!(
        "meta {{\n  name: r\n}}\nget {{\n  url: u\n}}\n{}",
        "\n".repeat(1_100_000)
    );
    let zip = zipped(&[("bruno.json", "{}"), ("r.bru", &lines)]);
    assert!(parse_zip(&zip).unwrap_err().contains("at most"));
    let big = "x".repeat(21 << 20);
    let zip = zipped(&[("bruno.json", "{}"), ("r.bru", &big)]);
    assert!(parse_zip(&zip).unwrap_err().contains("too large"));
    // Parent ids that go round in a circle end.
    let cycle = r#"{"__export_format":4,"resources":[{"_id":"w","_type":"workspace","name":"w"},
        {"_id":"a","_type":"request_group","parentId":"w","name":"a"},{"_id":"a","_type":"request_group","parentId":"a","name":"a"}]}"#;
    assert!(parse(cycle).unwrap().collection.requests.is_empty());
}

#[test]
fn a_bru_file_is_read_as_bruno_writes_it() {
    let text = "meta {\n  name: r\n  type: http\n}\n\nget {\n  url: https://x.test\n  body: text\n  auth: none\n}\n\nheaders {\n  @description('''\n    Two\n    lines\n  ''')\n  \"a:b\": 1\n  ~off: '''\n    x\n    y\n  '''\n}\n\nbody:text {\n  one\n  }\n    two\n}\n";
    let (meta, request) = bru::parse(text);
    assert_eq!(meta["name"], "r");
    assert_eq!(request["headers"][0]["name"], "a:b");
    assert_eq!(request["headers"][1]["value"], "x\ny");
    assert_eq!(request["headers"][1]["enabled"], false);
    assert_eq!(request["body"]["text"], "one\n}\n  two");
}
