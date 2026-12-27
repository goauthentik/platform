//! How to add `ak mcp` to common MCP clients.

use base64::Engine as _;

const NAME: &str = "authentik";
/// The server as most clients' JSON config takes it, key order as their docs show it.
const SERVER: &str = r#"{"command":"ak","args":["mcp"]}"#;

/// Part of an instruction step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inline {
    Text(String),
    Code(String),
    Strong(String),
    /// A block to copy, ending the step.
    Snippet(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Client {
    pub name: &'static str,
    /// Link that installs the server in the client directly.
    pub install: Option<String>,
    pub docs: &'static str,
    pub steps: Vec<Vec<Inline>>,
}

fn text(s: &str) -> Inline {
    Inline::Text(s.to_owned())
}

fn code(s: &str) -> Inline {
    Inline::Code(s.to_owned())
}

fn strong(s: &str) -> Inline {
    Inline::Strong(s.to_owned())
}

fn snippet(s: impl Into<String>) -> Inline {
    Inline::Snippet(s.into())
}

/// `{ "<key>": { "authentik": <server> } }`, pretty-printed.
fn servers(key: &str, server: &str) -> String {
    format!("{{\n  \"{key}\": {{\n    \"{NAME}\": {{\n{server}\n    }}\n  }}\n}}")
}

const SERVER_FIELDS: &str =
    "      \"command\": \"ak\",\n      \"args\": [\n        \"mcp\"\n      ]";

/// `encodeURIComponent`.
fn encode_component(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

pub fn clients() -> Vec<Client> {
    let mcp_servers = servers("mcpServers", SERVER_FIELDS);
    vec![
        Client {
            name: "Claude Code",
            install: None,
            docs: "https://docs.claude.com/en/docs/claude-code/mcp",
            steps: vec![
                vec![
                    text("Run in your terminal:"),
                    snippet(format!("claude mcp add {NAME} -- ak mcp")),
                ],
                vec![
                    text("Check the connection with "),
                    code("/mcp"),
                    text(" inside Claude Code."),
                ],
            ],
        },
        Client {
            name: "Claude Desktop",
            install: None,
            docs: "https://modelcontextprotocol.io/quickstart/user",
            steps: vec![
                vec![
                    text("Open "),
                    strong("Settings → Developer → Edit Config"),
                    text(" to open "),
                    code("claude_desktop_config.json"),
                    text("."),
                ],
                vec![text("Add the server:"), snippet(mcp_servers.clone())],
                vec![text("Restart Claude Desktop.")],
            ],
        },
        Client {
            name: "Codex CLI",
            install: None,
            docs: "https://developers.openai.com/codex/mcp",
            steps: vec![
                vec![
                    text("Run in your terminal:"),
                    snippet(format!("codex mcp add {NAME} -- ak mcp")),
                ],
                vec![
                    text("Or edit "),
                    code("~/.codex/config.toml"),
                    text(":"),
                    snippet(format!(
                        "[mcp_servers.{NAME}]\ncommand = \"ak\"\nargs = [\"mcp\"]"
                    )),
                ],
            ],
        },
        Client {
            name: "Cursor",
            install: Some(format!(
                "cursor://anysphere.cursor-deeplink/mcp/install?name={NAME}&config={}",
                base64::engine::general_purpose::STANDARD.encode(SERVER)
            )),
            docs: "https://docs.cursor.com/context/mcp",
            steps: vec![
                vec![
                    text("Or manually: open "),
                    strong("Cursor Settings → MCP"),
                    text(" and select "),
                    strong("New MCP Server"),
                    text("."),
                ],
                vec![text("Add the server:"), snippet(mcp_servers.clone())],
            ],
        },
        Client {
            name: "VS Code",
            install: Some(format!(
                "vscode:mcp/install?{}",
                encode_component(r#"{"name":"authentik","command":"ak","args":["mcp"]}"#)
            )),
            docs: "https://code.visualstudio.com/docs/copilot/chat/mcp-servers",
            steps: vec![
                vec![
                    text("Or manually: open the command palette and run "),
                    strong("MCP: Add Server"),
                    text("."),
                ],
                vec![
                    text("Select "),
                    strong("Command (stdio)"),
                    text(" and enter"),
                    snippet("ak mcp"),
                ],
                vec![text("Enter the name "), strong(NAME), text(".")],
                vec![
                    text("Or add it to "),
                    code(".vscode/mcp.json"),
                    text(":"),
                    snippet(servers(
                        "servers",
                        &format!("      \"type\": \"stdio\",\n{SERVER_FIELDS}"),
                    )),
                ],
            ],
        },
        Client {
            name: "Gemini CLI",
            install: None,
            docs: "https://github.com/google-gemini/gemini-cli/blob/main/docs/tools/mcp-server.md",
            steps: vec![
                vec![
                    text("Edit "),
                    code("~/.gemini/settings.json"),
                    text(":"),
                    snippet(mcp_servers),
                ],
                vec![text("Restart Gemini CLI.")],
            ],
        },
        Client {
            name: "Zed",
            install: None,
            docs: "https://zed.dev/docs/ai/mcp",
            steps: vec![
                vec![
                    text("Open Zed settings ("),
                    strong(if cfg!(target_os = "macos") {
                        "⌘ + ,"
                    } else {
                        "Ctrl + ,"
                    }),
                    text(")."),
                ],
                vec![
                    text("Add the server:"),
                    snippet(servers("context_servers", SERVER_FIELDS)),
                ],
            ],
        },
        Client {
            name: "OpenCode",
            install: None,
            docs: "https://opencode.ai/docs/mcp-servers",
            steps: vec![
                vec![
                    text("Edit "),
                    code("~/.config/opencode/opencode.json"),
                    text(":"),
                    snippet(format!(
                            "{{\n  \"$schema\": \"https://opencode.ai/config.json\",\n  \"mcp\": \
                             {{\n    \"{NAME}\": {{\n      \"type\": \"local\",\n      \
                             \"command\": [\n        \"ak\",\n        \"mcp\"\n      ]\n    }}\n  \
                             }}\n}}"
                        )),
                ],
                vec![text("Restart OpenCode.")],
            ],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_snippets_parse() {
        for c in clients() {
            for inline in c.steps.iter().flatten() {
                if let Inline::Snippet(s) = inline
                    && s.starts_with('{')
                {
                    serde_json::from_str::<serde_json::Value>(s).unwrap();
                }
            }
        }
    }

    #[test]
    fn install_links() {
        let clients = clients();
        let vscode = clients.iter().find(|c| c.name == "VS Code").unwrap();
        assert_eq!(
            vscode.install.as_deref(),
            Some(
                "vscode:mcp/install?%7B%22name%22%3A%22authentik%22%2C%22command%22%3A%22ak%22%2C%\
                 22args%22%3A%5B%22mcp%22%5D%7D"
            )
        );
        let cursor = clients.iter().find(|c| c.name == "Cursor").unwrap();
        assert!(cursor.install.as_deref().unwrap().ends_with(
            &base64::engine::general_purpose::STANDARD.encode(r#"{"command":"ak","args":["mcp"]}"#)
        ));
    }
}
