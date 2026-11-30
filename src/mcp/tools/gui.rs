use mcpkit::prelude::*;

pub struct GuiTools;

#[mcp_server(name = "flipper-gui", version = "0.1.0")]
impl GuiTools {
    // Реальные screen_frame/send_input реализованы в FlipperMcpServer и
    // работают через RpcClient. Эти заглушки оставлены только для
    // совместимости и никогда не сообщают о ложном успехе.

    #[tool(description = "Deprecated: use the root screen_frame tool (real capture)")]
    pub async fn screen_stream(&self) -> ToolOutput {
        ToolOutput::text("not used: call the root screen_frame tool for a real frame")
    }

    #[tool(description = "Deprecated: use the root screen_frame tool (real capture)")]
    pub async fn screen_frame(&self) -> ToolOutput {
        ToolOutput::text("not used: call the root screen_frame tool for a real frame")
    }

    #[tool(description = "Deprecated: use the root send_input tool")]
    pub async fn send_input(&self, button: String) -> ToolOutput {
        ToolOutput::text(format!(
            "not used: call the root send_input tool for '{button}'"
        ))
    }
}
