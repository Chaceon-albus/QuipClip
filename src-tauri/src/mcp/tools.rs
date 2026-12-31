//! The tools that a client of the MCP service can call.
//!
//! This is the only file that describes QuipClip to a client. Each tool starts with
//! [`QuipClipTools::check_access`]. A tool that waits for something must call it again before it
//! answers, because the user can end the access in the meantime, and a client with an old token must
//! get no data.

use super::access::Access;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Json;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{schemars, tool, tool_handler, tool_router, ErrorData, ServerHandler};
use serde::Serialize;
use std::sync::Arc;

/// What the service tells a client about itself. A client can show it to its model.
const INSTRUCTIONS: &str = "QuipClip marks in and out points on video or audio and exports the \
    segments joined in order. This service can only report the status of the application. It \
    cannot read or change a project.";

/// A group of tools that this version of the service has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "rmcp::schemars")]
pub(super) enum Capability {
    /// The status of the application (`get_status`).
    Status,
}

/// The answer of `get_status`. It holds no path, no name of a file and no data of a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(crate = "rmcp::schemars")]
pub(super) struct AppStatus {
    /// The version of QuipClip.
    version: String,
    /// True while the application runs.
    running: bool,
    /// The groups of tools that a client can use.
    capabilities: Vec<Capability>,
}

impl AppStatus {
    fn current() -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            running: true,
            capabilities: vec![Capability::Status],
        }
    }
}

/// The tools for the requests of one [`Access`].
#[derive(Clone)]
pub(super) struct QuipClipTools {
    access: Arc<Access>,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl QuipClipTools {
    pub(super) fn new(access: Arc<Access>) -> Self {
        Self {
            access,
            tool_router: Self::tool_router(),
        }
    }

    /// Refuses a request whose access ended after the request came in.
    fn check_access(&self) -> Result<(), ErrorData> {
        if self.access.has_ended() {
            return Err(ErrorData::invalid_request(
                "The access to QuipClip has ended.",
                None,
            ));
        }
        Ok(())
    }

    #[tool(
        name = "get_status",
        description = "Reports the version of QuipClip, whether it is running, and which groups of \
                       tools this service has. It takes no arguments and changes nothing.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn get_status(&self) -> Result<Json<AppStatus>, ErrorData> {
        self.check_access()?;
        Ok(Json(AppStatus::current()))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for QuipClipTools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("quipclip", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_has_exactly_the_three_public_fields() {
        assert_eq!(
            serde_json::to_value(AppStatus::current()).expect("a status serializes"),
            serde_json::json!({
                "version": env!("CARGO_PKG_VERSION"),
                "running": true,
                "capabilities": ["status"],
            })
        );
    }

    #[test]
    fn a_tool_refuses_a_request_whose_access_ended() {
        let access = Arc::new(Access::new().expect("the system gives random bytes"));
        let tools = QuipClipTools::new(Arc::clone(&access));
        assert!(tauri::async_runtime::block_on(tools.get_status()).is_ok());

        // A handler of a request that is under way keeps its access after a rotation or a stop.
        access.end();
        assert!(tauri::async_runtime::block_on(tools.get_status()).is_err());
    }
}
