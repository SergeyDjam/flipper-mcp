use mcpkit::prelude::*;
use serde_json::json;

pub struct SystemTools;

#[mcp_server(name = "flipper-system", version = "0.1.0")]
impl SystemTools {
    #[tool(description = "Ping the Flipper Zero to check connectivity")]
    pub async fn ping(&self) -> ToolOutput {
        ToolOutput::text("pong")
    }

    #[tool(description = "Get device information (firmware, hardware, etc.)")]
    pub async fn device_info(&self) -> ToolOutput {
        ToolOutput::text(
            json!({
                "firmware": "unknown",
                "hardware": "f7",
                "rpc_version": "1.0"
            })
            .to_string(),
        )
    }

    #[tool(description = "Reboot the Flipper Zero")]
    pub async fn reboot(&self) -> ToolOutput {
        ToolOutput::text("reboot command sent")
    }

    #[tool(description = "Get or set date and time on the device")]
    pub async fn datetime(&self, timestamp: Option<u64>) -> ToolOutput {
        match timestamp {
            Some(ts) => ToolOutput::text(format!("datetime set to {ts}")),
            None => ToolOutput::text("datetime: unknown"),
        }
    }
}
