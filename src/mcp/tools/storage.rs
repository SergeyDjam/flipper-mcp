use mcpkit::prelude::*;

pub struct StorageTools;

#[mcp_server(name = "flipper-storage", version = "0.1.0")]
impl StorageTools {
    #[tool(description = "List files in a directory on Flipper Zero")]
    pub async fn storage_list(&self, path: String) -> ToolOutput {
        ToolOutput::text(format!("listing: {path}"))
    }

    #[tool(description = "Read a file from Flipper Zero")]
    pub async fn storage_read(&self, path: String) -> ToolOutput {
        ToolOutput::text(format!("read: {path}"))
    }

    #[tool(description = "Write a file to Flipper Zero")]
    pub async fn storage_write(&self, path: String, content: String) -> ToolOutput {
        ToolOutput::text(format!("wrote {} bytes to {path}", content.len()))
    }

    #[tool(description = "Delete a file or directory")]
    pub async fn storage_delete(&self, path: String) -> ToolOutput {
        ToolOutput::text(format!("deleted: {path}"))
    }

    #[tool(description = "Create a directory")]
    pub async fn storage_mkdir(&self, path: String) -> ToolOutput {
        ToolOutput::text(format!("created dir: {path}"))
    }
}
