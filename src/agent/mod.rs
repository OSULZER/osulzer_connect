//! Access for agents: access keys with rights and the log of what they did.

pub mod audit;
pub mod grant;
pub mod secrets;
pub mod ops;
pub mod cli;
pub mod mcp;
pub mod uimode;

use std::path::Path;

/// Ready-to-paste setup for an access key: Claude Code, Claude Desktop (JSON), a terminal.
/// `exe` is this program: it serves MCP (`mcp`) and runs commands (`ftp`).
pub fn mcp_snippets(exe: &Path, secret: &str) -> [String; 3] {
    let code = format!("claude mcp add osulzer-connect --env OSULZER_CONNECT_KEY={secret} -- \"{}\" mcp", exe.display()); // i18n-ok
    let desktop = serde_json::to_string_pretty(&serde_json::json!({
        "mcpServers": { "osulzer-connect": { "command": exe.display().to_string(), "args": ["mcp"], "env": { "OSULZER_CONNECT_KEY": secret } } }
    }))
    .unwrap_or_default();
    let term = if cfg!(windows) {
        format!("$env:OSULZER_CONNECT_KEY=\"{secret}\"\n& \"{}\" ftp servers", exe.display()) // i18n-ok
    } else {
        format!("export OSULZER_CONNECT_KEY=\"{secret}\"\n\"{}\" ftp servers", exe.display()) // i18n-ok
    };
    [code, desktop, term]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippets_quote_paths_and_give_valid_json() {
        let exe = Path::new(r"C:\Program Files\OSULZER\Connect\osulzer-connect.exe");
        let [code, desktop, term] = mcp_snippets(exe, "oconn_abc");
        assert_eq!(code, r#"claude mcp add osulzer-connect --env OSULZER_CONNECT_KEY=oconn_abc -- "C:\Program Files\OSULZER\Connect\osulzer-connect.exe" mcp"#);
        let v: serde_json::Value = serde_json::from_str(&desktop).unwrap();
        assert_eq!(v["mcpServers"]["osulzer-connect"]["command"], exe.display().to_string());
        assert_eq!(v["mcpServers"]["osulzer-connect"]["args"][0], "mcp");
        assert_eq!(v["mcpServers"]["osulzer-connect"]["env"]["OSULZER_CONNECT_KEY"], "oconn_abc");
        assert!(term.contains("oconn_abc") && term.contains(r#""C:\Program Files\OSULZER\Connect\osulzer-connect.exe" ftp servers"#), "{term}");
    }
}
