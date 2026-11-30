use mcpkit::prelude::*;

pub struct SubGhzTools;

#[mcp_server(name = "flipper-subghz", version = "0.1.0")]
impl SubGhzTools {
    #[tool(description = "Transmit a Sub-GHz signal")]
    pub async fn subghz_tx(&self, frequency: u64, data: String) -> ToolOutput {
        ToolOutput::text(format!("TX on {} Hz: {}", frequency, data))
    }

    #[tool(description = "Receive Sub-GHz signals")]
    pub async fn subghz_rx(&self, frequency: u64) -> ToolOutput {
        ToolOutput::text(format!("RX listening on {} Hz", frequency))
    }
}
