//! A .zip of a Bruno collection's folder: `bruno.json` with .bru files, or `opencollection.yml`
//! with .yml files. Environments are in `environments/`, and a folder's own settings in
//! `folder.bru` or `folder.yml`.

use std::collections::BTreeMap;
use std::io::Cursor;

use serde_json::Value;

use super::{Builder, Imported, MAX_DEPTH, Node, Shared, at, bru, bruno, text, too_many_values};
use crate::core::files::{Budget, entry_name, read_entry};

type Archive<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;

/// A folder of the collection: its files by name, and its folders.
#[derive(Default)]
struct Dir {
    files: BTreeMap<String, String>,
    dirs: BTreeMap<String, Dir>,
}

struct Reader<'a> {
    archive: Archive<'a>,
    budget: Budget,
    b: Builder,
    yml: bool,
}

/// None when the zip isn't a Bruno collection.
pub(super) fn bruno(data: &[u8]) -> Result<Option<Imported>, String> {
    let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(data)) else {
        return Ok(None); // the reader of Requara's files says so
    };
    let mut names = Vec::new();
    for i in 0..archive.len() {
        let f = archive.by_index(i).map_err(|e| e.to_string())?;
        if !f.is_dir() {
            names.push(entry_name(&f)?);
        }
    }
    let skipped = |n: &str| {
        n.split('/')
            .any(|p| p == "node_modules" || p == ".git" || p == "__MACOSX")
    };
    // The shallowest root, and Requara's own collection.yaml wins over it.
    let root = names
        .iter()
        .filter(|n| !skipped(n))
        .filter_map(|n| {
            let (dir, file) = n.rsplit_once('/').unwrap_or(("", n));
            matches!(
                file,
                "bruno.json" | "opencollection.yml" | "collection.yaml"
            )
            .then_some((n.matches('/').count(), file != "collection.yaml", dir, file))
        })
        .min();
    let Some((_, true, root, marker)) = root else {
        return Ok(None);
    };
    let prefix = if root.is_empty() {
        String::new()
    } else {
        format!("{root}/")
    };
    let mut tree = Dir::default();
    for name in &names {
        let Some(rel) = name.strip_prefix(&prefix).filter(|r| !skipped(r)) else {
            continue;
        };
        let mut parts: Vec<&str> = rel.split('/').collect();
        let file = parts.pop().unwrap_or_default();
        if parts.len() > MAX_DEPTH {
            return Err(format!("folders are nested more than {MAX_DEPTH} deep"));
        }
        let dir = parts
            .iter()
            .fold(&mut tree, |d, p| d.dirs.entry(p.to_string()).or_default());
        dir.files.insert(file.to_string(), name.clone());
    }
    let mut reader = Reader {
        archive,
        budget: Budget::new(),
        b: Builder::default(),
        yml: marker == "opencollection.yml",
    };
    reader.collection(tree).map(Some)
}

impl Reader<'_> {
    fn read(&mut self, name: &str) -> Result<String, String> {
        let bytes = read_entry(&mut self.archive, name, &mut self.budget)?;
        String::from_utf8(bytes).map_err(|_| format!("{name} is not text"))
    }

    fn yaml(&mut self, name: &str) -> Result<Value, String> {
        let data = self.read(name)?;
        self.budget.count_values(&data)?;
        serde_yaml_ng::from_str(&data).map_err(|e| format!("{name}: {e}"))
    }

    /// A .bru file, counted as its lines are: each is at most a row.
    fn bru_text(&mut self, name: &str) -> Result<String, String> {
        let data = self.read(name)?;
        self.budget
            .count_lines(&data)
            .map_err(|_| too_many_values())?;
        Ok(data)
    }

    fn collection(&mut self, mut tree: Dir) -> Result<Imported, String> {
        let environments = tree.dirs.remove("environments").unwrap_or_default();
        if self.yml {
            let name = tree.files.remove("opencollection.yml").unwrap_or_default();
            let v = self.yaml(&name)?;
            self.b.name = at(&v, &["info", "name"]);
            bruno::oc_root(&mut self.b, &v);
        } else {
            let name = tree.files.remove("bruno.json").unwrap_or_default();
            let data = self.read(&name)?;
            super::check_json(&data)?;
            let config: Value =
                serde_json::from_str(&data).map_err(|e| format!("bruno.json: {e}"))?;
            self.b.name = text(config.get("name"));
            bruno::config(&mut self.b, &config);
            if let Some(name) = tree.files.remove("collection.bru") {
                let data = self.bru_text(&name)?;
                let (_, request) = bru::parse(&data);
                bruno::collection_root(&mut self.b, &with_auth_mode(request));
            }
        }
        for (file, name) in &environments.files {
            if self.yml && file.ends_with(".yml") {
                let v = self.yaml(name)?;
                bruno::oc_environment(&mut self.b, &v, file.trim_end_matches(".yml"));
            } else if !self.yml && file.ends_with(".bru") {
                let data = self.bru_text(name)?;
                let variables = bru::parse_environment(&data);
                bruno::environment(&mut self.b, file.trim_end_matches(".bru"), &variables);
            }
        }
        self.b.nodes = self.dir(tree)?;
        std::mem::take(&mut self.b).finish()
    }

    /// The requests and folders of a folder, in Bruno's order: folders, then requests, each by
    /// their number and name.
    fn dir(&mut self, dir: Dir) -> Result<Vec<Node>, String> {
        let extension = if self.yml { ".yml" } else { ".bru" };
        let mut folders: Vec<(i64, String, Node)> = Vec::new();
        for (dir_name, mut sub) in dir.dirs {
            let own = sub.files.remove(&format!("folder{extension}"));
            let (mut name, mut seq, mut shared) = (dir_name, i64::MAX, Shared::default());
            if let Some(file) = own {
                if self.yml {
                    let v = self.yaml(&file)?;
                    let given = at(&v, &["info", "name"]);
                    if !given.is_empty() {
                        name = given;
                    }
                    seq = at(&v, &["info", "seq"]).parse().unwrap_or(seq);
                    shared = bruno::oc_folder(&mut self.b, &v, &name);
                } else {
                    let data = self.bru_text(&file)?;
                    let (meta, request) = bru::parse(&data);
                    let given = text(meta.get("name"));
                    if !given.is_empty() {
                        name = given;
                    }
                    seq = text(meta.get("seq")).parse().unwrap_or(seq);
                    shared = bruno::export_folder(&mut self.b, &with_auth_mode(request), &name);
                }
            }
            let children = self.dir(sub)?;
            // A folder of other things, like a README's pictures, is no folder of requests.
            if children.is_empty() {
                continue;
            }
            folders.push((
                seq,
                name.clone(),
                Node::Folder {
                    name,
                    shared,
                    children,
                },
            ));
        }
        let mut requests: Vec<(i64, String, Node)> = Vec::new();
        for (file, path) in dir.files {
            let Some(stem) = file.strip_suffix(extension) else {
                continue;
            };
            let (seq, name, request) = if self.yml {
                let v = self.yaml(&path)?;
                if v.get("info").is_none() {
                    continue;
                }
                let mut name = at(&v, &["info", "name"]);
                if name.is_empty() {
                    name = stem.to_string();
                }
                let seq = at(&v, &["info", "seq"]).parse().unwrap_or(i64::MAX);
                (seq, name.clone(), bruno::oc_request(&mut self.b, &v, name))
            } else {
                let data = self.bru_text(&path)?;
                let (meta, request) = bru::parse(&data);
                if request.get("url").is_none() {
                    continue;
                }
                let mut name = text(meta.get("name"));
                if name.is_empty() {
                    name = stem.to_string();
                }
                let seq = text(meta.get("seq")).parse().unwrap_or(i64::MAX);
                let kind = match text(meta.get("type")).as_str() {
                    "" => "http-request".to_string(),
                    other => format!("{other}-request"),
                };
                let mut item = serde_json::json!({"type": kind, "request": request});
                if let Some(settings) = item["request"].get("settings").cloned() {
                    item["settings"] = settings;
                }
                (
                    seq,
                    name.clone(),
                    bruno::export_request(&mut self.b, &item, name),
                )
            };
            if let Some(r) = request {
                requests.push((seq, name, Node::Request(Box::new(r))));
            }
        }
        folders.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        requests.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        Ok(folders
            .into_iter()
            .chain(requests)
            .map(|(_, _, n)| n)
            .collect())
    }
}

/// A folder.bru or collection.bru names its auth mode in an `auth` block, and may have none.
fn with_auth_mode(mut request: Value) -> Value {
    if request["auth"].get("mode").is_none()
        && let Some(auth) = request.get_mut("auth").and_then(Value::as_object_mut)
    {
        auth.clear();
    }
    request
}
