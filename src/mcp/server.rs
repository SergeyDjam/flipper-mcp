//! Корневой MCP-сервер.

use std::sync::Arc;

use mcpkit::prelude::*;

use crate::mcp::rpc::{render_frame_ascii, ExitOutcome, RpcClient};
use crate::mcp::tools::{BadUsbTools, IrTools, NfcTools, StorageTools, SubGhzTools};

pub struct FlipperMcpServer {
    pub rpc: Arc<RpcClient>,
}

impl FlipperMcpServer {
    pub fn new(rpc: Arc<RpcClient>) -> Self {
        Self { rpc }
    }
}

#[mcp_server(name = "flipper-zero-mcp", version = "0.1.0")]
impl FlipperMcpServer {
    // ------------------------------------------------------------------
    // System
    // ------------------------------------------------------------------
    #[tool(description = "Ping the Flipper Zero to check connectivity")]
    pub async fn ping(&self) -> ToolOutput {
        match self.rpc.ping().await {
            Ok(data) => ToolOutput::text(format!("pong (data={data:?})")),
            Err(e) => ToolOutput::text(format!("error: {e}")),
        }
    }

    #[tool(description = "Get device information (firmware, hardware, etc.)")]
    pub async fn device_info(&self) -> ToolOutput {
        match self.rpc.device_info().await {
            Ok(info) => ToolOutput::text(format!(
                "firmware={} branch={} commit={} hw_model={} hw_ver={}",
                info.firmware_version,
                info.firmware_branch,
                info.firmware_commit,
                info.hardware_model,
                info.hardware_ver,
            )),
            Err(e) => ToolOutput::text(format!("error: {e}")),
        }
    }

    #[tool(description = "Reboot the Flipper Zero")]
    pub async fn reboot(&self) -> ToolOutput {
        match self.rpc.todo("reboot").await {
            Ok(msg) => ToolOutput::text(msg),
            Err(e) => ToolOutput::text(format!("error: {e}")),
        }
    }

    #[tool(description = "Get or set date and time on the device")]
    pub async fn datetime(&self, timestamp: Option<u64>) -> ToolOutput {
        let _ = timestamp;
        match self.rpc.todo("datetime").await {
            Ok(msg) => ToolOutput::text(msg),
            Err(e) => ToolOutput::text(format!("error: {e}")),
        }
    }

    // ------------------------------------------------------------------
    // Applications
    // ------------------------------------------------------------------
    #[tool(description = "Start an app on Flipper Zero by name. \
                       Builtin apps (like 'NFC', 'Sub-GHz') can be launched \
                       by short name; external .fap apps are looked up \
                       under /ext/apps and launched by full path. \
                       Pass args='RPC' only for apps that implement the RPC app API. \
                       Result is confirmed against the device loader state.")]
    pub async fn app_start(&self, name: String, args: Option<String>) -> ToolOutput {
        let args = args.unwrap_or_default();
        match self.rpc.app_start(&name, &args).await {
            Ok(r) if r.confirmed_running => ToolOutput::text(format!(
                "CONFIRMED: '{}' started; loader reports running ({}).",
                name, r.resolved_path
            )),
            Ok(r) => ToolOutput::text(format!(
                "NOT_CONFIRMED: AppStartRequest for '{}' was accepted ({}), \
                 but the loader still reports unlocked.",
                name, r.resolved_path
            )),
            Err(e) => ToolOutput::text(format!("error starting app '{name}': {e}")),
        }
    }

    #[tool(
        description = "Exit the currently running app. First tries AppExitRequest \
                       (only works for RPC-aware apps), then sends BACK. \
                       Success is confirmed by re-reading the device loader state."
    )]
    pub async fn app_exit(&self) -> ToolOutput {
        match self.rpc.app_exit().await {
            Ok(ExitOutcome::AlreadyClosed) => {
                ToolOutput::text("CONFIRMED: no app is running (loader unlocked).")
            }
            Ok(ExitOutcome::ConfirmedClosed { via }) => ToolOutput::text(format!(
                "CONFIRMED: app closed via {via}; loader reports unlocked."
            )),
            Ok(ExitOutcome::StillRunning) => ToolOutput::text(
                "STILL_RUNNING: the device loader still reports an app running; it did not close.",
            ),
            Ok(ExitOutcome::Unknown { locked }) => ToolOutput::text(format!(
                "UNKNOWN: could not query the loader state (locked={locked:?}); \
                 verify the screen with screen_frame."
            )),
            Err(e) => ToolOutput::text(format!("error exiting app: {e}")),
        }
    }

    #[tool(description = "Send a button press to the running app. \
                       REQUIRED key: up|down|right|left|ok|back. \
                       Optional kind: short|long|press|release|repeat (default: short).")]
    pub async fn app_button_press(&self, key: String, kind: Option<String>) -> ToolOutput {
        let kind = kind.unwrap_or_else(|| "short".into());
        match self.rpc.app_button_press(&key, &kind).await {
            Ok(()) => ToolOutput::text(format!("SENT: button {key}/{kind}.")),
            Err(e) => ToolOutput::text(format!("error pressing {key}: {e}")),
        }
    }

    #[tool(
        description = "Query the device for the real app state (loader lock) and \
                       report our local journal separately. Use this to verify \
                       app_start/app_exit instead of guessing."
    )]
    pub async fn app_status(&self) -> ToolOutput {
        let s = self.rpc.app_status().await;

        let device = match s.device_locked {
            Some(true) => "RUNNING (loader locked)".to_string(),
            Some(false) => "IDLE (loader unlocked)".to_string(),
            None => "UNKNOWN (lock_status query failed)".to_string(),
        };

        let tracked = match s.tracked_name {
            Some(name) => format!("last app_start was '{name}'"),
            None => "no tracked app_start since last app_exit".to_string(),
        };

        let push = match s.last_app_state {
            Some(state) => {
                let name = match state {
                    0 => "APP_CLOSED",
                    1 => "APP_STARTED",
                    _ => "APP_STATE_UNKNOWN",
                };
                format!(
                    "last AppStateResponse={name} ({} ms ago)",
                    s.last_app_state_age_ms.unwrap_or(0)
                )
            }
            None => "no AppStateResponse received (normal for non-RPC apps)".to_string(),
        };

        ToolOutput::text(format!(
            "STATUS: device={device}; tracked={tracked}; {push}."
        ))
    }

    #[tool(description = "Read the last error stored by an RPC-aware app \
                       (GetError: code + human-readable text).")]
    pub async fn app_error(&self) -> ToolOutput {
        match self.rpc.get_error().await {
            Ok((code, text)) if text.is_empty() => {
                ToolOutput::text(format!("OK: code={code}, no error text"))
            }
            Ok((code, text)) => ToolOutput::text(format!("OK: code={code} text={text}")),
            Err(e) => ToolOutput::text(format!("error reading app error: {e}")),
        }
    }

    #[tool(
        description = "List installed .fap apps whose name contains the query \
                       (case-insensitive). Use this to find the exact name/path \
                       for app_start. Empty query lists the first 100 apps."
    )]
    pub async fn app_list(&self, query: Option<String>) -> ToolOutput {
        let query = query.unwrap_or_default();
        match self.rpc.search_apps(&query).await {
            Ok(matches) if matches.is_empty() => {
                ToolOutput::text(format!("no installed apps match '{query}'"))
            }
            Ok(matches) => {
                let mut out = format!("apps matching '{query}':\n");
                for (name, path) in matches {
                    out.push_str(&format!("  {name} -> {path}\n"));
                }
                ToolOutput::text(out)
            }
            Err(e) => ToolOutput::text(format!("error listing apps: {e}")),
        }
    }

    // ------------------------------------------------------------------
    // Storage
    // ------------------------------------------------------------------
    #[tool(description = "List files in a directory on Flipper Zero")]
    pub async fn storage_list(&self, path: String) -> ToolOutput {
        match self.rpc.storage_list(&path).await {
            Ok(entries) => {
                if entries.is_empty() {
                    return ToolOutput::text(format!("listing '{path}': empty"));
                }
                let mut out = format!("listing '{path}':\n");
                for e in &entries {
                    let kind = if e.is_dir { "dir " } else { "file" };
                    out.push_str(&format!("  [{}] {} ({} bytes)\n", kind, e.name, e.size));
                }
                ToolOutput::text(out)
            }
            Err(e) => ToolOutput::text(format!("error listing '{path}': {e}")),
        }
    }

    #[tool(description = "Read a file from Flipper Zero")]
    pub async fn storage_read(&self, path: String) -> ToolOutput {
        StorageTools.storage_read(path).await
    }

    #[tool(description = "Write a file to Flipper Zero")]
    pub async fn storage_write(&self, path: String, content: String) -> ToolOutput {
        StorageTools.storage_write(path, content).await
    }

    #[tool(description = "Delete a file or directory")]
    pub async fn storage_delete(&self, path: String) -> ToolOutput {
        StorageTools.storage_delete(path).await
    }

    #[tool(description = "Create a directory")]
    pub async fn storage_mkdir(&self, path: String) -> ToolOutput {
        StorageTools.storage_mkdir(path).await
    }

    // ------------------------------------------------------------------
    // GUI
    // ------------------------------------------------------------------
    #[tool(
        description = "Capture a single screen frame from Flipper Zero and return \
                       it as 64x32 ASCII art (sampled from the real 128x64 frame)."
    )]
    pub async fn screen_frame(&self) -> ToolOutput {
        match self.rpc.screen_frame().await {
            Ok(data) => ToolOutput::text(format!(
                "SCREEN FRAME ({} bytes):\n{}",
                data.len(),
                render_frame_ascii(&data)
            )),
            Err(e) => ToolOutput::text(format!("error capturing screen: {e}")),
        }
    }

    #[tool(
        description = "Alias for screen_frame: captures one screen frame (there is \
                       no persistent stream because it would flood the BLE channel)."
    )]
    pub async fn screen_stream(&self) -> ToolOutput {
        match self.rpc.screen_frame().await {
            Ok(data) => ToolOutput::text(format!(
                "SCREEN FRAME ({} bytes):\n{}",
                data.len(),
                render_frame_ascii(&data)
            )),
            Err(e) => ToolOutput::text(format!("error capturing screen: {e}")),
        }
    }

    #[tool(description = "Send a short button press to Flipper Zero")]
    pub async fn send_input(&self, button: String) -> ToolOutput {
        match self.rpc.send_input_event(&button, "short").await {
            Ok(()) => ToolOutput::text(format!("SENT: button '{button}' short sequence.")),
            Err(e) => ToolOutput::text(format!("error pressing '{button}': {e}")),
        }
    }

    // ------------------------------------------------------------------
    // Sub-GHz, IR, NFC, BadUSB (заглушки)
    // ------------------------------------------------------------------
    #[tool(description = "Transmit a Sub-GHz signal")]
    pub async fn subghz_tx(&self, frequency: u64, data: String) -> ToolOutput {
        SubGhzTools.subghz_tx(frequency, data).await
    }

    #[tool(description = "Receive Sub-GHz signals")]
    pub async fn subghz_rx(&self, frequency: u64) -> ToolOutput {
        SubGhzTools.subghz_rx(frequency).await
    }

    #[tool(description = "Transmit an IR signal")]
    pub async fn ir_tx(&self, protocol: String, data: String) -> ToolOutput {
        IrTools.ir_tx(protocol, data).await
    }

    #[tool(description = "Receive IR signals")]
    pub async fn ir_rx(&self) -> ToolOutput {
        IrTools.ir_rx().await
    }

    #[tool(description = "Emulate an NFC tag")]
    pub async fn nfc_emulate(&self, data: String) -> ToolOutput {
        NfcTools.nfc_emulate(data).await
    }

    #[tool(description = "Read an NFC tag")]
    pub async fn nfc_read(&self) -> ToolOutput {
        NfcTools.nfc_read().await
    }

    #[tool(description = "Run a BadUSB script")]
    pub async fn badusb_run(&self, script: String) -> ToolOutput {
        BadUsbTools.badusb_run(script).await
    }
}

pub async fn run_stdio(rpc: Arc<RpcClient>) -> Result<(), McpError> {
    use mcpkit::server::ServerBuilder;
    use mcpkit::transport::stdio::StdioTransport;

    let transport = StdioTransport::new();
    let built = ServerBuilder::new(FlipperMcpServer::new(rpc.clone()))
        .with_tools(FlipperMcpServer::new(rpc))
        .build();
    built.serve(transport).await
}

#[cfg(test)]
mod tests {
    use crate::mcp::rpc::render_frame_ascii;

    #[test]
    fn ascii_frame_is_64x32() {
        let data = [0u8; 1024];
        let out = render_frame_ascii(&data);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 32);
        assert!(lines.iter().all(|line| line.chars().count() == 64));
    }

    #[test]
    fn ascii_frame_draws_first_pixel() {
        let mut data = [0u8; 1024];
        data[0] = 0b0000_0001;
        let out = render_frame_ascii(&data);
        assert!(out.starts_with('#'));
    }

    #[test]
    fn ascii_frame_tolerates_short_buffer() {
        let out = render_frame_ascii(&[]);
        assert_eq!(out.lines().count(), 32);
    }
}
