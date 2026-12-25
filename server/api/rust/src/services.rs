//! What the server starts beside its routes and every handler may use: the object storage for
//! large response bodies, the request runner, and where mail goes (Go's Server.s3, Server.runner
//! and the settings jobs.Start is given).

use std::sync::Arc;

use crate::{
    jobs::{Smtp, monitor_runs::MonitorRuns},
    runner::native::Runner,
    storage::Objects,
};

/// The default has no storage and no mail server: what the tests of other routes use.
#[derive(Clone, Default)]
pub struct Services {
    /// Large response bodies of the request history. None only in tests.
    pub objects: Option<Arc<Objects>>,
    pub runner: Runner,
    pub smtp: Smtp,
    pub ask: Ask,
    pub monitors: Arc<MonitorRuns>,
}

/// Where Ask Requara keeps its provider keys and finds its providers.
#[derive(Clone, Default)]
pub struct Ask {
    /// REQUARA_ENV: the keys are at secret/requara/{env}/ask/{provider}.
    pub env: String,
    /// Other addresses for Anthropic and OpenRouter, for tests. Empty: their own.
    pub anthropic: String,
    pub openrouter: String,
}
