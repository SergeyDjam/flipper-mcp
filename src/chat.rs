//! Чат-режим: пользователь → Ollama → MCP-инструменты → Flipper.

use std::sync::Arc;

use ollama_rs::generation::chat::{ChatMessage, MessageRole};
use ollama_rs::generation::tools::{ToolFunctionInfo, ToolInfo, ToolType};
use schemars::{JsonSchema, SchemaGenerator};

use crate::config::LlmConfig;
use crate::error::{FlipperError, Result};
use crate::mcp::rpc::{render_frame_ascii, ExitOutcome, RpcClient};
use crate::ollama::client::LlmBridge;
use crate::ollama::tool_calling::run_tool_loop;

// ---------------------------------------------------------------------------
// Параметры инструментов в виде структур с JsonSchema derive.
// В schemars 1.x Schema — newtype над serde_json::Value, RootSchema удалён.
// ---------------------------------------------------------------------------

#[derive(JsonSchema)]
struct PingParams {}

#[derive(JsonSchema)]
struct DeviceInfoParams {}

#[derive(JsonSchema)]
// Поля читает только schemars при генерации JSON-схемы инструмента.
#[allow(dead_code)]
struct AppStartParams {
    /// App name ('snake', 'gameoflife') or full path
    /// ('/ext/apps/Games/snake.fap').
    name: String,
    /// Optional launch arguments. Use 'RPC' only for apps that implement
    /// the Flipper RPC app API; leave empty for regular games.
    args: Option<String>,
}

#[derive(JsonSchema)]
// Поля читает только schemars при генерации JSON-схемы инструмента.
#[allow(dead_code)]
struct AppListParams {
    /// Substring to search in installed .fap names (case-insensitive).
    /// Empty query lists the first 100 apps.
    query: Option<String>,
}

#[derive(JsonSchema)]
struct AppExitParams {}

#[derive(JsonSchema)]
// Поля читает только schemars при генерации JSON-схемы инструмента.
#[allow(dead_code)]
struct AppButtonPressParams {
    /// up | down | right | left | ok | back
    key: String,
    /// short | long | press | release | repeat (default: short)
    kind: Option<String>,
}

#[derive(JsonSchema)]
struct AppStatusParams {}

#[derive(JsonSchema)]
struct AppErrorParams {}

#[derive(JsonSchema)]
// Поле читает только schemars при генерации JSON-схемы инструмента.
#[allow(dead_code)]
struct StorageListParams {
    /// Path, e.g. /ext/apps/Games
    path: String,
}

#[derive(JsonSchema)]
struct ScreenFrameParams {}

fn tool<P: JsonSchema>(name: &str, desc: &str) -> ToolInfo {
    let mut generator = SchemaGenerator::default();
    let schema = P::json_schema(&mut generator);

    ToolInfo {
        tool_type: ToolType::Function,
        function: ToolFunctionInfo {
            name: name.to_string(),
            description: desc.to_string(),
            parameters: schema,
        },
    }
}

pub fn build_tools() -> Vec<ToolInfo> {
    vec![
        tool::<PingParams>("ping", "Ping the Flipper Zero to check connectivity."),
        tool::<DeviceInfoParams>(
            "device_info",
            "Get firmware and hardware info from Flipper Zero.",
        ),
        tool::<AppStartParams>(
            "app_start",
            "Start an app on Flipper Zero by name. \
             Pass short name ('snake', 'gameoflife') or full path \
             ('/ext/apps/Games/snake.fap'). \
             Optional args='RPC' only for apps implementing the RPC app API. \
             The result is confirmed against the device loader state: \
             CONFIRMED means the device reports the app as running.",
        ),
        tool::<AppListParams>(
            "app_list",
            "List installed .fap apps whose name contains the query (case-insensitive). \
             Use this before app_start to find the exact name/path. \
             An empty query lists the first 100 apps.",
        ),
        tool::<AppExitParams>(
            "app_exit",
            "Exit the running app: first AppExitRequest (RPC-aware apps only), \
             then BACK (works for any app). The server waits and re-reads the \
             device loader state. Read the result literally: \
             CONFIRMED = app closed; STILL_RUNNING = it did not close.",
        ),
        tool::<AppButtonPressParams>(
            "app_button_press",
            "Send ONE button press to the running app. \
             REQUIRED key: up|down|right|left|ok|back. \
             Optional kind: short|long|press|release|repeat (default: short). \
             Always include key in the arguments. \
             Do not repeat the same press twice in a row.",
        ),
        tool::<AppStatusParams>(
            "app_status",
            "Query the real device state (AppLockStatus → loader lock) and report \
             it separately from the local journal. Use this to verify whether an \
             app is actually running after app_start/app_exit.",
        ),
        tool::<AppErrorParams>(
            "app_error",
            "Read the last error stored by an RPC-aware app (code + text). \
             For regular .fap apps this is usually empty.",
        ),
        tool::<StorageListParams>(
            "storage_list",
            "List files and directories on Flipper Zero.",
        ),
        tool::<ScreenFrameParams>(
            "screen_frame",
            "Capture the real Flipper screen (128x64) rendered as ASCII 64x32. \
             Use it to verify the visible app state when RPC status is unclear.",
        ),
    ]
}

pub async fn dispatch_tool(
    rpc: Arc<RpcClient>,
    name: String,
    args: serde_json::Value,
) -> Result<String> {
    match name.as_str() {
        "ping" => {
            let data = rpc.ping().await?;
            Ok(format!("OK: pong (data={data:?})"))
        }
        "device_info" => {
            let info = rpc.device_info().await?;
            Ok(format!(
                "OK: firmware={} branch={} commit={} hw_model={} hw_ver={}",
                info.firmware_version,
                info.firmware_branch,
                info.firmware_commit,
                info.hardware_model,
                info.hardware_ver,
            ))
        }
        "app_start" => {
            let app = args
                .get("name")
                .and_then(|v| v.as_str())
                .ok_or_else(|| FlipperError::Rpc("app_start: missing 'name'".into()))?;
            let app_args = args.get("args").and_then(|v| v.as_str()).unwrap_or("");
            match rpc.app_start(app, app_args).await {
                Ok(r) if r.confirmed_running => Ok(format!(
                    "CONFIRMED: app '{app}' is running according to the device loader ({})",
                    r.resolved_path
                )),
                Ok(r) => Ok(format!(
                    "NOT_CONFIRMED: AppStartRequest for '{app}' was accepted ({}), \
                     but the device loader still reports unlocked.",
                    r.resolved_path
                )),
                Err(e) => {
                    let msg = e.to_string();
                    if msg.contains("ERROR_APP_SYSTEM_LOCKED") || msg.contains("status=17") {
                        Ok(format!(
                            "ERROR: cannot start '{app}' — another app holds the loader. \
                             app_exit was attempted; call app_start once more. Details: {e}"
                        ))
                    } else if msg.contains("ERROR_INVALID_PARAMETERS") || msg.contains("status=15")
                    {
                        Ok(format!(
                            "ERROR: app '{app}' not found or the path is invalid. \
                             Use app_list with a short query to find the exact .fap \
                             name/path, then retry app_start. Details: {e}"
                        ))
                    } else {
                        Err(e)
                    }
                }
            }
        }
        "app_exit" => match rpc.app_exit().await {
            Ok(ExitOutcome::AlreadyClosed) => {
                Ok("CONFIRMED: no app is running (device loader unlocked).".into())
            }
            Ok(ExitOutcome::ConfirmedClosed { via }) => Ok(format!(
                "CONFIRMED: app closed via {via}; the device loader reports unlocked."
            )),
            Ok(ExitOutcome::StillRunning) => Ok(
                "STILL_RUNNING: the device loader still reports an app running. \
                 It did NOT close. Do not claim it exited."
                    .into(),
            ),
            Ok(ExitOutcome::Unknown { locked }) => Ok(format!(
                "UNKNOWN: could not query the loader state (locked={locked:?}). \
                 Do not claim the app exited; use screen_frame to verify."
            )),
            Err(e) => Err(e),
        },
        "app_button_press" => {
            let key = args
                .get("key")
                .and_then(|v| v.as_str())
                .ok_or_else(|| FlipperError::Rpc("app_button_press: missing 'key'".into()))?;
            let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("short");
            rpc.app_button_press(key, kind).await?;
            Ok(format!("SENT: button '{key}' ({kind})."))
        }
        "app_status" => {
            let s = rpc.app_status().await;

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
                None => "no AppStateResponse received".to_string(),
            };

            Ok(format!(
                "STATUS: device={device}; tracked={tracked}; {push}."
            ))
        }
        "app_error" => match rpc.get_error().await {
            Ok((code, text)) if text.is_empty() => Ok(format!("OK: code={code}, no error text")),
            Ok((code, text)) => Ok(format!("OK: code={code} text={text}")),
            Err(e) => Err(e),
        },
        "app_list" => {
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let matches = rpc.search_apps(query).await?;
            if matches.is_empty() {
                Ok(format!("OK: no installed apps match '{query}'"))
            } else {
                let mut out = format!("OK: apps matching '{query}':\n");
                for (name, path) in matches {
                    out.push_str(&format!("  {name} -> {path}\n"));
                }
                Ok(out)
            }
        }
        "screen_frame" => {
            let data = rpc.screen_frame().await?;
            Ok(format!(
                "OK: screen frame ({} bytes)\n{}",
                data.len(),
                render_frame_ascii(&data)
            ))
        }
        "storage_list" => {
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .ok_or_else(|| FlipperError::Rpc("storage_list: missing 'path'".into()))?;
            let entries = rpc.storage_list(path).await?;
            let mut out = format!("OK: listing '{path}':\n");
            for e in &entries {
                let kind = if e.is_dir { "dir " } else { "file" };
                out.push_str(&format!("  [{}] {} ({} bytes)\n", kind, e.name, e.size));
            }
            if entries.is_empty() {
                out.push_str("  (empty)\n");
            }
            Ok(out)
        }
        other => Err(FlipperError::Rpc(format!("unknown tool: {other}"))),
    }
}

pub async fn run_chat(
    rpc: Arc<RpcClient>,
    llm_config: LlmConfig,
    prompt: String,
) -> anyhow::Result<()> {
    let bridge = LlmBridge::new(llm_config.clone())
        .map_err(|e| anyhow::anyhow!("LLM bridge init failed: {e}"))?;

    let messages = vec![
        ChatMessage {
            role: MessageRole::System,
            content: llm_config.system_prompt.clone(),
            tool_calls: vec![],
            images: None,
            thinking: None,
        },
        ChatMessage {
            role: MessageRole::User,
            content: prompt.clone(),
            tool_calls: vec![],
            images: None,
            thinking: None,
        },
    ];

    let tools = build_tools();
    let rpc_for_executor = rpc.clone();

    let final_text = run_tool_loop(
        &bridge,
        messages,
        tools,
        move |name: String, args: serde_json::Value| {
            let rpc = rpc_for_executor.clone();
            async move { dispatch_tool(rpc, name, args).await }
        },
        20,
    )
    .await
    .map_err(|e| anyhow::anyhow!("tool loop failed: {e}"))?;

    println!("\n=== LLM final answer ===\n{final_text}");
    Ok(())
}
