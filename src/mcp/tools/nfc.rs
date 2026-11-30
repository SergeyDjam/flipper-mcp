use mcpkit::prelude::*;

pub struct NfcTools;

#[mcp_server(name = "flipper-nfc", version = "0.1.0")]
impl NfcTools {
    #[tool(description = "Emulate an NFC tag")]
    pub async fn nfc_emulate(&self, data: String) -> ToolOutput {
        ToolOutput::text(format!("NFC emulating: {}", data))
    }

    #[tool(description = "Read an NFC tag")]
    pub async fn nfc_read(&self) -> ToolOutput {
        ToolOutput::text("NFC read result")
    }
}
