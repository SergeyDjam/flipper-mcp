use flipper_zero_mcp::ollama::tool_calling::{parse_llm_response, ToolCallStep};
use ollama_rs::generation::chat::{ChatMessage, MessageRole};
use ollama_rs::generation::tools::{ToolCall, ToolCallFunction};

#[test]
fn parse_final_text_response() {
    let msg = ChatMessage {
        role: MessageRole::Assistant,
        content: "Hello, I am fine.".into(),
        tool_calls: vec![],
        images: None,
        thinking: None,
    };
    match parse_llm_response(&msg) {
        ToolCallStep::Final(text) => assert_eq!(text, "Hello, I am fine."),
        _ => panic!("Expected Final"),
    }
}

#[test]
fn parse_tool_call_response() {
    let msg = ChatMessage {
        role: MessageRole::Assistant,
        content: String::new(),
        tool_calls: vec![ToolCall {
            function: ToolCallFunction {
                name: "ping".into(),
                arguments: serde_json::json!({}),
            },
        }],
        images: None,
        thinking: None,
    };
    match parse_llm_response(&msg) {
        ToolCallStep::CallTool { name, .. } => assert_eq!(name, "ping"),
        _ => panic!("Expected CallTool"),
    }
}

#[test]
fn parse_empty_content_returns_empty_string() {
    let msg = ChatMessage {
        role: MessageRole::Assistant,
        content: String::new(),
        tool_calls: vec![],
        images: None,
        thinking: None,
    };
    match parse_llm_response(&msg) {
        ToolCallStep::Final(text) => assert!(text.is_empty()),
        _ => panic!("Expected Final"),
    }
}

#[test]
fn parse_thinking_as_final_text_when_content_empty() {
    let msg = ChatMessage {
        role: MessageRole::Assistant,
        content: String::new(),
        tool_calls: vec![],
        images: None,
        thinking: Some("Игра запущена, затем закрыта.".into()),
    };
    match parse_llm_response(&msg) {
        ToolCallStep::Final(text) => {
            assert_eq!(text, "Игра запущена, затем закрыта.")
        }
        _ => panic!("Expected Final"),
    }
}
