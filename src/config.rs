use clap::Parser;
use figment::{
    providers::{Env, Format, Serialized, Toml},
    Figment,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::error::{FlipperError, Result};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum LlmProvider {
    #[default]
    Ollama,
    OpenAi,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmConfig {
    #[serde(default)]
    pub provider: LlmProvider,
    #[serde(default = "default_ollama_url")]
    pub base_url: String,
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_llm_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "default_true")]
    pub tool_calling: bool,
    #[serde(default = "default_system_prompt")]
    pub system_prompt: String,
}

fn default_ollama_url() -> String {
    "http://localhost:11434".into()
}
fn default_model() -> String {
    "qwen2.5:3b".into()
}
fn default_temperature() -> f32 {
    0.7
}
fn default_max_tokens() -> u32 {
    2048
}
fn default_llm_timeout() -> u64 {
    120
}
fn default_true() -> bool {
    true
}

fn default_system_prompt() -> String {
    r#"You control a Flipper Zero device through tools. Be precise and honest.

READ TOOL RESULTS LITERALLY:
- CONFIRMED: the device itself confirmed the result via AppLockStatus
  (loader lock state). This is a real device state, not a guess.
- STILL_RUNNING: the device reports the app is still running.
- NOT_CONFIRMED / UNKNOWN: the request was sent, but the device did not confirm it.
- STATUS: app_status output; device=RUNNING/IDLE is the real loader state.
- OK / SENT: delivery only, NOT proof that the goal was achieved.
- ERROR: failure; read the status code in the message.

RULES:
1. Call ONE tool at a time and wait for its result.
2. Claim "app closed" ONLY after an app_exit result starting with CONFIRMED:.
   If the result starts with STILL_RUNNING, say that the app is still running.
3. Claim "app running" ONLY after app_status shows device=RUNNING,
   or app_start returns CONFIRMED.
4. Do NOT repeat the same tool with the same arguments more than twice.
5. If app_start fails with status 17 (ERROR_APP_SYSTEM_LOCKED), call app_exit,
   then retry app_start once.
6. If app_start says the app was not found or is ambiguous, call app_list with
   a short query (e.g. "weather", "meteo", "station"). If that returns nothing,
   call app_list without a query and scan the names, then retry app_start with
   the exact path. If app_list finds nothing, try the exact builtin app name
   (e.g. "Weather", "NFC").
7. If the user asks for logs and the app is not RPC-aware, explain that generic
   .fap apps have no RPC log channel; offer screen_frame as the visual state.
8. Reply in the user's language with a short, factual status.
   Never invent success."#
        .into()
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            provider: LlmProvider::default(),
            base_url: default_ollama_url(),
            model: default_model(),
            api_key: None,
            temperature: default_temperature(),
            max_tokens: default_max_tokens(),
            timeout_secs: default_llm_timeout(),
            tool_calling: default_true(),
            system_prompt: default_system_prompt(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BleConfig {
    #[serde(default)]
    pub pin: Option<String>,
    #[serde(default = "default_scan_timeout")]
    pub scan_timeout: u64,
    #[serde(default = "default_true")]
    pub use_mock: bool,
    #[serde(default = "default_device_prefix")]
    pub device_name_prefix: String,
}

fn default_scan_timeout() -> u64 {
    10
}
fn default_device_prefix() -> String {
    "Flipper".into()
}

impl Default for BleConfig {
    fn default() -> Self {
        Self {
            pin: None,
            scan_timeout: default_scan_timeout(),
            use_mock: true,
            device_name_prefix: default_device_prefix(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    #[serde(default)]
    pub ble: BleConfig,
    #[serde(default)]
    pub llm: LlmConfig,
    #[serde(skip)]
    pub config_path: Option<PathBuf>,
}

#[derive(Parser, Debug, Clone)]
#[command(name = "flipper-zero-mcp", version, about)]
pub struct CliArgs {
    #[arg(long, env = "FLIPPER_MCP_CONFIG")]
    pub config: Option<PathBuf>,

    #[arg(long, env = "FLIPPER_PIN")]
    pub pin: Option<String>,

    #[arg(long, env = "FLIPPER_SCAN_TIMEOUT")]
    pub scan_timeout: Option<u64>,

    #[arg(long, env = "FLIPPER_USE_MOCK")]
    pub use_mock_ble: Option<bool>,

    #[arg(long, env = "FLIPPER_DEVICE_PREFIX")]
    pub device_prefix: Option<String>,

    #[arg(long, env = "LLM_PROVIDER")]
    pub llm_provider: Option<String>,

    #[arg(long, env = "LLM_BASE_URL")]
    pub llm_base_url: Option<String>,

    #[arg(long, env = "LLM_MODEL")]
    pub llm_model: Option<String>,

    #[arg(long, env = "LLM_API_KEY")]
    pub llm_api_key: Option<String>,

    #[arg(long, env = "LLM_TEMPERATURE")]
    pub llm_temperature: Option<f32>,

    #[arg(long, env = "LLM_MAX_TOKENS")]
    pub llm_max_tokens: Option<u32>,

    #[arg(long, env = "LLM_TIMEOUT")]
    pub llm_timeout: Option<u64>,

    #[arg(long, env = "LLM_TOOL_CALLING")]
    pub llm_tool_calling: Option<bool>,

    #[arg(long, env = "LLM_SYSTEM_PROMPT")]
    pub llm_system_prompt: Option<String>,

    #[arg(long)]
    pub list_models: bool,

    /// Промпт для LLM. Если задан, сервер работает в режиме чата
    /// (Ollama получает tools и выполняет действия через MCP).
    #[arg(long)]
    pub chat: Option<String>,
}

pub fn default_config_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "flipper-zero-mcp")
        .map(|d| d.config_dir().join("config.toml"))
}

impl AppConfig {
    pub fn load(cli: &CliArgs) -> Result<Self> {
        let mut figment = Figment::from(Serialized::defaults(AppConfig::default()));

        let toml_path = cli
            .config
            .clone()
            .or_else(default_config_path)
            .filter(|p| p.exists());

        if let Some(path) = &toml_path {
            figment = figment.merge(Toml::file(path));
        }

        figment = figment.merge(Env::prefixed("FLIPPER_MCP_").split("__"));

        if let Some(pin) = &cli.pin {
            figment = figment.merge(("ble.pin", pin.clone()));
        }
        if let Some(t) = cli.scan_timeout {
            figment = figment.merge(("ble.scan_timeout", t));
        }
        if let Some(m) = cli.use_mock_ble {
            figment = figment.merge(("ble.use_mock", m));
        }
        if let Some(p) = &cli.device_prefix {
            figment = figment.merge(("ble.device_name_prefix", p.clone()));
        }
        if let Some(p) = &cli.llm_provider {
            let provider = match p.to_lowercase().as_str() {
                "ollama" => LlmProvider::Ollama,
                "openai" => LlmProvider::OpenAi,
                other => {
                    return Err(FlipperError::Config(format!(
                        "Unknown LLM provider: {other}. Use 'ollama' or 'openai'"
                    )))
                }
            };
            figment = figment.merge(("llm.provider", provider));
        }
        if let Some(u) = &cli.llm_base_url {
            figment = figment.merge(("llm.base_url", u.clone()));
        }
        if let Some(m) = &cli.llm_model {
            figment = figment.merge(("llm.model", m.clone()));
        }
        if let Some(k) = &cli.llm_api_key {
            figment = figment.merge(("llm.api_key", k.clone()));
        }
        if let Some(t) = cli.llm_temperature {
            figment = figment.merge(("llm.temperature", t));
        }
        if let Some(m) = cli.llm_max_tokens {
            figment = figment.merge(("llm.max_tokens", m));
        }
        if let Some(t) = cli.llm_timeout {
            figment = figment.merge(("llm.timeout_secs", t));
        }
        if let Some(tc) = cli.llm_tool_calling {
            figment = figment.merge(("llm.tool_calling", tc));
        }
        if let Some(sp) = &cli.llm_system_prompt {
            figment = figment.merge(("llm.system_prompt", sp.clone()));
        }

        let mut config: AppConfig = figment
            .extract()
            .map_err(|e| FlipperError::Config(e.to_string()))?;

        config.config_path = toml_path;

        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        if self.llm.model.trim().is_empty() {
            return Err(FlipperError::Config(
                "LLM model name cannot be empty".into(),
            ));
        }
        if self.llm.base_url.trim().is_empty() {
            return Err(FlipperError::Config("LLM base_url cannot be empty".into()));
        }
        if !self.llm.base_url.starts_with("http://") && !self.llm.base_url.starts_with("https://") {
            return Err(FlipperError::Config(format!(
                "LLM base_url must start with http:// or https://, got: {}",
                self.llm.base_url
            )));
        }
        if !(0.0..=2.0).contains(&self.llm.temperature) {
            return Err(FlipperError::Config(format!(
                "temperature must be in [0.0, 2.0], got: {}",
                self.llm.temperature
            )));
        }
        if self.llm.max_tokens == 0 {
            return Err(FlipperError::Config("max_tokens must be > 0".into()));
        }
        if self.llm.timeout_secs == 0 {
            return Err(FlipperError::Config("timeout_secs must be > 0".into()));
        }
        if self.llm.provider == LlmProvider::OpenAi && self.llm.api_key.is_none() {
            tracing::warn!(
                "OpenAI provider selected without api_key. \
                 Some endpoints (LM Studio, vLLM) do not require it."
            );
        }
        Ok(())
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| FlipperError::Config(format!("Cannot create config dir: {e}")))?;
        }
        let toml_str =
            toml::to_string_pretty(self).map_err(|e| FlipperError::Config(e.to_string()))?;
        std::fs::write(path, toml_str)
            .map_err(|e| FlipperError::Config(format!("Cannot write config: {e}")))?;
        Ok(())
    }
}
