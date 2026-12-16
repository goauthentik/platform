use std::io::IsTerminal as _;

use ak_platform::{
    client::sysd::Client,
    generated::sys_ctrl::TroubleshootInspectResponse,
    paths::SysdSocketID,
    tui::{TreeNode, value_to_tree_node},
};
use eyre::Result;

pub async fn check(json: bool) -> Result<()> {
    crate::check::run_checks(json).await
}

#[expect(clippy::print_stdout, reason = "CLI output")]
pub fn facts() -> Result<()> {
    let facts = ak_platform_facts::gather();
    if std::io::stdout().is_terminal() {
        let value = serde_json::to_value(&facts)?;
        for line in ak_platform::tui::render_map_as_tree(&value, "Facts:") {
            println!("{line}");
        }
    } else {
        println!("{}", serde_json::to_string(&facts)?);
    }
    Ok(())
}

/// Recursively renders `TroubleshootInspectResponse.children` as nested
/// subtrees
fn inspect_to_tree_node(r: &TroubleshootInspectResponse) -> TreeNode {
    let mut node = TreeNode::new(r.bucket.clone());
    let mut kv: Vec<_> = r.kv.iter().collect();
    kv.sort_by(|a, b| a.0.cmp(b.0));
    for (k, v) in kv {
        node.push_child(value_to_tree_node(k, &serde_json::Value::String(v.clone())));
    }
    for child in &r.children {
        node.push_child(inspect_to_tree_node(child));
    }
    node
}

#[expect(clippy::print_stdout, reason = "CLI output")]
pub async fn inspect() -> Result<()> {
    let inspect = ak_platform::client::elevate::as_admin(
        "An administrator must approve showing this device's troubleshooting details.",
        async |mut c| c.troubleshoot_inspect(()).await,
    )
    .await?;

    let mut root = inspect_to_tree_node(&inspect);

    match Client::new(SysdSocketID::Default).await {
        Ok(default_client) => match default_client.ping().capabilities(()).await {
            Ok(caps) => {
                let value = serde_json::to_value(caps.into_inner())?;
                root.push_child(value_to_tree_node("Capabilities", &value));
            }
            Err(e) => tracing::warn!("failed to fetch capabilities: {e:?}"),
        },
        Err(e) => tracing::warn!("failed to connect to default socket: {e:?}"),
    }

    for line in root.render() {
        println!("{line}");
    }
    Ok(())
}
