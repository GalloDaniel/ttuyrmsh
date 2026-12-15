//! AI help: the core's (`ttuyrmsh_core::ai`), and the talkback's MCP
//! config, which names this program.

use anyhow::Result;
use std::path::{Path, PathBuf};

pub use ttuyrmsh_core::ai::*;

/// The config that gives Claude Code this program's MCP server.
pub fn mcp_config(dir: &Path) -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let path = dir.join("talkback-mcp.json");
    let v = serde_json::json!({ "mcpServers": { "ttuyrmsh": { "command": exe, "args": ["mcp"] } } });
    std::fs::write(&path, serde_json::to_vec_pretty(&v)?)?;
    Ok(path)
}
