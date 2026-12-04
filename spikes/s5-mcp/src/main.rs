//! Manual-check server: `./run.sh` starts this on 127.0.0.1:8787 and prints a PAT
//! plus client config snippets. Ctrl-C to stop.

use s5_mcp::*;

#[tokio::main]
async fn main() {
    let addr = std::env::var("S5_ADDR").unwrap_or_else(|_| "127.0.0.1:8787".into());
    let origin = format!("http://{addr}");
    let state = AppState {
        tokens: TokenStore::default(),
        resource: format!("{origin}/mcp"),
        origin: origin.clone(),
    };
    let editor = state.tokens.mint("editor", &[SCOPE_READ, SCOPE_WRITE]);
    let reader = state.tokens.mint("reader", &[SCOPE_READ]);
    let url = format!("{origin}/mcp");

    println!("wordrust S5 MCP server on {url}\n");
    println!("Editor PAT (content:read content:write): {editor}");
    println!("Reader PAT (content:read):               {reader}\n");
    println!(
        "== Claude Code ==\nclaude mcp add --transport http wordrust-s5 {url} --header \"Authorization: Bearer {editor}\"\n"
    );
    println!(
        "== Cursor (~/.cursor/mcp.json, merge into \"mcpServers\") ==\n{}\n",
        serde_json::to_string_pretty(&serde_json::json!({"mcpServers": {"wordrust-s5": {"url": url, "headers": {"Authorization": format!("Bearer {editor}")}}}})).unwrap()
    );
    println!(
        "== VS Code (.vscode/mcp.json in any folder) ==\n{}\n",
        serde_json::to_string_pretty(&serde_json::json!({"servers": {"wordrust-s5": {"type": "http", "url": url, "headers": {"Authorization": format!("Bearer {editor}")}}}})).unwrap()
    );
    println!(
        "Check in each client: tools list shows content.search and content.publish; call both."
    );
    println!("Then swap in the reader PAT: only content.search should be listed.\n");

    let listener = tokio::net::TcpListener::bind(&addr).await.expect("bind");
    axum::serve(
        listener,
        app(state, vec!["127.0.0.1".into(), "localhost".into()]),
    )
    .await
    .unwrap();
}
