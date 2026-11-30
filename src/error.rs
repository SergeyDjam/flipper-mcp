use thiserror::Error;

#[derive(Error, Debug)]
pub enum FlipperError {
    #[error("BLE error: {0}")]
    Ble(String),

    #[error("Device not found: {0}")]
    DeviceNotFound(String),

    #[error("Pairing failed: {0}")]
    PairingFailed(String),

    #[error("RPC error: {0}")]
    Rpc(String),

    #[error("Encoding error: {0}")]
    Encoding(String),

    #[error("Decoding error: {0}")]
    Decoding(String),

    #[error("Chunking error: {0}")]
    Chunking(String),

    #[error("Command timeout: command_id={0}")]
    Timeout(u32),

    #[error("Command error: status={0}")]
    CommandError(String),

    #[error("MCP error: {0}")]
    Mcp(String),

    #[error("Ollama error: {0}")]
    Ollama(String),

    #[error("Configuration error: {0}")]
    Config(String),
}

pub type Result<T> = std::result::Result<T, FlipperError>;
