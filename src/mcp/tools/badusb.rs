use mcpkit::prelude::*;

pub struct BadUsbTools;

#[mcp_server(name = "flipper-badusb", version = "0.1.0")]
impl BadUsbTools {
    #[tool(description = "Run a BadUSB script")]
    pub async fn badusb_run(&self, script: String) -> ToolOutput {
        ToolOutput::text(format!("BadUSB running: {script}"))
    }
}
