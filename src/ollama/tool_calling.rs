//! Цикл tool calling.

use super::client::LlmBridge;
use crate::error::{FlipperError, Result};
use ollama_rs::generation::chat::{ChatMessage, MessageRole};
use ollama_rs::generation::tools::ToolInfo;

/// Сколько раз подряд один и тот же (name, args) допустим, прежде чем
/// считаем это зацикливанием и прерываем цикл.
const MAX_REPEATED_CALLS: usize = 2;

/// Сколько раз подряд разрешаем модели присылать некорректный tool call,
/// прежде чем вернуть честный ответ вместо падения всего чата.
const MAX_MALFORMED_TOOL_CALLS: usize = 3;

pub enum ToolCallStep {
    CallTool {
        name: String,
        args: serde_json::Value,
    },
    Final(String),
}

pub fn parse_llm_response(msg: &ChatMessage) -> ToolCallStep {
    if let Some(call) = msg.tool_calls.first() {
        return ToolCallStep::CallTool {
            name: call.function.name.clone(),
            args: call.function.arguments.clone(),
        };
    }

    // Некоторые reasoning-модели кладут финальный текст в `thinking`,
    // оставляя `content` пустым. Иначе пользователь получает пустой ответ.
    let thinking = msg.thinking.as_deref().unwrap_or("").trim();
    if msg.content.trim().is_empty() && !thinking.is_empty() {
        return ToolCallStep::Final(thinking.to_string());
    }

    ToolCallStep::Final(msg.content.clone())
}

/// Полный цикл tool calling.
///
/// Прерывает работу, если:
///   - LLM вернула финальный ответ без tool_calls;
///   - превышен лимит итераций;
///   - один и тот же tool с теми же аргументами вызывается
///     MAX_REPEATED_CALLS раз подряд (признак зацикливания).
pub async fn run_tool_loop<F, Fut>(
    bridge: &LlmBridge,
    mut messages: Vec<ChatMessage>,
    tools: Vec<ToolInfo>,
    tool_executor: F,
    max_iterations: usize,
) -> Result<String>
where
    F: Fn(String, serde_json::Value) -> Fut,
    Fut: std::future::Future<Output = Result<String>>,
{
    let mut last_call: Option<(String, String)> = None;
    let mut repeat_count = 0usize;
    let mut last_tool_name: Option<String> = None;
    let mut last_tool_result: Option<String> = None;
    let mut last_exit_result: Option<String> = None;
    let mut malformed_retries = 0usize;
    let mut empty_final_retries = 0usize;

    for iteration in 0..max_iterations {
        tracing::debug!(iteration, "Tool loop iteration");

        let response = match bridge
            .chat_with_tools(messages.clone(), tools.clone())
            .await
        {
            Ok(response) => {
                malformed_retries = 0;
                response
            }
            Err(e) if is_malformed_tool_call(&e) => {
                malformed_retries += 1;
                let error_text = e.to_string();

                tracing::warn!(
                    attempt = malformed_retries,
                    max = MAX_MALFORMED_TOOL_CALLS,
                    error = %error_text,
                    "LLM produced a malformed tool call"
                );

                if malformed_retries >= MAX_MALFORMED_TOOL_CALLS {
                    let last = last_tool_result.as_deref().unwrap_or("нет успешных команд");
                    return Ok(format!(
                        "⚠️ Модель несколько раз подряд сформировала \
                         некорректный tool call, и сервер Ollama его отклонил.\n\
                         Последняя ошибка: {error_text}\n\
                         Последний успешный результат: {last}\n\n\
                         Попробуйте другую модель или переформулируйте запрос. \
                         Устройство не получало новых команд после последней успешной."
                    ));
                }

                messages.push(ChatMessage {
                    role: MessageRole::User,
                    content: format!(
                        "Твой предыдущий tool call отклонён сервером: {error_text}\n\
                         Повтори вызов и обязательно передай ВСЕ обязательные аргументы. \
                         Для app_button_press обязателен key: up|down|right|left|ok|back. \
                         kind необязателен: short|long|press|release|repeat. \
                         Для app_start обязателен name. \
                         Для storage_list обязателен path."
                    ),
                    tool_calls: vec![],
                    images: None,
                    thinking: None,
                });
                continue;
            }
            Err(e) => return Err(e),
        };

        match parse_llm_response(&response) {
            ToolCallStep::CallTool { name, args } => {
                // Проверка на зацикливание: тот же tool с теми же args.
                let args_str = serde_json::to_string(&args).unwrap_or_default();
                let current = (name.clone(), args_str);

                if let Some((last_name, last_args)) = &last_call {
                    if last_name == &current.0 && last_args == &current.1 {
                        repeat_count += 1;
                    } else {
                        repeat_count = 0;
                    }
                }
                last_call = Some(current);

                if repeat_count >= MAX_REPEATED_CALLS {
                    tracing::warn!(
                        tool = %name,
                        repeat_count,
                        "LLM is looping — same tool called with same args repeatedly. \
                         Aborting tool loop."
                    );
                    // Возвращаем финальный текст: последнее сообщение ассистента
                    // без tool_calls, либо текст с описанием проблемы.
                    let fallback = if response.content.trim().is_empty() {
                        let last = last_tool_result.as_deref().unwrap_or("нет результата");
                        format!(
                            "Остановлено: модель повторно вызывает {name} с теми же аргументами. \
                             Последний результат инструмента: {last}"
                        )
                    } else {
                        response.content
                    };
                    return Ok(fallback);
                }

                tracing::info!(tool = %name, args = ?args, "LLM requested tool call");

                let result = match tool_executor(name.clone(), args).await {
                    Ok(r) => r,
                    Err(e) => {
                        tracing::warn!(tool = %name, error = %e, "Tool execution failed");
                        format!("error executing tool {name}: {e}")
                    }
                };

                if name == "app_exit" {
                    last_exit_result = Some(result.clone());
                }
                last_tool_name = Some(name.clone());
                last_tool_result = Some(result.clone());

                messages.push(response);
                messages.push(ChatMessage {
                    role: MessageRole::Tool,
                    content: result,
                    tool_calls: vec![],
                    images: None,
                    thinking: None,
                });
            }
            ToolCallStep::Final(text) => {
                if text.trim().is_empty() {
                    if empty_final_retries == 0 {
                        empty_final_retries += 1;
                        tracing::warn!(
                            "LLM returned an empty final answer; asking for a short summary"
                        );
                        messages.push(ChatMessage {
                            role: MessageRole::User,
                            content: "Дай финальный ответ пользователю: кратко опиши, \
                                      что удалось, что не удалось и какой сейчас статус Flipper. \
                                      Не вызывай инструменты."
                                .into(),
                            tool_calls: vec![],
                            images: None,
                            thinking: None,
                        });
                        continue;
                    }

                    let last_tool = last_tool_name.as_deref().unwrap_or("нет");
                    let last = last_tool_result.as_deref().unwrap_or("нет данных");
                    return Ok(format!(
                        "Модель не сформировала финальный ответ. \
                         Последний инструмент: {last_tool}. Результат: {last}\n\n\
                         Если задача не выполнена, уточните имя приложения через app_list \
                         или повторите запрос."
                    ));
                }

                let guard_result = match last_tool_name.as_deref() {
                    Some("app_exit") | Some("app_start") => last_tool_result.as_ref(),
                    _ => last_exit_result.as_ref().or(last_tool_result.as_ref()),
                };

                let correction = guard_result.filter(|result| {
                    is_negative_device_state(result.as_str()) && claims_success(&text)
                });

                if let Some(result) = correction {
                    tracing::warn!(
                        tool = ?last_tool_name,
                        "LLM claimed success, but the device state was not confirmed; \
                         correcting the final answer"
                    );
                    return Ok(format!(
                        "⚠️ Устройство НЕ подтвердило ожидаемое состояние.\n\
                         Последний статус инструмента: {result}\n\n\
                         Проверьте экран Flipper Zero. Ответ модели скорректирован, \
                         чтобы не выдавать желаемое за действительное."
                    ));
                }
                tracing::debug!("LLM returned final response");
                return Ok(text);
            }
        }
    }

    Err(FlipperError::Ollama(format!(
        "Tool loop exceeded max_iterations ({max_iterations})"
    )))
}

/// Ollama/GLM может вернуть ошибку разбора tool call, если модель
/// не передала обязательный аргумент. Это не сетевая ошибка: запрос
/// можно повторить, добавив модели подсказку.
fn is_malformed_tool_call(err: &FlipperError) -> bool {
    let msg = err.to_string().to_lowercase();
    let mentions_tool = msg.contains("tool call") || msg.contains("tool_call");
    let malformed = msg.contains("incomplete")
        || msg.contains("required argument")
        || msg.contains("missing")
        || msg.contains("invalid tool")
        || msg.contains("failed to parse");

    mentions_tool && malformed
}

/// Результат инструмента явно говорит, что устройство НЕ в ожидаемом состоянии.
fn is_negative_device_state(result: &str) -> bool {
    result.starts_with("STILL_RUNNING")
        || result.starts_with("NOT_CONFIRMED")
        || result.starts_with("UNKNOWN")
        || result.contains("device=RUNNING (loader locked)")
}

/// Грубая, но безопасная проверка: заявляет ли модель успешное завершение.
///
/// Срабатывает только вместе с `is_negative_device_state`, поэтому ложные
/// срабатывания не превращают честный ответ в предупреждение.
fn claims_success(text: &str) -> bool {
    let t = text.to_lowercase();

    // Не трогаем честные отрицательные ответы («не вышел», «still running»).
    if t.contains("не ")
        || t.contains("not ")
        || t.contains("n't")
        || t.contains("всё ещё")
        || t.contains("still ")
        || t.contains("didn't")
    {
        return false;
    }

    [
        "вышел",
        "вышл",
        "вышла",
        "закрыл",
        "закрыт",
        "закрыта",
        "останов",
        "заверш",
        "успешн",
        "готово",
        "выполнен",
        "exited",
        "closed",
        "stopped",
        "success",
        "done",
    ]
    .iter()
    .any(|needle| t.contains(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_device_states_are_detected() {
        assert!(is_negative_device_state("STILL_RUNNING: loader locked"));
        assert!(is_negative_device_state("NOT_CONFIRMED: accepted"));
        assert!(is_negative_device_state("UNKNOWN: query failed"));
        assert!(is_negative_device_state(
            "STATUS: device=RUNNING (loader locked); tracked=..."
        ));
        assert!(!is_negative_device_state("CONFIRMED: app closed via BACK"));
    }

    #[test]
    fn success_claims_are_detected() {
        assert!(claims_success("Я вышел из игры"));
        assert!(claims_success("The app is closed"));
        assert!(!claims_success("Игра всё ещё работает"));
        assert!(!claims_success("Приложение не вышло"));
        assert!(!claims_success("The app did not close"));
    }

    #[test]
    fn malformed_tool_call_is_detected() {
        let glm = FlipperError::Ollama(
            r#"{"error":"incomplete GLM tool call: required argument \"key\" is missing for tool \"app_button_press\""}"#
                .into(),
        );
        assert!(is_malformed_tool_call(&glm));
        assert!(!is_malformed_tool_call(&FlipperError::Ollama(
            "connection refused".into()
        )));
    }
}
