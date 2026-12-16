//! AI help: the core's (`ttuyrmsh_core::ai`), and the talkback's MCP
//! config, which names this program.

use anyhow::Result;
use std::path::{Path, PathBuf};

pub use ttuyrmsh_core::ai::*;

/// The config that gives Claude Code this program's MCP server.
pub fn mcp_config(dir: &Path) -> Result<PathBuf> {
    ttuyrmsh_core::ai::mcp_config(dir, &std::env::current_exe()?, "talkback-mcp.json")
}
