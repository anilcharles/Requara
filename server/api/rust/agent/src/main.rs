//! requara-agent lets Requara in the browser send requests from this computer without the
//! browser's limits (CORS, cookies, localhost), like the Postman Agent. It listens on
//! 127.0.0.1 only.
//!
//! A web page can only use it with the pairing token it prints (paste it into Requara →
//! Preferences → Local agent once), so other websites can't use it to reach this computer or
//! its network.

mod api;
mod send;
mod token;

use std::process::ExitCode;

use requara_engine::runner::native::Runner;
use tokio::net::TcpListener;

const USAGE: &str = "\
Usage of requara-agent:
  -addr string
    \twhere to listen (keep it on 127.0.0.1) (default \"127.0.0.1:47321\")
  -new-token
    \tmake a new pairing token (unpairs every browser)
";

#[derive(Debug, PartialEq)]
struct Options {
    addr: String,
    new_token: bool,
}

/// Reads the command line; None asks for the help.
fn options(args: impl IntoIterator<Item = String>) -> Result<Option<Options>, String> {
    let mut o = Options {
        addr: "127.0.0.1:47321".into(),
        new_token: false,
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let name = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-'));
        let (name, value) = match name.and_then(|n| n.split_once('=')) {
            Some((n, v)) => (Some(n), Some(v.to_string())),
            None => (name, None),
        };
        match (name, value) {
            (Some("addr"), value) => {
                o.addr = value
                    .or_else(|| args.next())
                    .ok_or("flag needs an argument: -addr")?;
            }
            (Some("new-token"), None) => o.new_token = true,
            (Some("new-token"), Some(v)) => {
                o.new_token = v
                    .parse()
                    .map_err(|_| format!("invalid boolean value {v:?} for -new-token"))?;
            }
            (Some("h" | "help"), _) => return Ok(None),
            _ => return Err(format!("unknown argument: {arg}")),
        }
    }
    Ok(Some(o))
}

/// Whether addr is on this computer's loopback interface.
fn local_only(addr: &str) -> bool {
    ["127.0.0.1:", "localhost:", "[::1]:"]
        .iter()
        .any(|host| addr.starts_with(host))
}

#[tokio::main]
async fn main() -> ExitCode {
    let o = match options(std::env::args().skip(1)) {
        Ok(Some(o)) => o,
        Ok(None) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprint!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(o).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("requara-agent: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(o: Options) -> Result<(), String> {
    if !local_only(&o.addr) {
        return Err("it only listens on this computer (127.0.0.1)".into());
    }
    let token = token::load(&token::file(), o.new_token)
        .map_err(|e| format!("keep the pairing token in {}: {e}", token::file().display()))?;
    let listener = TcpListener::bind(&o.addr)
        .await
        .map_err(|e| format!("listen on {}: {e}", o.addr))?;
    println!(
        "Requara agent listening on http://{}\n\nPairing token (paste it in Requara → Preferences → Local agent):\n\n  {token}\n",
        o.addr
    );
    let runner = Runner::from_env(true, |name| std::env::var(name).unwrap_or_default());
    requara_serve::serve(
        listener,
        api::router(token, runner),
        api::LIMITS,
        std::future::pending(),
    )
    .await
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<Option<Options>, String> {
        options(args.iter().map(|a| a.to_string()))
    }

    #[test]
    fn it_listens_on_this_computer_only() {
        for addr in ["127.0.0.1:47321", "localhost:9000", "[::1]:47321"] {
            assert!(local_only(addr), "{addr}");
        }
        for addr in [
            "0.0.0.0:47321",
            ":47321",
            "192.168.1.10:47321",
            "127.0.0.1.evil.test:80",
            "",
        ] {
            assert!(!local_only(addr), "{addr}");
        }
    }

    #[test]
    fn the_command_line() {
        let want = |addr: &str, new_token| {
            Ok(Some(Options {
                addr: addr.into(),
                new_token,
            }))
        };
        assert_eq!(read(&[]), want("127.0.0.1:47321", false));
        assert_eq!(
            read(&["-new-token", "-addr", "localhost:1"]),
            want("localhost:1", true)
        );
        assert_eq!(read(&["--addr=[::1]:2"]), want("[::1]:2", false));
        assert_eq!(read(&["-h"]), Ok(None));
        for bad in [&["-addr"][..], &["serve"], &["-token"], &["-new-token=x"]] {
            assert!(read(bad).is_err(), "{bad:?}");
        }
    }
}
