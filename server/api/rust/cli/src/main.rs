//! requara-cli runs Requara collections from the command line and CI, like Newman or the
//! Postman CLI. It runs them on your organization's Requara server with an API key (scopes
//! collections:read and runs:write, and environments:read for --env).
//!
//! ```text
//! requara-cli run "Orders API" --env Staging --data users.csv --reporter junit --out results.xml
//! ```
//!
//! Settings can also come from REQUARA_URL, REQUARA_API_KEY and REQUARA_WORKSPACE. It exits
//! with 1 when a test fails or a request errors, so CI fails too, and with 2 when it could not
//! run at all.

mod client;
mod csv;
mod data;
mod flags;
mod json;
mod mcp;
mod report;

use std::io::Write;
use std::process::ExitCode;

use reqwest::Method;

use client::{Client, Result, array, path_escape};
use flags::Flags;
use json::{Value, map};
use report::Run;

const USAGE: &str = r#"Run Requara collections from the command line and CI.

Usage:
  requara-cli run <collection> [flags]     run a collection (name or id; "Scratch" for loose requests)
  requara-cli collections [flags]          list the collections you can run
  requara-cli mcp [flags]                  MCP server over stdio, for Claude Code, Codex and other MCP clients:
                                           claude mcp add requara -- requara-cli mcp --server URL --key KEY
                                           codex mcp add requara -- requara-cli mcp --server URL --key KEY
                                           (turn on MCP access in Requara Settings first)

Flags:
  --server URL        your Requara server (env REQUARA_URL)
  --key KEY           an API key with collections:read and runs:write, plus environments:read for --env (env REQUARA_API_KEY)
  --workspace ID      the workspace (env REQUARA_WORKSPACE; default: your current one)
  --env NAME          environment name or id
  --data FILE         CSV or JSON file: one iteration per row, columns become variables
  --iterations N      how many times to run (default: one per data row, else 1)
  --delay MS          wait between iterations
  --reporter NAME     cli (default), junit or json
  --out FILE          write the report to FILE instead of standard output
"#;

/// Only the part in use takes memory.
const STACK: usize = 64 << 20;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    // A thread of its own for the stack: JSON may be nested 10,000 deep, and the main thread's
    // stack is only 1 MB on Windows.
    let outcome = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || run(&args))
        .map_err(|e| e.to_string())
        .and_then(|t| t.join().map_err(|_| "stopped unexpectedly".to_string())?);
    match outcome {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("requara-cli: {e}");
            ExitCode::from(2)
        }
    }
}

/// Runs a command. False means that the collection ran and something in it failed.
fn run(args: &[String]) -> Result<bool> {
    let command = match args.first().map(String::as_str) {
        None | Some("-h" | "--help" | "help") => {
            print(USAGE);
            return Ok(true);
        }
        Some(c) => c,
    };
    let env = |name: &str| std::env::var(name).unwrap_or_default();
    let flags = Flags::parse(&args[1..], env).inspect_err(|e| {
        if !e.contains("help requested") {
            eprintln!("{e}");
        }
        eprint!("{USAGE}");
    })?;
    if flags.server.is_empty() || flags.key.is_empty() {
        return Err("set --server and --key (or REQUARA_URL and REQUARA_API_KEY)".into());
    }
    let client_name = if command == "mcp" { "mcp" } else { "" };
    let client = Client::new(
        &flags.server,
        flags.key.clone(),
        flags.workspace.clone(),
        client_name,
    )?;
    if command == "mcp" {
        let (stdin, stdout) = (std::io::stdin().lock(), std::io::stdout().lock());
        mcp::serve(&client, stdin, stdout, "requara-cli")?;
        return Ok(true);
    }

    let collections = array(client.get("/api/collections")?, "main.collection")?;
    match command {
        "collections" => {
            for c in &collections {
                print(&format!(
                    "{:<38} {:<11} {}\n",
                    c.text("id"),
                    c.text("kind"),
                    c.text("name")
                ));
            }
            Ok(true)
        }
        "run" => run_collection(&client, &flags, &collections),
        _ => Err(format!(
            "unknown command \"{command}\" (run, collections, mcp)"
        )),
    }
}

fn run_collection(client: &Client, flags: &Flags, collections: &[Value]) -> Result<bool> {
    let [name] = flags.positional.as_slice() else {
        return Err(r#"name the collection to run: requara-cli run "Orders API""#.into());
    };
    let target = collections
        .iter()
        .find(|c| is_named(c, name))
        .map(|c| c.text("id"))
        .filter(|id| !id.is_empty())
        .ok_or_else(|| format!("no collection \"{name}\" (see requara-cli collections)"))?;
    let mut body = map(vec![
        ("iterations".into(), flags.iterations.into()),
        ("delayMs".into(), flags.delay.into()),
    ]);
    if !flags.env.is_empty() {
        let environments = client.get("/api/environments")?;
        let id = environments
            .items("items")
            .iter()
            .rfind(|e| is_named(e, &flags.env))
            .map(|e| e.text("id"))
            .filter(|id| !id.is_empty())
            .ok_or_else(|| format!("no environment \"{}\"", flags.env))?;
        body.set("environmentId", id.into());
    }
    if !flags.data.is_empty() {
        body.set("data", data::read(&flags.data)?);
    }
    let path = format!("/api/collections/{}/run", path_escape(target));
    let res = Run::new(client.call(Method::POST, &path, Some(&body))?)?;

    let report = match flags.reporter.as_str() {
        "json" => res.json(),
        "junit" => res.junit(name),
        _ => res.cli(),
    };
    if flags.out.is_empty() {
        print(&report);
    } else {
        std::fs::write(&flags.out, report)
            .map_err(|e| format!("open {}: {}", flags.out, data::os_error(&e)))?;
        if flags.reporter != "cli" {
            print(&res.cli());
        }
    }
    Ok(!res.failed())
}

/// Whether a collection or environment is the one asked for, by id or by name in any case.
fn is_named(v: &Value, name: &str) -> bool {
    v.text("id") == name || same_name(v.text("name"), name)
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Standard output, without a panic when the reader has gone away.
fn print(s: &str) {
    let _ = std::io::stdout().write_all(s.as_bytes());
}
