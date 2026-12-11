//! The run loop of the sandbox (sandbox.go: Run, RunWith and runOnce). Inside
//! the sandbox pm.sendRequest has no network: a call not answered yet stops the
//! script, the sender makes the request, and the script runs again from the start.

use super::clean_err;
use super::code::build_code;
use super::engine::{self, EvalError, TIME_LIMIT};
use super::types::{Input, MAX_SUB_REQUESTS, Output, SubRequest, SubResponse, Vars};

/// Sends a script's pm.sendRequest calls.
pub type Sender<'a> = dyn FnMut(SubRequest) -> SubResponse + 'a;

/// Runs script with no sender: a pm.sendRequest call is an error.
pub fn run(script: &str, input: Input) -> Result<Output, String> {
    run_with(script, input, None)
}

/// Runs script, sending its pm.sendRequest calls with send. Only the last
/// run's results count.
pub fn run_with(
    script: &str,
    mut input: Input,
    mut send: Option<&mut Sender<'_>>,
) -> Result<Output, String> {
    input.responses.clear();
    loop {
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
            let out: Output =
                serde_json::from_str(&text).map_err(|e| format!("read script result: {e}"))?;
            Ok(out)
        }
        Err(EvalError::TimedOut) => Ok(failed(
            input,
            format!("script timed out after {}s", TIME_LIMIT.as_secs()),
        )),
        Err(EvalError::Failed(msg)) => Ok(failed(input, clean_err(&msg))),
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
