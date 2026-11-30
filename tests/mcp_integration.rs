// MCP-инструменты тестируются изолированно через их публичные методы.
// В реальном проекте здесь будет JSON-RPC вызов через wiremock.

use flipper_zero_mcp::mcp::tools::*;
use mcpkit::prelude::ToolOutput;

#[tokio::test]
async fn system_tools_ping() {
    let tools = SystemTools;
    let out = tools.ping().await;
    // ToolOutput содержит текст "pong"
    assert!(matches!(out, ToolOutput::Success(_)));
}

#[tokio::test]
async fn storage_tools_list() {
    let tools = StorageTools;
    let out = tools.storage_list("/ext".into()).await;
    assert!(matches!(out, ToolOutput::Success(_)));
}

#[tokio::test]
async fn gui_tools_send_input() {
    let tools = GuiTools;
    let out = tools.send_input("ok".into()).await;
    assert!(matches!(out, ToolOutput::Success(_)));
}

#[tokio::test]
async fn subghz_tools_tx() {
    let tools = SubGhzTools;
    let out = tools.subghz_tx(433_920_000, "AABB".into()).await;
    assert!(matches!(out, ToolOutput::Success(_)));
}

#[tokio::test]
async fn nfc_tools_emulate() {
    let tools = NfcTools;
    let out = tools.nfc_emulate("DEADBEEF".into()).await;
    assert!(matches!(out, ToolOutput::Success(_)));
}

#[tokio::test]
async fn badusb_tools_run() {
    let tools = BadUsbTools;
    let out = tools.badusb_run("/ext/badusb/demo.txt".into()).await;
    assert!(matches!(out, ToolOutput::Success(_)));
}
