//! GUI-owned discovery cache; the bridge reads it without loading the tool catalog.

use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;

use super::catalog;

/// Instructions shared by live initialization and cached discovery.
pub const INSTRUCTIONS: &str = "RunBay builds and runs apps through PowerShell actions. Call help to learn features, tool arguments, and workflows before using unfamiliar tools. Use list_profiles to discover local profiles. Omit profile_id to use the active profile. Start with list_apps, run_action (wait=true to wait), and read_output. Use run_pipeline to run several steps in one call. Every change is shown in RunBay. After a restart, retry calls that report 'RunBay restarted; retry the call'.";

/// Current discovery payload, generated only by the GUI.
pub fn build() -> Value {
    json!({
        "serverInfo": {"name": "RunBay", "version": crate::VERSION},
        "instructions": INSTRUCTIONS,
        "capabilities": {"tools": {"listChanged": true}},
        "tools": catalog::TOOLS.iter().map(|t| json!({
            "name": t.name, "description": t.description, "inputSchema": (t.schema)(),
            "annotations": {"readOnlyHint": t.read_only}
        })).collect::<Vec<_>>()
    })
}

/// Refreshes discovery atomically only when its contents have changed.
pub fn refresh(root: &Path) -> Result<()> {
    let path = root.join("meta/mcp-cache.json");
    let value = build();
    if crate::data::atomic::read_json::<Value>(&path).ok().as_ref() != Some(&value) {
        crate::data::atomic::write_json(&path, &value)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_contains_every_tool() {
        let dir = tempfile::tempdir().unwrap();
        refresh(dir.path()).unwrap();
        let path = dir.path().join("meta/mcp-cache.json");
        let cached: Value = crate::data::atomic::read_json(&path).unwrap();
        assert_eq!(cached, build());
        assert_eq!(
            cached["tools"].as_array().unwrap().len(),
            catalog::TOOLS.len()
        );
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        refresh(dir.path()).unwrap();
        assert_eq!(
            modified,
            std::fs::metadata(path).unwrap().modified().unwrap()
        );
    }
}
