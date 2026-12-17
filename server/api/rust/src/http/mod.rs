//! Shared request plumbing for the route groups (#797): who is calling, the
//! workspace, guards, error and body helpers, and the audit writer. Ports
//! internal/api/server.go (identify, authenticate, keyAllows, the guards and
//! the helpers) and audit.go (audit). Route groups import from here.

pub mod audit;
pub mod body;
pub mod errors;
pub mod gojson;
pub mod guards;
pub mod identify;
pub mod mcp;
pub mod mcpredact;
pub mod params;
#[cfg(feature = "probe")]
pub mod probe;
pub mod request_log;
pub mod workspace;
