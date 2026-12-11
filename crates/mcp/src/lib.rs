//! The MCP server that `stacktite mcp` runs over stdio for AI clients.
//!
//! Each tool is a thin call into `stacktite-ledger`, so AI answers match what the
//! app shows. This crate also owns the privacy policy (which accounts are
//! exposed, masking of account numbers) and the audit log of tool calls.
