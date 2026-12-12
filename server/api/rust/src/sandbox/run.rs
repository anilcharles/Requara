//! The run loop of the sandbox (sandbox.go: Run, RunWith and runOnce). Inside
//! the sandbox pm.sendRequest has no network: a call not answered yet stops the
//! script, the sender makes the request, and the script runs again from the start.
//!
//! run and run_with block the calling thread for up to the 2 s limit (more with
//! sub-requests). Async code uses run_async or run_with_async, which move the run to
//! the blocking pool.

use super::clean_err;
use super::code::build_code;
use super::engine::{self, EvalError, TIME_LIMIT};
use super::types::{Input, MAX_SUB_REQUESTS, Output, SubRequest, SubResponse, Vars};

/// Sends a script's pm.sendRequest calls.
pub type Sender<'a> = dyn FnMut(SubRequest) -> SubResponse + 'a;

/// Runs script on the blocking thread pool, with no sender. Use this from async
/// code: a run can take up to the 2 s limit and must not hold an async worker.
pub async fn run_async(script: String, input: Input) -> Result<Output, String> {
    run_with_async(script, input, None).await
}

/// Runs script on the blocking thread pool, sending its pm.sendRequest calls with
/// send (which must be Send: it runs on another thread). Use this from async code.
pub async fn run_with_async(
    script: String,
    input: Input,
    send: Option<Box<dyn FnMut(SubRequest) -> SubResponse + Send>>,
) -> Result<Output, String> {
    run_with_async_cancel(script, input, send, None).await
}

/// As run_with_async, but a run whose cancel flag is set (the client went away)
/// stops before its next pm.sendRequest, as Go stops on ctx.Done.
pub async fn run_with_async_cancel(
    script: String,
    input: Input,
    send: Option<Box<dyn FnMut(SubRequest) -> SubResponse + Send>>,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
) -> Result<Output, String> {
    tokio::task::spawn_blocking(move || {
        let mut send = send;
        run_inner(
            &script,
            input,
            send.as_mut().map(|b| b.as_mut() as &mut Sender<'_>),
            cancel.as_deref(),
        )
    })
    .await
    .map_err(|e| format!("sandbox run stopped: {e}"))?
}

/// Runs script with no sender: a pm.sendRequest call is an error.
pub fn run(script: &str, input: Input) -> Result<Output, String> {
    run_with(script, input, None)
}

/// Runs script, sending its pm.sendRequest calls with send. Only the last
/// run's results count.
pub fn run_with(
    script: &str,
    input: Input,
    send: Option<&mut Sender<'_>>,
) -> Result<Output, String> {
    run_inner(script, input, send, None)
}

fn run_inner(
    script: &str,
    mut input: Input,
    mut send: Option<&mut Sender<'_>>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Output, String> {
    input.responses.clear();
    loop {
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::SeqCst)) {
            return Err("sandbox run cancelled".to_string());
        }
        let mut out = run_once(script, &input)?;
        let Some(pending) = out.pending.take() else {
            return Ok(out);
        };
        let Some(send) = send.as_mut() else {
            out.error = "pm.sendRequest isn't available here".to_string();
            return Ok(out);
        };
        if input.responses.len() >= MAX_SUB_REQUESTS {
            if out.error.is_empty() {
                out.error = "pm.sendRequest: stopped".to_string();
            }
            return Ok(out);
        }
        input.responses.push(send(pending));
    }
}

fn run_once(script: &str, input: &Input) -> Result<Output, String> {
    if script.trim().is_empty() {
        return Ok(Output {
            request: input.request.clone(),
            env: Vars::new(),
            ..Output::default()
        });
    }
    engine::warm();
    let code = build_code(script, input);
    match engine::eval(&code) {
        Ok(text) => {
            let out: Output = serde_json::from_str(&replace_lone_surrogates(&text))
                .map_err(|e| format!("read script result: {e}"))?;
            Ok(out)
        }
        Err(EvalError::TimedOut) => Ok(failed(
            input,
            format!("script timed out after {}s", TIME_LIMIT.as_secs()),
        )),
        Err(EvalError::Failed(msg)) => Ok(failed(input, clean_err(&msg))),
        Err(EvalError::Start(msg)) => Err(msg),
    }
}

fn failed(input: &Input, error: String) -> Output {
    Output {
        request: input.request.clone(),
        env: Vars::new(),
        error,
        ..Output::default()
    }
}

/// Replaces each unpaired UTF-16 surrogate escape (\uD83D alone) with U+FFFD,
/// as Go does when it reads the result; QuickJS writes one for a string cut
/// inside a character, and serde_json rejects it.
pub(crate) fn replace_lone_surrogates(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let hex = |s: &[u8]| -> Option<u32> {
        std::str::from_utf8(s)
            .ok()
            .and_then(|h| u32::from_str_radix(h, 16).ok())
    };
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            let ch_len = text[i..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&text[i..i + ch_len]);
            i += ch_len;
            continue;
        }
        if b[i + 1] != b'u' || i + 6 > b.len() {
            out.push_str(&text[i..i + 2]);
            i += 2;
            continue;
        }
        let Some(unit) = hex(&b[i + 2..i + 6]) else {
            out.push_str(&text[i..i + 2]);
            i += 2;
            continue;
        };
        match unit {
            0xD800..=0xDBFF => {
                let paired = i + 12 <= b.len()
                    && b[i + 6] == b'\\'
                    && b[i + 7] == b'u'
                    && hex(&b[i + 8..i + 12]).is_some_and(|lo| (0xDC00..=0xDFFF).contains(&lo));
                if paired {
                    out.push_str(&text[i..i + 12]);
                    i += 12;
                } else {
                    out.push_str("\\uFFFD");
                    i += 6;
                }
            }
            0xDC00..=0xDFFF => {
                out.push_str("\\uFFFD");
                i += 6;
            }
            _ => {
                out.push_str(&text[i..i + 6]);
                i += 6;
            }
        }
    }
    out
}

#[cfg(test)]
mod surrogate_tests {
    use super::replace_lone_surrogates;

    #[test]
    fn a_lone_surrogate_escape_becomes_the_replacement_character() {
        assert_eq!(
            replace_lone_surrogates(r#"{"a":"\ud83d"}"#),
            "{\"a\":\"\\uFFFD\"}"
        );
        assert_eq!(replace_lone_surrogates(r#""\udc00""#), "\"\\uFFFD\"");
    }

    #[test]
    fn a_pair_and_plain_escapes_are_kept() {
        let pair = r#""😀 é""#;
        assert_eq!(replace_lone_surrogates(pair), pair);
        assert_eq!(replace_lone_surrogates(r#""\\ud83d""#), r#""\\ud83d""#);
    }
}
