//! Универсальный LLM-клиент.

use crate::config::{LlmConfig, LlmProvider};
use crate::error::{FlipperError, Result};
use ollama_rs::{
    generation::chat::{request::ChatMessageRequest, ChatMessage, MessageRole},
    generation::tools::ToolInfo,
    Ollama,
};
use std::time::Duration;

pub struct LlmBridge {
    inner: LlmBackend,
    config: LlmConfig,
}

enum LlmBackend {
    Ollama(Ollama),
    OpenAi(OpenAiCompatible),
}

struct OpenAiCompatible {
    base_url: String,
    api_key: Option<String>,
    http: reqwest::Client,
}

impl LlmBridge {
    pub fn new(config: LlmConfig) -> Result<Self> {
        let inner = match config.provider {
            LlmProvider::Ollama => {
                let ollama = Ollama::try_new(config.base_url.clone())
                    .map_err(|e| FlipperError::Ollama(e.to_string()))?;
                LlmBackend::Ollama(ollama)
            }
            LlmProvider::OpenAi => {
                let http = reqwest::Client::builder()
                    .timeout(Duration::from_secs(config.timeout_secs))
                    .build()
                    .map_err(|e| FlipperError::Config(e.to_string()))?;
                LlmBackend::OpenAi(OpenAiCompatible {
                    base_url: config.base_url.trim_end_matches('/').to_string(),
                    api_key: config.api_key.clone(),
                    http,
                })
            }
        };

        Ok(Self { inner, config })
    }

    pub fn config(&self) -> &LlmConfig {
        &self.config
    }

    pub async fn list_models(&self) -> Result<Vec<String>> {
        match &self.inner {
            LlmBackend::Ollama(client) => {
                let models = client
                    .list_local_models()
                    .await
                    .map_err(|e| FlipperError::Ollama(e.to_string()))?;
                Ok(models.into_iter().map(|m| m.name).collect())
            }
            LlmBackend::OpenAi(api) => {
                let mut req = api.http.get(format!("{}/v1/models", api.base_url));
                if let Some(key) = &api.api_key {
                    req = req.bearer_auth(key);
                }
                let resp = req
                    .send()
                    .await
                    .map_err(|e| FlipperError::Ollama(format!("HTTP: {e}")))?;
                let json: serde_json::Value = resp
                    .json()
                    .await
                    .map_err(|e| FlipperError::Ollama(e.to_string()))?;
                Ok(json["data"]
                    .as_array()
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|m| m["id"].as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default())
            }
        }
    }

    pub async fn chat_with_tools(
        &self,
        messages: Vec<ChatMessage>,
        tools: Vec<ToolInfo>,
    ) -> Result<ChatMessage> {
        match &self.inner {
            LlmBackend::Ollama(client) => {
                let mut request = ChatMessageRequest::new(self.config.model.clone(), messages);

                if !tools.is_empty() && self.config.tool_calling {
                    request = request.tools(tools);
                }

                let response = client
                    .send_chat_messages(request)
                    .await
                    .map_err(|e| FlipperError::Ollama(e.to_string()))?;

                Ok(response.message)
            }
            LlmBackend::OpenAi(api) => self.openai_chat(api, messages, tools).await,
        }
    }

    async fn openai_chat(
        &self,
        api: &OpenAiCompatible,
        messages: Vec<ChatMessage>,
        tools: Vec<ToolInfo>,
    ) -> Result<ChatMessage> {
        let messages_json: Vec<serde_json::Value> = messages
            .iter()
            .map(|m| {
                serde_json::json!({
                    "role": format!("{:?}", m.role).to_lowercase(),
                    "content": m.content,
                    "tool_calls": m.tool_calls.iter().map(|tc| {
                        serde_json::json!({
                            "function": {
                                "name": tc.function.name,
                                "arguments": tc.function.arguments,
                            }
                        })
                    }).collect::<Vec<_>>(),
                })
            })
            .collect();

        let tools_json: Vec<serde_json::Value> = tools
            .iter()
            .map(|t| {
                serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": t.function.name,
                        "description": t.function.description,
                        "parameters": t.function.parameters,
                    }
                })
            })
            .collect();

        let body = serde_json::json!({
            "model": self.config.model,
            "messages": messages_json,
            "temperature": self.config.temperature,
            "max_tokens": self.config.max_tokens,
            "tools": if tools_json.is_empty() || !self.config.tool_calling {
                serde_json::Value::Null
            } else {
                serde_json::Value::Array(tools_json)
            },
        });

        let mut req = api
            .http
            .post(format!("{}/v1/chat/completions", api.base_url))
            .json(&body);
        if let Some(key) = &api.api_key {
            req = req.bearer_auth(key);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| FlipperError::Ollama(format!("HTTP: {e}")))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            return Err(FlipperError::Ollama(format!("HTTP {status}: {text}")));
        }

        let json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| FlipperError::Ollama(e.to_string()))?;

        let message = &json["choices"][0]["message"];
        let content = message["content"].as_str().unwrap_or("").to_string();

        let tool_calls = message["tool_calls"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|tc| {
                        let name = tc["function"]["name"].as_str()?.to_string();
                        let args_str = tc["function"]["arguments"].as_str().unwrap_or("{}");
                        let arguments: serde_json::Value =
                            serde_json::from_str(args_str).unwrap_or(serde_json::json!({}));
                        Some(ollama_rs::generation::tools::ToolCall {
                            function: ollama_rs::generation::tools::ToolCallFunction {
                                name,
                                arguments,
                            },
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        Ok(ChatMessage {
            role: MessageRole::Assistant,
            content,
            tool_calls,
            images: None,
            thinking: None,
        })
    }
}
