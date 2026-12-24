//! The iteration data of `run --data`: a CSV file with a header row, or a JSON array of objects.

use std::path::Path;

use crate::client::{Result, array};
use crate::csv;
use crate::json::{self, Value, map};

/// The rows, each an object of texts.
pub fn read(path: &str) -> Result<Value> {
    let raw = std::fs::read(path).map_err(|e| format!("open {path}: {}", os_error(&e)))?;
    let is_json = Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
    if is_json {
        return rows(&raw)
            .map_err(|e| format!("{path}: a JSON data file is an array of objects: {e}"));
    }
    let records = csv::read(&String::from_utf8_lossy(&raw)).map_err(|e| format!("{path}: {e}"))?;
    let [header, records @ ..] = records.as_slice() else {
        return Err(no_rows(path));
    };
    if records.is_empty() {
        return Err(no_rows(path));
    }
    let row = |record: &Vec<String>| {
        let mut row = map(vec![]);
        for (name, text) in header.iter().zip(record) {
            row.set(name.trim(), text.as_str().into());
        }
        row
    };
    Ok(Value::Arr(records.iter().map(row).collect()))
}

fn no_rows(path: &str) -> String {
    format!("{path}: needs a header row and at least one data row")
}

fn rows(raw: &[u8]) -> Result<Value> {
    let rows = json::parse(raw).map_err(|e| e.to_string())?;
    let rows = array(rows, "map[string]interface {}")?
        .into_iter()
        .map(|row| match row {
            Value::Obj(fields) => map(fields.into_iter().map(as_text).collect()),
            _ => map(vec![]),
        });
    Ok(Value::Arr(rows.collect()))
}

/// Text as it is; anything else as its JSON.
fn as_text((name, v): (String, Value)) -> (String, Value) {
    let text = match v {
        Value::Str(s) => s,
        v => v.compact(),
    };
    (name, text.into())
}

/// The system's message as Go prints it: "no such file or directory".
pub fn os_error(e: &std::io::Error) -> String {
    let s = e.to_string();
    let s = s.split(" (os error").next().unwrap_or(&s);
    if cfg!(windows) {
        return s.to_string();
    }
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}
