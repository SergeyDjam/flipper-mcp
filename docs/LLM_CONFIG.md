# Конфигурация LLM

## Приоритеты загрузки

1. Значения по умолчанию (встроены в код)
2. TOML-файл (`--config` или `~/.config/flipper-zero-mcp/config.toml`)
3. Переменные окружения (`LLM_*`, `FLIPPER_*`, `FLIPPER_MCP_*`)
4. CLI-аргументы (наивысший приоритет)

## Провайдеры

### Ollama (по умолчанию)

```bash
flipper-zero-mcp --llm-provider ollama \
                 --llm-base-url http://localhost:11434 \
                 --llm-model qwen2.5:3b