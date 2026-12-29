//! The services that answer: Anthropic through its SDK, and any service that speaks the OpenAI
//! chat API (OpenRouter, Ollama, a company's own). [Session] is one question's conversation with
//! one of them. Nothing here keeps, logs or returns a key, and an error never repeats what the
//! provider said: some services quote the key or the prompt in their errors.

use std::{collections::BTreeMap, sync::OnceLock, time::Duration};

use anthropic::{
    ApiErrorKind, CallError, Client, ClientBuilder, ConfigError, StreamError,
    types::messages::{
        CacheControl, ContentBlock, EffortLevel, MessageCreateParams, MessageParam, OutputConfig,
        StopReason, Tool, ToolInputSchema, ToolResultBlockParam,
    },
};
use futures::{StreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{Fail, tools::ToolDef};

pub const OPENROUTER: &str = "https://openrouter.ai/api/v1";
pub const OLLAMA: &str = "http://localhost:11434/v1";
/// The effort levels, lowest first, as the providers name them.
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

const MAX_TOKENS: i64 = 16_000;
const CONNECT: Duration = Duration::from_secs(10);
/// How long an answer may be silent. A local model can take minutes to load.
const SILENCE: Duration = Duration::from_secs(300);
const LOOKUP: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Anthropic,
    OpenRouter,
    /// A model on this machine, usually Ollama.
    Local,
    /// Any other OpenAI-compatible address.
    Other,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Anthropic, Kind::OpenRouter, Kind::Local, Kind::Other];

    pub fn id(self) -> &'static str {
        match self {
            Kind::Anthropic => "anthropic",
            Kind::OpenRouter => "openrouter",
            Kind::Local => "local",
            Kind::Other => "other",
        }
    }

    pub fn from_id(id: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.id() == id)
    }

    pub fn needs_key(self) -> bool {
        matches!(self, Kind::Anthropic | Kind::OpenRouter)
    }

    /// Whether the person gives the address.
    pub fn has_address(self) -> bool {
        matches!(self, Kind::Local | Kind::Other)
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Anthropic => "Anthropic",
            Kind::OpenRouter => "OpenRouter",
            Kind::Local => "The local model",
            Kind::Other => "The provider",
        }
    }
}

/// A provider ready to be called.
#[derive(Clone)]
pub struct Provider {
    pub kind: Kind,
    /// Empty: the service's own address.
    pub address: String,
    pub key: String,
}

impl std::fmt::Debug for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the key.
        write!(f, "Provider({:?}, {:?})", self.kind, self.address)
    }
}

/// A model a provider offers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// The effort levels it takes; none when it has no such setting.
    pub efforts: Vec<String>,
    /// Whether it can use tools, when the provider says so. The chat needs them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<bool>,
}

/// An address as it is stored and called: http or https, without a trailing slash.
pub fn clean_address(address: &str) -> Result<String, Fail> {
    let bad = || Fail::new("bad_address", "Give the address as https://host/v1");
    let a = address.trim().trim_end_matches('/');
    let u = url::Url::parse(a).map_err(|_| bad())?;
    if !matches!(u.scheme(), "http" | "https")
        || u.host_str().is_none_or(str::is_empty)
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return Err(bad());
    }
    Ok(a.to_string())
}

fn http() -> Result<reqwest::Client, Fail> {
    static HTTP: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(c) = HTTP.get() {
        return Ok(c.clone());
    }
    let c = reqwest::Client::builder()
        .connect_timeout(CONNECT)
        .read_timeout(SILENCE)
        // A redirect could take the key and the question somewhere else.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| Fail::new("provider_error", "The connection couldn't be set up"))?;
    Ok(HTTP.get_or_init(|| c).clone())
}

impl Provider {
    fn base(&self) -> &str {
        match (self.address.as_str(), self.kind) {
            ("", Kind::OpenRouter) => OPENROUTER,
            ("", Kind::Local) => OLLAMA,
            (a, _) => a,
        }
    }

    fn anthropic(&self) -> Result<Client, Fail> {
        let mut b = ClientBuilder::new()
            .api_key(&self.key)
            .connect_timeout(CONNECT)
            .read_timeout(SILENCE)
            .max_redirects(0);
        if !self.address.is_empty() {
            b = b.base_url(&self.address);
        }
        // Only the kind of error is used: its text could quote the key.
        b.build().map_err(|e| match e {
            ConfigError::InvalidHeaderValue { .. } => Fail::new(
                "key_refused",
                "The key has characters that a key can't have. Enter it again",
            ),
            _ => Fail::new(
                "setup_failed",
                format!("The connection to {} couldn't be set up", self.kind.name()),
            ),
        })
    }

    fn request(&self, method: reqwest::Method, url: &str) -> Result<reqwest::RequestBuilder, Fail> {
        let r = http()?.request(method, url);
        Ok(if self.key.is_empty() {
            r
        } else {
            r.bearer_auth(&self.key)
        })
    }

    /// What an answer's status means to the person who asked.
    fn status(&self, status: u16) -> Fail {
        let who = self.kind.name();
        match status {
            401 | 403 => Fail::new("key_refused", format!("{who} refused the key")),
            402 => Fail::new(
                "no_credit",
                format!("{who} says the account has no credit left"),
            ),
            404 => Fail::new(
                "no_model",
                format!("{who} doesn't have this model, or the address is wrong"),
            ),
            413 => Fail::new(
                "too_long",
                "The chat is too long for this model. Start a new chat",
            ),
            429 => Fail::new(
                "busy",
                format!("{who} is limiting requests. Try again in a minute"),
            ),
            500.. => Fail::new(
                "unreachable",
                format!("{who} has a problem right now. Try again"),
            ),
            _ => Fail::new(
                "provider_error",
                format!("{who} didn't accept the question (HTTP {status})"),
            ),
        }
    }

    fn unreachable(&self) -> Fail {
        let host = url::Url::parse(self.base())
            .ok()
            .and_then(|u| Some((u.host_str()?.to_string(), u.port())))
            .map(|(h, p)| p.map_or(h.clone(), |p| format!("{h}:{p}")));
        let msg = match (self.kind, host) {
            (Kind::Local | Kind::Other, Some(h)) => format!("Nothing answered at {h}"),
            _ => format!("{} did not answer. Check the connection", self.kind.name()),
        };
        Fail::new("unreachable", msg)
    }

    fn sdk(&self, e: &CallError) -> Fail {
        match e {
            CallError::Api(e) => self.api_error(e.kind()),
            CallError::Timeout(_) | CallError::Connection(_) => self.unreachable(),
            _ => Fail::new("provider_error", "The provider's answer couldn't be read"),
        }
    }

    fn api_error(&self, k: ApiErrorKind) -> Fail {
        self.status(match k {
            ApiErrorKind::Authentication => 401,
            ApiErrorKind::PermissionDenied => 403,
            ApiErrorKind::PaymentRequired => 402,
            ApiErrorKind::NotFound => 404,
            ApiErrorKind::ContentTooLarge => 413,
            ApiErrorKind::RateLimit => 429,
            ApiErrorKind::BadRequest | ApiErrorKind::UnprocessableEntity => 400,
            _ => 500,
        })
    }

    /// The models the provider offers. This is also the check of the key and the address.
    pub async fn models(&self) -> Result<Vec<Model>, Fail> {
        let list = async {
            match self.kind {
                Kind::Anthropic => self.anthropic_models().await,
                _ => self.openai_models().await,
            }
        };
        tokio::time::timeout(LOOKUP, list)
            .await
            .unwrap_or_else(|_| Err(self.unreachable()))
    }

    async fn anthropic_models(&self) -> Result<Vec<Model>, Fail> {
        let client = self.anthropic()?;
        let mut pager = client
            .models()
            .list(anthropic::types::models::ModelListParams::new())
            .auto_pager();
        let mut out = vec![];
        while let Some(m) = pager.try_next().await.map_err(|e| self.sdk(&e))? {
            if m.deprecated_at.is_some() {
                continue;
            }
            let mut efforts = vec![];
            if let Some(c) = &m.capabilities
                && c.effort.supported
            {
                let e = &c.effort;
                let levels = [
                    e.low.supported,
                    e.medium.supported,
                    e.high.supported,
                    e.xhigh.as_ref().is_some_and(|x| x.supported),
                    e.max.supported,
                ];
                efforts = EFFORTS
                    .iter()
                    .zip(levels)
                    .filter(|(_, on)| *on)
                    .map(|(n, _)| n.to_string())
                    .collect();
            }
            out.push(Model {
                id: m.id.clone(),
                name: m.display_name.clone(),
                efforts,
                tools: Some(true),
            });
        }
        Ok(out)
    }

    async fn openai_models(&self) -> Result<Vec<Model>, Fail> {
        // OpenRouter lists its models to anyone, so the key is asked about first.
        if self.kind == Kind::OpenRouter {
            self.get_json(&format!("{}/key", self.base())).await?;
        }
        let v = self.get_json(&format!("{}/models", self.base())).await?;
        let Some(data) = v["data"].as_array() else {
            return Err(Fail::new(
                "provider_error",
                "This address doesn't list models. Check that it ends in /v1",
            ));
        };
        let mut models: Vec<Model> = data
            .iter()
            .filter_map(|m| {
                let id = m["id"].as_str().filter(|s| !s.is_empty())?;
                let params = m["supported_parameters"].as_array();
                Some(Model {
                    id: id.into(),
                    name: m["name"].as_str().unwrap_or(id).into(),
                    efforts: openrouter_efforts(&m["reasoning"]),
                    tools: params.map(|p| p.iter().any(|x| x == "tools")),
                })
            })
            .collect();
        if self.kind == Kind::Local {
            // Ollama says more about each model beside the OpenAI address.
            let root = self.base().trim_end_matches("/v1").to_string();
            models = stream::iter(models)
                .map(|m| {
                    let root = root.clone();
                    async move { self.ollama_details(&root, m).await }
                })
                .buffered(8)
                .collect()
                .await;
        }
        Ok(models)
    }

    async fn get_json(&self, url: &str) -> Result<Value, Fail> {
        let res = self
            .request(reqwest::Method::GET, url)?
            .send()
            .await
            .map_err(|_| self.unreachable())?;
        if !res.status().is_success() {
            return Err(self.status(res.status().as_u16()));
        }
        res.json()
            .await
            .map_err(|_| Fail::new("provider_error", "This address didn't answer with JSON"))
    }

    async fn ollama_details(&self, root: &str, mut m: Model) -> Model {
        let Ok(req) = self.request(reqwest::Method::POST, &format!("{root}/api/show")) else {
            return m;
        };
        let Ok(res) = req.json(&json!({"model": m.id})).send().await else {
            return m;
        };
        let Ok(v) = res.json::<Value>().await else {
            return m;
        };
        if let Some(c) = v["capabilities"].as_array() {
            m.tools = Some(c.iter().any(|x| x == "tools"));
        }
        m.efforts = known_efforts(&v["thinking"]["values"]);
        m
    }

    /// Asks a model for one tool call, for a provider that doesn't say which models can.
    pub async fn test_model(&self, model: &str) -> Result<(), Fail> {
        let tool = ToolDef {
            name: "ready",
            description: "Say that you are ready.",
            schema: json!({"type": "object", "properties": {}}),
        };
        let mut s = Session::new(
            self,
            model,
            None,
            "You are testing a connection. Call the ready tool once.",
            &[tool],
            &[("user".into(), "Call the ready tool now.".into())],
        )?;
        let turn = tokio::time::timeout(Duration::from_secs(120), s.turn(&mut |_| {}))
            .await
            .map_err(|_| self.unreachable())??;
        if turn.calls.is_empty() {
            return Err(Fail::new(
                "no_tools",
                "This model can't use tools, and the chat needs them",
            ));
        }
        Ok(())
    }
}

fn known_efforts(v: &Value) -> Vec<String> {
    let has = |e: &str| v.as_array().is_some_and(|a| a.iter().any(|x| x == e));
    EFFORTS
        .iter()
        .filter(|e| has(e))
        .map(|e| e.to_string())
        .collect()
}

/// OpenRouter: null means every level, and a model without the field has no such setting.
fn openrouter_efforts(reasoning: &Value) -> Vec<String> {
    match reasoning.get("supported_efforts") {
        None => vec![],
        Some(Value::Null) => EFFORTS.iter().map(|e| e.to_string()).collect(),
        Some(v) => known_efforts(v),
    }
}

/// A tool the model wants to use. Err: its input isn't a JSON object.
#[derive(Debug, Clone)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub args: Result<Map<String, Value>, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The model wants the results of its calls.
    Tools,
    End,
    /// The answer reached its longest length.
    Limit,
    Refused,
}

#[derive(Debug)]
pub struct Turn {
    pub stop: Stop,
    pub calls: Vec<ToolCall>,
}

pub struct ToolResult {
    pub id: String,
    pub text: String,
    pub error: bool,
}

enum Talk {
    Anthropic(Box<(Client, MessageCreateParams)>),
    OpenAi(Map<String, Value>),
}

/// One question's conversation with a provider. It only ever grows: what was sent once is sent
/// again unchanged, as the providers' reasoning checks and caches need.
pub struct Session {
    provider: Provider,
    talk: Talk,
}

impl Session {
    /// history is (role, text), oldest first, and ends with the question.
    pub fn new(
        provider: &Provider,
        model: &str,
        effort: Option<&str>,
        system: &str,
        tools: &[ToolDef],
        history: &[(String, String)],
    ) -> Result<Session, Fail> {
        let talk = if provider.kind == Kind::Anthropic {
            let messages: Vec<MessageParam> = history
                .iter()
                .map(|(role, text)| match role.as_str() {
                    "assistant" => MessageParam::assistant(text.as_str()),
                    _ => MessageParam::user(text.as_str()),
                })
                .collect();
            let mut p = MessageCreateParams::new(model, messages, MAX_TOKENS)
                .system(system)
                .cache_control(CacheControl::ephemeral());
            for t in tools {
                let schema = ToolInputSchema::try_from(t.schema.clone())
                    .map_err(|_| Fail::new("provider_error", "A tool isn't described well"))?;
                p = p.add_tool(
                    Tool::new(t.name, schema)
                        .description(t.description)
                        .eager_input_streaming(true),
                );
            }
            let level = match effort {
                Some("low") => Some(EffortLevel::Low),
                Some("medium") => Some(EffortLevel::Medium),
                Some("high") => Some(EffortLevel::High),
                Some("xhigh") => Some(EffortLevel::XHigh),
                Some("max") => Some(EffortLevel::Max),
                _ => None,
            };
            if let Some(l) = level {
                p = p.output_config(OutputConfig::new().effort(l));
            }
            Talk::Anthropic(Box::new((provider.anthropic()?, p)))
        } else {
            let mut messages = vec![json!({"role": "system", "content": system})];
            messages.extend(
                history
                    .iter()
                    .map(|(role, text)| json!({"role": role, "content": text})),
            );
            let tools: Vec<Value> = tools
                .iter()
                .map(|t| {
                    json!({"type": "function", "function": {
                        "name": t.name, "description": t.description, "parameters": t.schema,
                    }})
                })
                .collect();
            let mut b = Map::new();
            b.insert("model".into(), json!(model));
            b.insert("stream".into(), json!(true));
            b.insert("max_tokens".into(), json!(MAX_TOKENS));
            b.insert("messages".into(), json!(messages));
            b.insert("tools".into(), json!(tools));
            match (effort, provider.kind) {
                (Some(e), Kind::OpenRouter) => {
                    b.insert("reasoning".into(), json!({"effort": e}));
                }
                (Some(e), _) => {
                    b.insert("reasoning_effort".into(), json!(e));
                }
                _ => {}
            }
            Talk::OpenAi(b)
        };
        Ok(Session {
            provider: provider.clone(),
            talk,
        })
    }

    /// The model's next answer; its text goes to on_text as it comes.
    pub async fn turn(&mut self, on_text: &mut (dyn FnMut(&str) + Send)) -> Result<Turn, Fail> {
        match &mut self.talk {
            Talk::Anthropic(t) => anthropic_turn(&self.provider, t, on_text).await,
            Talk::OpenAi(body) => openai_turn(&self.provider, body, on_text).await,
        }
    }

    /// The results of the last turn's calls, one for each.
    pub fn results(&mut self, results: Vec<ToolResult>) {
        match &mut self.talk {
            Talk::Anthropic(t) => {
                let blocks: Vec<ToolResultBlockParam> = results
                    .into_iter()
                    .map(|r| {
                        ToolResultBlockParam::new(r.id)
                            .content(r.text)
                            .is_error(r.error)
                    })
                    .collect();
                t.1 = t.1.clone().add_message(MessageParam::user(blocks));
            }
            Talk::OpenAi(body) => {
                if let Some(Value::Array(m)) = body.get_mut("messages") {
                    m.extend(results.into_iter().map(|r| {
                        let text = if r.error {
                            format!("Error: {}", r.text)
                        } else {
                            r.text
                        };
                        json!({"role": "tool", "tool_call_id": r.id, "content": text})
                    }));
                }
            }
        }
    }
}

async fn anthropic_turn(
    provider: &Provider,
    talk: &mut (Client, MessageCreateParams),
    on_text: &mut (dyn FnMut(&str) + Send),
) -> Result<Turn, Fail> {
    let (client, params) = talk;
    let lost = |e: StreamError| match e {
        StreamError::Event(e) => provider.api_error(e.kind()),
        StreamError::Timeout(_) | StreamError::Connection(_) => provider.unreachable(),
        _ => Fail::new("provider_error", "The provider's answer couldn't be read"),
    };
    let mut stream = client
        .messages()
        .create_stream(&*params)
        .accumulate()
        .await
        .map_err(|e| provider.sdk(&e))?;
    while let Some(event) = stream.try_next().await.map_err(lost)? {
        if let Some(text) = event.text_delta() {
            on_text(text);
        }
    }
    let mut reply = stream.final_message().await.map_err(lost)?;
    let stop = match &reply.stop_reason {
        Some(StopReason::ToolUse) => Stop::Tools,
        Some(StopReason::MaxTokens | StopReason::ModelContextWindowExceeded) => Stop::Limit,
        Some(StopReason::Refusal) => Stop::Refused,
        _ => Stop::End,
    };
    // A reply that stopped for another reason can hold an unfinished call.
    if stop != Stop::Tools {
        return Ok(Turn {
            stop,
            calls: vec![],
        });
    }
    let calls = reply
        .tool_uses()
        .map(|c| ToolCall {
            id: c.id.clone(),
            name: c.name.clone(),
            args: c
                .parse_input::<Map<String, Value>>()
                .map_err(|_| "INVALID_JSON: the input is not a JSON object".into()),
        })
        .collect();
    // The API refuses empty text in a request.
    reply
        .content
        .retain(|b| !matches!(b, ContentBlock::Text(t) if t.text.is_empty()));
    *params = params.clone().add_message(reply);
    Ok(Turn { stop, calls })
}

#[derive(Default)]
struct Partial {
    id: String,
    name: String,
    args: String,
}

async fn openai_turn(
    provider: &Provider,
    body: &mut Map<String, Value>,
    on_text: &mut (dyn FnMut(&str) + Send),
) -> Result<Turn, Fail> {
    let url = format!("{}/chat/completions", provider.base());
    let res = provider
        .request(reqwest::Method::POST, &url)?
        .json(&*body)
        .send()
        .await
        .map_err(|_| provider.unreachable())?;
    if !res.status().is_success() {
        return Err(provider.status(res.status().as_u16()));
    }
    let mut text = String::new();
    let mut calls: BTreeMap<u64, Partial> = BTreeMap::new();
    // OpenRouter wants a model's reasoning back with its tool calls.
    let mut reasoning: Vec<Value> = vec![];
    let mut finish = String::new();
    let mut done = false;
    let mut stream = res.bytes_stream();
    let mut buf: Vec<u8> = vec![];
    while !done && let Some(chunk) = stream.next().await {
        buf.extend_from_slice(&chunk.map_err(|_| provider.unreachable())?);
        while let Some(end) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.trim().strip_prefix("data:").map(str::trim) else {
                continue;
            };
            if data == "[DONE]" {
                done = true;
                break;
            }
            let Ok(v) = serde_json::from_str::<Value>(data) else {
                continue;
            };
            if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
                let code = e["code"].as_u64().and_then(|c| u16::try_from(c).ok());
                return Err(provider.status(code.unwrap_or(500)));
            }
            let choice = &v["choices"][0];
            let delta = &choice["delta"];
            if let Some(t) = delta["content"].as_str().filter(|t| !t.is_empty()) {
                text.push_str(t);
                on_text(t);
            }
            if let Some(r) = delta["reasoning_details"].as_array() {
                reasoning.extend(r.iter().cloned());
            }
            for (i, c) in delta["tool_calls"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let p = calls
                    .entry(c["index"].as_u64().unwrap_or(i as u64))
                    .or_default();
                if let Some(id) = c["id"].as_str().filter(|s| !s.is_empty()) {
                    p.id = id.into();
                }
                if let Some(n) = c["function"]["name"].as_str().filter(|s| !s.is_empty()) {
                    p.name = n.into();
                }
                p.args
                    .push_str(c["function"]["arguments"].as_str().unwrap_or(""));
            }
            if let Some(f) = choice["finish_reason"].as_str() {
                finish = f.into();
            }
        }
    }
    // Without its end, an answer may hold half a call.
    if finish.is_empty() && !done {
        return Err(provider.unreachable());
    }
    let stop = match finish.as_str() {
        "length" => Stop::Limit,
        "content_filter" => Stop::Refused,
        // Some services finish a call with "stop".
        _ if !calls.is_empty() => Stop::Tools,
        _ => Stop::End,
    };
    if stop != Stop::Tools {
        return Ok(Turn {
            stop,
            calls: vec![],
        });
    }
    let calls: Vec<(ToolCall, String)> = calls
        .into_iter()
        .map(|(i, p)| {
            let args = if p.args.trim().is_empty() {
                Ok(Map::new())
            } else {
                serde_json::from_str::<Map<String, Value>>(&p.args)
                    .map_err(|_| "INVALID_JSON: the input is not a JSON object".to_string())
            };
            // An input that isn't JSON would make the next request fail.
            let sent = if args.is_ok() && !p.args.trim().is_empty() {
                p.args
            } else {
                "{}".into()
            };
            let id = if p.id.is_empty() {
                format!("call_{i}")
            } else {
                p.id
            };
            (
                ToolCall {
                    id,
                    name: p.name,
                    args,
                },
                sent,
            )
        })
        .collect();
    let sent: Vec<Value> = calls
        .iter()
        .map(|(c, args)| {
            json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": args}})
        })
        .collect();
    let mut message = json!({"role": "assistant", "content": text, "tool_calls": sent});
    if !reasoning.is_empty() {
        message["reasoning_details"] = json!(reasoning);
    }
    if let Some(Value::Array(m)) = body.get_mut("messages") {
        m.push(message);
    }
    Ok(Turn {
        stop,
        calls: calls.into_iter().map(|(c, _)| c).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_checked_and_cleaned() {
        assert_eq!(
            clean_address(" http://localhost:11434/v1/ ").unwrap(),
            "http://localhost:11434/v1"
        );
        for bad in [
            "",
            "localhost:11434",
            "ftp://a.test",
            "https://u:p@a.test/v1",
            "https://a.test/v1?key=x",
        ] {
            assert!(clean_address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn effort_levels_are_the_ones_the_model_takes() {
        assert_eq!(
            openrouter_efforts(&json!({"supported_efforts": ["high", "low", "minimal"]})),
            ["low", "high"]
        );
        assert_eq!(
            openrouter_efforts(&json!({"supported_efforts": null})),
            EFFORTS
        );
        assert!(openrouter_efforts(&json!({"mandatory": true})).is_empty());
        assert!(openrouter_efforts(&Value::Null).is_empty());
        assert!(known_efforts(&json!([true, false])).is_empty());
    }

    #[test]
    fn a_provider_never_prints_its_key() {
        let p = Provider {
            kind: Kind::Other,
            address: "https://a.test/v1".into(),
            key: "hunter2".into(),
        };
        assert!(!format!("{p:?}").contains("hunter2"));
        assert!(!format!("{:?}", p.status(401)).contains("hunter2"));
    }
}
