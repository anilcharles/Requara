//! The command line, read as Go's flag package reads it: `-name value`, `--name value` or
//! `--name=value`, before or after the collection's name.

use crate::client::Result;

pub struct Flags {
    pub server: String,
    pub key: String,
    pub workspace: String,
    pub env: String,
    pub data: String,
    pub iterations: i64,
    pub delay: i64,
    pub reporter: String,
    pub out: String,
    /// What is not a flag: the collection to run.
    pub positional: Vec<String>,
}

impl Flags {
    /// Settings not on the command line come from env (REQUARA_URL and the like).
    pub fn parse(args: &[String], env: impl Fn(&str) -> String) -> Result<Self> {
        let mut f = Self {
            server: env("REQUARA_URL"),
            key: env("REQUARA_API_KEY"),
            workspace: env("REQUARA_WORKSPACE"),
            env: String::new(),
            data: String::new(),
            iterations: 0,
            delay: 0,
            reporter: "cli".into(),
            out: String::new(),
            positional: vec![],
        };
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if arg == "--" {
                // Go ends the flags here, takes the next word as the name, and reads on.
                f.positional.extend(args.next().cloned());
                continue;
            }
            if arg.len() < 2 || !arg.starts_with('-') {
                f.positional.push(arg.clone());
                continue;
            }
            let name = arg.strip_prefix("--").unwrap_or(&arg[1..]);
            if name.starts_with(['-', '=']) {
                return Err(format!("bad flag syntax: {arg}"));
            }
            let (name, given) = match name.split_once('=') {
                Some((name, v)) => (name, Some(v.to_string())),
                None => (name, None),
            };
            if !f.known(name) {
                return Err(match name {
                    "h" | "help" => "flag: help requested".into(),
                    _ => format!("flag provided but not defined: -{name}"),
                });
            }
            let value = given
                .or_else(|| args.next().cloned())
                .ok_or_else(|| format!("flag needs an argument: -{name}"))?;
            f.set(name, value)?;
        }
        Ok(f)
    }

    fn known(&mut self, name: &str) -> bool {
        self.text(name).is_some() || self.number(name).is_some()
    }

    fn text(&mut self, name: &str) -> Option<&mut String> {
        Some(match name {
            "server" => &mut self.server,
            "key" => &mut self.key,
            "workspace" => &mut self.workspace,
            "env" => &mut self.env,
            "data" => &mut self.data,
            "reporter" => &mut self.reporter,
            "out" => &mut self.out,
            _ => return None,
        })
    }

    fn number(&mut self, name: &str) -> Option<&mut i64> {
        Some(match name {
            "iterations" => &mut self.iterations,
            "delay" => &mut self.delay,
            _ => return None,
        })
    }

    fn set(&mut self, name: &str, value: String) -> Result<()> {
        if let Some(n) = self.number(name) {
            *n = go_int(&value)
                .map_err(|why| format!("invalid value \"{value}\" for flag -{name}: {why}"))?;
        } else if let Some(s) = self.text(name) {
            *s = value;
        }
        Ok(())
    }
}

/// Go's strconv.ParseInt with base 0: 10, 0x10, 0b1010, 0o7, 07 and 1_000.
fn go_int(s: &str) -> std::result::Result<i64, &'static str> {
    const BAD: &str = "parse error";
    let (negative, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let lower = digits.to_ascii_lowercase();
    let (base, body) = match lower.as_bytes() {
        [b'0', b'x', ..] => (16, &lower[2..]),
        [b'0', b'b', ..] => (2, &lower[2..]),
        [b'0', b'o', ..] => (8, &lower[2..]),
        [b'0', _, ..] => (8, &lower[1..]),
        _ => (10, &lower[..]),
    };
    // An underscore stands between digits, or after the base's prefix.
    let plain = body.replace('_', "");
    let misplaced = body.ends_with('_')
        || body.contains("__")
        || (base == 10 && body.starts_with('_'))
        || plain.is_empty()
        || !plain.chars().all(|c| c.is_digit(base));
    if misplaced {
        return Err(BAD);
    }
    let n = i128::from_str_radix(&plain, base).map_err(|_| "value out of range")?;
    i64::try_from(if negative { -n } else { n }).map_err(|_| "value out of range")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_as_go_reads_them() {
        for (s, want) in [
            ("12", Ok(12)),
            ("-3", Ok(-3)),
            ("+3", Ok(3)),
            ("0x1F", Ok(31)),
            ("010", Ok(8)),
            ("0", Ok(0)),
            ("0b11", Ok(3)),
            ("1_000", Ok(1000)),
            ("0x_1", Ok(1)),
            ("_1", Err("parse error")),
            ("1__0", Err("parse error")),
            ("", Err("parse error")),
            ("-", Err("parse error")),
            ("many", Err("parse error")),
            ("1.5", Err("parse error")),
            ("9223372036854775808", Err("value out of range")),
        ] {
            assert_eq!(go_int(s), want, "{s}");
        }
    }
}
