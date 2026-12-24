//! MCP surface: thin stdio adapter over `unbind_core::agent::AgentCore` using official `rmcp` 3.17.

use std::sync::Arc;

use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
    transport::stdio,
    ErrorData as McpError, ServerHandler, ServiceExt,
};
use serde_json::json;
use unbind_core::agent::{
    AgentCore, AppResult, CleanPathsArgs, DebugBundleArgs, HistoryArgs, ListAppsArgs,
    MutationSource, ScanDevCacheArgs, ScanLeftoversArgs, TailLogsArgs, UninstallTargetArgs,
    UpdateSettingsArgs,
};

fn wrap(result: AppResult) -> Result<CallToolResult, McpError> {
    Ok(match result {
        Ok(data) => CallToolResult::structured(json!({ "ok": true, "data": data })),
        // Domain errors are returned as structured tool results (isError = true) so the
        // calling agent can inspect `error.code` and `error.hint` and recover cleanly.
        Err(err) => CallToolResult::structured_error(err.to_json()),
    })
}

#[derive(Clone)]
pub struct UnbindMcp {
    core: Arc<AgentCore>,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl UnbindMcp {
    pub fn new(core: Arc<AgentCore>) -> Self {
        Self {
            core,
            tool_router: Self::tool_router(),
        }
    }

    /// Run read-only self-diagnostics covering profile storage, settings validity, package manager, privileges, and updater channel.
    #[tool(annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true))]
    async fn doctor(&self) -> Result<CallToolResult, McpError> {
        let core = Arc::clone(&self.core);
        let res = tokio::task::spawn_blocking(move || core.doctor())
            .await
            .unwrap_or_else(|e| {
                Err(unbind_core::agent::AppError::new(
                    "INTERNAL",
                    e.to_string(),
                    "Retry doctor or inspect logs.",
                ))
            });
        wrap(res)
    }

    /// Return a read-only runtime snapshot including redacted config, GUI window/tray state, counts, and last error.
    #[tool(annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true))]
    async fn status(&self) -> Result<CallToolResult, McpError> {
        let core = Arc::clone(&self.core);
        let res = tokio::task::spawn_blocking(move || core.status())
            .await
            .unwrap_or_else(|e| {
                Err(unbind_core::agent::AppError::new(
                    "INTERNAL",
                    e.to_string(),
                    "Call doctor first.",
                ))
            });
        wrap(res)
    }

    /// Return the most recent parsed daily JSONL log lines (redacted).
    #[tool(annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true))]
    async fn tail_logs(
        &self,
        Parameters(req): Parameters<TailLogsArgs>,
    ) -> Result<CallToolResult, McpError> {
        let core = Arc::clone(&self.core);
        let res = tokio::task::spawn_blocking(move || core.tail_logs(&req))
            .await
            .unwrap_or_else(|e| {
                Err(unbind_core::agent::AppError::new(
                    "INTERNAL",
                    e.to_string(),
                    "Call doctor first.",
                ))
            });
        wrap(res)
    }

    /// Generate a redacted offline diagnostic zip archive containing doctor, status, config, and recent logs.
    #[tool(annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true))]
    async fn create_debug_bundle(
        &self,
        Parameters(req): Parameters<DebugBundleArgs>,
    ) -> Result<CallToolResult, McpError> {
        let core = Arc::clone(&self.core);
        let res = tokio::task::spawn_blocking(move || core.debug_bundle(&req, MutationSource::Mcp))
            .await
            .unwrap_or_else(|e| {
                Err(unbind_core::agent::AppError::new(
                    "INTERNAL",
                    e.to_string(),
                    "Retry with a writable output path.",
                ))
            });
        wrap(res)
    }

    /// List discovered installed applications with optional query and source filters.
    #[tool(annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true))]
    async fn list_apps(
        &self,
        Parameters(req): Parameters<ListAppsArgs>,
    ) -> Result<CallToolResult, McpError> {
        let core = Arc::clone(&self.core);
        let res = tokio::task::spawn_blocking(move || core.list_apps(&req))
            .await
            .unwrap_or_else(|e| {
                Err(unbind_core::agent::AppError::new(
                    "INTERNAL",
                    e.to_string(),
                    "Call doctor first.",
                ))
            });
        wrap(res)
    }

    /// Perform a read-only leftover scan for an installed application ID/name or filesystem path.
    #[tool(annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true))]
    async fn scan_leftovers(
        &self,
        Parameters(req): Parameters<ScanLeftoversArgs>,
    ) -> Result<CallToolResult, McpError> {
        let core = Arc::clone(&self.core);
        let res = tokio::task::spawn_blocking(move || core.scan_leftovers(&req))
            .await
            .unwrap_or_else(|e| {
                Err(unbind_core::agent::AppError::new(
                    "INTERNAL",
                    e.to_string(),
                    "Call doctor first.",
                ))
            });
        wrap(res)
    }

    /// Return recent operation history entries recorded in operations.jsonl.
    #[tool(annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true))]
    async fn list_history(
        &self,
        Parameters(req): Parameters<HistoryArgs>,
    ) -> Result<CallToolResult, McpError> {
        let core = Arc::clone(&self.core);
        let res = tokio::task::spawn_blocking(move || core.list_history(&req))
            .await
            .unwrap_or_else(|e| {
                Err(unbind_core::agent::AppError::new(
                    "INTERNAL",
                    e.to_string(),
                    "Call doctor first.",
                ))
            });
        wrap(res)
    }

    /// List saved registry (.reg) or macOS plist (.plist.json) backup files in the active profile.
    #[tool(annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true))]
    async fn list_backups(&self) -> Result<CallToolResult, McpError> {
        let core = Arc::clone(&self.core);
        let res = tokio::task::spawn_blocking(move || core.list_backups())
            .await
            .unwrap_or_else(|e| {
                Err(unbind_core::agent::AppError::new(
                    "INTERNAL",
                    e.to_string(),
                    "Call doctor first.",
                ))
            });
        wrap(res)
    }

    /// Scan developer caches and stale workspace build artifacts (read-only).
    #[tool(annotations(read_only_hint = true, destructive_hint = false, idempotent_hint = true))]
    async fn scan_dev_caches(
        &self,
        Parameters(req): Parameters<ScanDevCacheArgs>,
    ) -> Result<CallToolResult, McpError> {
        let core = Arc::clone(&self.core);
        let res = tokio::task::spawn_blocking(move || core.scan_dev_caches(&req))
            .await
            .unwrap_or_else(|e| {
                Err(unbind_core::agent::AppError::new(
                    "INTERNAL",
                    e.to_string(),
                    "Call doctor first.",
                ))
            });
        wrap(res)
    }

    /// Update Unbind settings inside the active profile. Set dry_run=true to preview without writing.
    #[tool(annotations(read_only_hint = false, destructive_hint = false, idempotent_hint = true))]
    async fn update_settings(
        &self,
        Parameters(req): Parameters<UpdateSettingsArgs>,
    ) -> Result<CallToolResult, McpError> {
        let core = Arc::clone(&self.core);
        let res = tokio::task::spawn_blocking(move || {
            core.update_settings(&req, MutationSource::Mcp)
        })
        .await
        .unwrap_or_else(|e| {
            Err(unbind_core::agent::AppError::new(
                "INTERNAL",
                e.to_string(),
                "Call doctor first.",
            ))
        });
        wrap(res)
    }

    /// Remove a target application or path and its scanned leftovers. Set dry_run=true to preview. REQUIRES confirm=true for real deletion; returns CONFIRMATION_REQUIRED otherwise.
    #[tool(annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = false))]
    async fn uninstall_target(
        &self,
        Parameters(req): Parameters<UninstallTargetArgs>,
    ) -> Result<CallToolResult, McpError> {
        let core = Arc::clone(&self.core);
        let res = tokio::task::spawn_blocking(move || {
            core.uninstall_target(&req, MutationSource::Mcp)
        })
        .await
        .unwrap_or_else(|e| {
            Err(unbind_core::agent::AppError::new(
                "INTERNAL",
                e.to_string(),
                "Call doctor first.",
            ))
        });
        wrap(res)
    }

    /// Remove explicit leftover filesystem paths. Set dry_run=true to preview. REQUIRES confirm=true for real deletion; returns CONFIRMATION_REQUIRED otherwise.
    #[tool(annotations(read_only_hint = false, destructive_hint = true, idempotent_hint = false))]
    async fn clean_paths(
        &self,
        Parameters(req): Parameters<CleanPathsArgs>,
    ) -> Result<CallToolResult, McpError> {
        let core = Arc::clone(&self.core);
        let res = tokio::task::spawn_blocking(move || core.clean_paths(&req, MutationSource::Mcp))
            .await
            .unwrap_or_else(|e| {
                Err(unbind_core::agent::AppError::new(
                    "INTERNAL",
                    e.to_string(),
                    "Call doctor first.",
                ))
            });
        wrap(res)
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for UnbindMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("unbind", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Unbind software uninstaller and developer cache cleaner. \
                 Call doctor first when something fails. \
                 Mutating tools accept dry_run=true for read-only previews. \
                 Destructive tools (uninstall_target, clean_paths) REQUIRE confirm=true \
                 and return CONFIRMATION_REQUIRED otherwise. \
                 Errors return {ok:false,error:{code,message,hint}}; follow hint.",
            )
    }
}

pub async fn serve(core: Arc<AgentCore>) -> anyhow::Result<()> {
    let service = UnbindMcp::new(core).serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
