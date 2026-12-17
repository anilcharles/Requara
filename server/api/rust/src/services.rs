//! What the server starts beside its routes and every handler may use: the object storage for
//! large response bodies, the request runner, and where mail goes (Go's Server.s3, Server.runner
//! and the settings jobs.Start is given).

use std::sync::Arc;

use crate::{jobs::Smtp, runner::pipeline::Runner, storage::S3};

/// The default has no storage and no mail server: what the tests of other routes use.
#[derive(Clone, Default)]
pub struct Services {
    /// Large response bodies of the request history. None only in tests.
    pub s3: Option<Arc<S3>>,
    pub runner: Runner,
    pub smtp: Smtp,
}
