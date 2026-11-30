use clap::Parser;
use flipper_zero_mcp::config::{AppConfig, CliArgs, LlmProvider};
use serial_test::serial;

fn cli(args: &[&str]) -> CliArgs {
    let mut v = vec!["flipper-zero-mcp"];
    v.extend_from_slice(args);
    CliArgs::parse_from(v)
}

#[test]
#[serial]
fn select_ollama_model_via_cli() {
    let cfg = AppConfig::load(&cli(&["--llm-model", "llama3.2:3b"])).unwrap();
    assert_eq!(cfg.llm.model, "llama3.2:3b");
    assert_eq!(cfg.llm.provider, LlmProvider::Ollama);
}

#[test]
#[serial]
fn select_openai_provider_via_cli() {
    let cfg = AppConfig::load(&cli(&[
        "--llm-provider",
        "openai",
        "--llm-base-url",
        "http://localhost:1234",
        "--llm-model",
        "local-model",
        "--llm-api-key",
        "sk-test",
    ]))
    .unwrap();
    assert_eq!(cfg.llm.provider, LlmProvider::OpenAi);
    assert_eq!(cfg.llm.model, "local-model");
    assert_eq!(cfg.llm.api_key.as_deref(), Some("sk-test"));
}

#[test]
#[serial]
fn remote_ollama_url_supported() {
    let cfg = AppConfig::load(&cli(&[
        "--llm-base-url",
        "http://192.168.1.42:11434",
        "--llm-model",
        "qwen2.5:3b",
    ]))
    .unwrap();
    assert_eq!(cfg.llm.base_url, "http://192.168.1.42:11434");
}

#[test]
#[serial]
fn tool_calling_can_be_disabled() {
    let cfg = AppConfig::load(&cli(&["--llm-tool-calling", "false"])).unwrap();
    assert!(!cfg.llm.tool_calling);
}

#[test]
#[serial]
fn system_prompt_override() {
    let cfg = AppConfig::load(&cli(&["--llm-system-prompt", "You are a testing bot."])).unwrap();
    assert_eq!(cfg.llm.system_prompt, "You are a testing bot.");
}
