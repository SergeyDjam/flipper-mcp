use mcpkit::prelude::*;

pub struct IrTools;

#[mcp_server(name = "flipper-ir", version = "0.1.0")]
impl IrTools {
    #[tool(description = "Transmit an IR signal")]
    pub async fn ir_tx(&self, protocol: String, data: String) -> ToolOutput {
        ToolOutput::text(format!("IR TX: {} {}", protocol, data))
    }

    #[tool(description = "Receive IR signals")]
    pub async fn ir_rx(&self) -> ToolOutput {
        ToolOutput::text("IR RX listening")
    }
}
