//! flipper-zero-mcp — точка входа.

use std::sync::Arc;

use clap::Parser;
use flipper_zero_mcp::{
    ble::{pairing::pair_with_flipper, BleTransport},
    chat::run_chat,
    config::{AppConfig, CliArgs},
    mcp::rpc::RpcClient,
    ollama::client::LlmBridge,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Логирование в stderr, чтобы не конфликтовать с MCP (stdio).
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_target(false)
        .compact()
        .with_writer(std::io::stderr)
        .init();

    let cli = CliArgs::parse();

    let config = match AppConfig::load(&cli) {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("Configuration error: {e}");
            std::process::exit(1);
        }
    };

    tracing::info!(
        provider = ?config.llm.provider,
        model = %config.llm.model,
        base_url = %config.llm.base_url,
        "LLM configuration loaded"
    );

    if let Some(path) = &config.config_path {
        tracing::info!(path = %path.display(), "Config file loaded");
    }

    let bridge = match LlmBridge::new(config.llm.clone()) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("Failed to initialize LLM bridge: {e}");
            std::process::exit(1);
        }
    };

    // --list-models: показать доступные модели и выйти.
    if cli.list_models {
        println!(
            "Available models at {} (provider: {:?}):",
            config.llm.base_url, config.llm.provider
        );
        match bridge.list_models().await {
            Ok(models) if models.is_empty() => println!("  (no models found)"),
            Ok(models) => {
                for m in models {
                    println!("  - {m}");
                }
            }
            Err(e) => {
                eprintln!("Failed to list models: {e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }

    tracing::info!(
        use_mock = config.ble.use_mock,
        scan_timeout = config.ble.scan_timeout,
        device_prefix = %config.ble.device_name_prefix,
        "Initializing BLE transport"
    );

    let transport: Arc<dyn BleTransport> = if config.ble.use_mock {
        use flipper_zero_mcp::ble::mock::MockBleTransport;
        Arc::new(MockBleTransport::new())
    } else {
        #[cfg(feature = "real-ble")]
        {
            use flipper_zero_mcp::ble::real::RealBleTransport;
            Arc::new(RealBleTransport::new().await?)
        }
        #[cfg(not(feature = "real-ble"))]
        {
            anyhow::bail!(
                "real-ble feature not enabled. \
                 Rebuild with `cargo build --features real-ble` \
                 or set `--use-mock-ble=true`."
            );
        }
    };

    // Сопряжение / поиск устройства. Возвращает MAC — он нужен RPC-клиенту
    // для автоматического переподключения, если BLE-канал потеряется.
    let device_address = pair_with_flipper(
        transport.as_ref(),
        config.ble.pin.as_deref(),
        config.ble.scan_timeout,
        &config.ble.device_name_prefix,
    )
    .await?;

    let rpc = Arc::new(RpcClient::new(transport.clone(), device_address));
    rpc.init().await?;

    tracing::info!("BLE connection established and RPC initialized");

    // ------------------------------------------------------------------
    // Режим чата: один промпт → Ollama → tools → Flipper → финальный ответ.
    // ------------------------------------------------------------------
    if let Some(prompt) = cli.chat.clone() {
        tracing::info!(prompt = %prompt, "Starting chat mode");
        run_chat(rpc, config.llm.clone(), prompt).await?;
        return Ok(());
    }

    // ------------------------------------------------------------------
    // Обычный режим: MCP-сервер на stdio.
    // ------------------------------------------------------------------
    tracing::info!(
        provider = ?config.llm.provider,
        model = %config.llm.model,
        "Starting MCP server on stdio"
    );

    if let Err(e) = flipper_zero_mcp::mcp::server::run_stdio(rpc).await {
        tracing::warn!("MCP server stopped: {e}");
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use flipper_zero_mcp::config::LlmProvider;

    fn parse(args: &[&str]) -> CliArgs {
        let mut v = vec!["flipper-zero-mcp"];
        v.extend_from_slice(args);
        CliArgs::parse_from(v)
    }

    #[test]
    fn parses_chat_prompt() {
        let cli = parse(&["--chat", "запусти snake"]);
        assert_eq!(cli.chat.as_deref(), Some("запусти snake"));
    }

    #[test]
    fn parses_llm_args() {
        let cli = parse(&[
            "--llm-provider",
            "openai",
            "--llm-base-url",
            "http://localhost:1234",
            "--llm-model",
            "local-model",
            "--llm-api-key",
            "sk-test",
            "--llm-temperature",
            "0.3",
            "--llm-max-tokens",
            "1024",
            "--llm-timeout",
            "60",
            "--llm-tool-calling",
            "false",
        ]);
        assert_eq!(cli.llm_provider.as_deref(), Some("openai"));
        assert_eq!(cli.llm_base_url.as_deref(), Some("http://localhost:1234"));
        assert_eq!(cli.llm_model.as_deref(), Some("local-model"));
        assert_eq!(cli.llm_api_key.as_deref(), Some("sk-test"));
        assert_eq!(cli.llm_temperature, Some(0.3));
        assert_eq!(cli.llm_max_tokens, Some(1024));
        assert_eq!(cli.llm_timeout, Some(60));
        assert_eq!(cli.llm_tool_calling, Some(false));
    }

    #[test]
    fn parses_ble_args() {
        let cli = parse(&[
            "--pin",
            "123456",
            "--scan-timeout",
            "15",
            "--use-mock-ble",
            "false",
            "--device-prefix",
            "Flipper",
        ]);
        assert_eq!(cli.pin.as_deref(), Some("123456"));
        assert_eq!(cli.scan_timeout, Some(15));
        assert_eq!(cli.use_mock_ble, Some(false));
        assert_eq!(cli.device_prefix.as_deref(), Some("Flipper"));
    }

    #[test]
    fn parses_list_models_flag() {
        let cli = parse(&["--list-models"]);
        assert!(cli.list_models);
    }

    #[test]
    fn parses_config_path() {
        let cli = parse(&["--config", "/tmp/config.toml"]);
        assert_eq!(
            cli.config.as_ref().map(|p| p.to_str().unwrap()),
            Some("/tmp/config.toml")
        );
    }

    #[test]
    fn unknown_provider_is_caught_by_config_load() {
        let cli = parse(&["--llm-provider", "unknown"]);
        let result = AppConfig::load(&cli);
        assert!(result.is_err());
    }

    #[test]
    fn default_provider_is_ollama() {
        let cli = parse(&[]);
        assert!(cli.llm_provider.is_none());
        let _ = LlmProvider::Ollama;
    }
}
