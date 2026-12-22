//! The MCP tools RunBay offers: names, descriptions, input schemas, and whether a tool only
//! reads (read-only tools never need confirmation).

use serde_json::{Value, json};

/// One tool definition.
pub struct ToolDef {
    /// Tool name.
    pub name: &'static str,
    /// What the tool does, for the agent.
    pub description: &'static str,
    /// The tool never changes anything.
    pub read_only: bool,
    /// JSON schema of the arguments.
    pub schema: fn() -> Value,
}

fn object(mut properties: Value, required: &[&str]) -> Value {
    properties["profile_id"] = json!({"type":"string", "description":"Local profile ID. Omit to use the active profile at request time."});
    raw_object(properties, required)
}

fn raw_object(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required })
}

fn retention_schema() -> Value {
    json!({
        "type": "object",
        "description": "History retention: off, last (keep the last `count` runs), or forever.",
        "properties": {
            "mode": { "type": "string", "enum": ["off", "last", "forever"] },
            "count": { "type": "integer", "minimum": 1 }
        },
        "required": ["mode"]
    })
}

fn env_schema() -> Value {
    json!({
        "type": "object",
        "description": "Environment variables (name → value). Replaces the whole set.",
        "additionalProperties": { "type": "string" }
    })
}

/// The `stages` argument of pipeline tools.
fn stages_schema() -> Value {
    let step = json!({
        "id": { "type": "string", "description": "Unique slug in the pipeline; generated from the name when omitted." },
        "name": { "type": "string", "description": "Display name. Required with script; defaults to the action's name." },
        "action_id": { "type": "string", "description": "Existing Build, Run, Build + Run, or Custom action to run. Give either action_id or script." },
        "app_id": { "type": "string", "description": "App of action_id; defaults to the pipeline's app." },
        "script": { "type": "string", "description": "Inline PowerShell script that runs in the pipeline's app." },
        "continue_on_error": { "type": "boolean", "default": false, "description": "A failure of this step does not fail the pipeline." },
        "always": { "type": "boolean", "default": false, "description": "Run the step even after an earlier failure, but never after Stop." },
        "timeout_seconds": { "type": "integer", "minimum": 1, "description": "Terminate and fail the step after this time." },
        "working_directory": { "type": "string" },
        "env": env_schema()
    });
    let mut stage = step.clone();
    stage["parallel"] = json!({
        "type": "array", "minItems": 1, "maxItems": crate::data::pipeline::MAX_GROUP_STEPS,
        "description": "Steps that run at the same time. A stage with parallel accepts only fail_fast besides it.",
        "items": { "type": "object", "properties": step }
    });
    stage["fail_fast"] = json!({ "type": "boolean", "default": false, "description": "With parallel: stop the other steps of the group when one fails." });
    json!({
        "type": "array",
        "minItems": 1,
        "description": "Ordered stages. Each stage is one step, or {parallel: [steps], fail_fast}. At most 64 steps; groups and pipelines do not nest.",
        "items": { "type": "object", "properties": stage }
    })
}

fn profile_form(copy: bool) -> Value {
    let mut properties = json!({"name":{"type":"string"}, "description":{"type":["string","null"]}, "folder":{"type":"string","description":"Absolute data folder."}});
    if copy {
        properties["source_profile_id"] = json!({"type":"string"});
        let categories: serde_json::Map<String, Value> = [
            "settings", "apps", "actions", "scripts", "groups", "icons", "history",
        ]
        .into_iter()
        .map(|name| {
            (
                name.into(),
                json!({"type":"boolean","default":name != "history"}),
            )
        })
        .collect();
        properties["categories"] =
            json!({"type":"object","properties":categories,"additionalProperties":false});
        raw_object(properties, &["name", "folder", "source_profile_id"])
    } else {
        properties["mode"] = json!({"type":"string","enum":["new","existing"]});
        raw_object(properties, &["name", "folder", "mode"])
    }
}

/// All tools, in the order they are listed to agents.
pub const TOOLS: &[ToolDef] = &[
    ToolDef {
        name: "help",
        description: "Learn RunBay features and tool workflows before using unfamiliar tools. Omit topic for an overview; give a feature topic or exact tool name for arguments, defaults, constraints, results, and JSON examples. Read-only.",
        read_only: true,
        schema: || {
            raw_object(
                json!({"topic": {"type": "string", "description": "Feature topic or exact tool name; omit for the overview."}}),
                &[],
            )
        },
    },
    ToolDef {
        name: "list_profiles",
        description: "List local profile IDs, availability, and startup roles.",
        read_only: true,
        schema: || raw_object(json!({}), &[]),
    },
    ToolDef {
        name: "get_profile",
        description: "Read a local profile registration and its status.",
        read_only: true,
        schema: || object(json!({}), &["profile_id"]),
    },
    ToolDef {
        name: "add_profile",
        description: "Register a new or existing data folder without activating it.",
        read_only: false,
        schema: || profile_form(false),
    },
    ToolDef {
        name: "copy_profile",
        description: "Copy selected data from a local profile into a new destination without activating it.",
        read_only: false,
        schema: || profile_form(true),
    },
    ToolDef {
        name: "update_profile",
        description: "Edit a profile name, description, or folder association. Active folder changes use the switch flow.",
        read_only: false,
        schema: || {
            object(
                json!({"name":{"type":"string"},"description":{"type":["string","null"]},"folder":{"type":"string"},"stop_running":{"type":"boolean","default":false}}),
                &["profile_id"],
            )
        },
    },
    ToolDef {
        name: "activate_profile",
        description: "Open a registered profile. Use stop_running to request stopping the current profile's runs.",
        read_only: false,
        schema: || {
            object(
                json!({"stop_running":{"type":"boolean","default":false}}),
                &["profile_id"],
            )
        },
    },
    ToolDef {
        name: "reload_profile",
        description: "Reread profile data after external changes. Reloading an inactive profile leaves it inactive.",
        read_only: false,
        schema: || {
            object(
                json!({"stop_running":{"type":"boolean","default":false}}),
                &[],
            )
        },
    },
    ToolDef {
        name: "delete_profile",
        description: "Unregister an inactive profile. Optionally delete the whole folder, including Git metadata. Always requires GUI confirmation.",
        read_only: false,
        schema: || {
            object(
                json!({"delete_folder":{"type":"boolean","default":false}}),
                &["profile_id"],
            )
        },
    },
    ToolDef {
        name: "set_profile_startup",
        description: "Choose last-used startup or designate a default by profile_id.",
        read_only: false,
        schema: || {
            object(
                json!({"mode":{"type":"string","enum":["last","default"]}}),
                &["mode"],
            )
        },
    },
    ToolDef {
        name: "list_apps",
        description: "List the registered apps with id, name, description, group, order, last run status, and their actions.",
        read_only: true,
        schema: || object(json!({}), &[]),
    },
    ToolDef {
        name: "get_app",
        description: "Get one app with all settings, actions, and the contents of their scripts.",
        read_only: true,
        schema: || object(json!({ "app_id": { "type": "string" } }), &["app_id"]),
    },
    ToolDef {
        name: "list_runs",
        description: "Run history, newest first. Filter by app, action, status (running, success, failed, stopped, skipped), and source (ui, mcp).",
        read_only: true,
        schema: || {
            object(
                json!({
                    "app_id": { "type": "string" },
                    "action_id": { "type": "string" },
                    "status": { "type": "string", "enum": ["running", "success", "failed", "stopped", "skipped"] },
                    "source": { "type": "string", "enum": ["ui", "mcp"] },
                    "limit": { "type": "integer", "minimum": 1, "default": 50 }
                }),
                &[],
            )
        },
    },
    ToolDef {
        name: "get_run",
        description: "Status, exit code, start/end, source, and log path of one run, with every step of a pipeline.",
        read_only: true,
        schema: || object(json!({ "run_id": { "type": "string" } }), &["run_id"]),
    },
    ToolDef {
        name: "read_output",
        description: "Output lines of a run (live while running). Give `tail` for the last lines, or `offset` + `limit` for a range. Without both, the last 200 lines are returned.",
        read_only: true,
        schema: || {
            object(
                json!({
                    "run_id": { "type": "string" },
                    "tail": { "type": "integer", "minimum": 1 },
                    "offset": { "type": "integer", "minimum": 0 },
                    "limit": { "type": "integer", "minimum": 1 },
                    "step": { "type": "string", "description": "Step id of a pipeline run. Returns only the lines of that step; offset and total count within it." }
                }),
                &["run_id"],
            )
        },
    },
    ToolDef {
        name: "get_settings",
        description: "RunBay settings.",
        read_only: true,
        schema: || object(json!({}), &[]),
    },
    ToolDef {
        name: "run_action",
        description: "Start an action of an app. With wait=false (default) the run id is returned at once. With wait=true the call waits up to timeout_seconds (default 600) and returns status, exit code, duration, and the last `tail` lines (default 200); a run that outlives the timeout keeps running. When the app is already running and the action's rule is 'ask', pass if_running ('restart' or 'parallel'); without it the call fails and lists the active runs.",
        read_only: false,
        schema: || {
            object(
                json!({
                    "app_id": { "type": "string" },
                    "action_id": { "type": "string" },
                    "wait": { "type": "boolean", "default": false },
                    "timeout_seconds": { "type": "integer", "minimum": 1, "default": 600 },
                    "tail": { "type": "integer", "minimum": 0, "default": 200 },
                    "if_running": { "type": "string", "enum": ["restart", "parallel"] }
                }),
                &["app_id", "action_id"],
            )
        },
    },
    ToolDef {
        name: "run_once",
        description: "Create a hidden single-use action and run its PowerShell script immediately. The action and script are removed after completion; output and the named run remain in Action History. wait, timeout_seconds, tail, and if_running behave like run_action.",
        read_only: false,
        schema: || {
            object(
                json!({
                    "app_id": { "type": "string" },
                    "name": { "type": "string" },
                    "script": { "type": "string" },
                    "working_directory": { "type": ["string", "null"] },
                    "env": env_schema(),
                    "wait": { "type": "boolean", "default": false },
                    "timeout_seconds": { "type": "integer", "minimum": 1, "default": 600 },
                    "tail": { "type": "integer", "minimum": 0, "default": 200 },
                    "if_running": { "type": "string", "enum": ["restart", "parallel"] }
                }),
                &["app_id", "name", "script"],
            )
        },
    },
    ToolDef {
        name: "run_pipeline",
        description: "Run several steps as one pipeline: saved actions (also of other apps) mixed with inline PowerShell scripts, one after another or in parallel groups. It stops at the first failing step unless the step has continue_on_error; steps with always still run. The result has one run id, combined output, and the status of every step. The pipeline is removed after its run; its record stays in Action History. wait, timeout_seconds, tail, and if_running behave like run_action, and if_running applies to every app involved. See help topic pipelines.",
        read_only: false,
        schema: || {
            object(
                json!({
                    "app_id": { "type": "string", "description": "App that owns the run and its history." },
                    "name": { "type": "string" },
                    "stages": stages_schema(),
                    "env": env_schema(),
                    "wait": { "type": "boolean", "default": false },
                    "timeout_seconds": { "type": "integer", "minimum": 1, "default": 600, "description": "How long wait=true waits; it does not stop the pipeline." },
                    "tail": { "type": "integer", "minimum": 0, "default": 200 },
                    "if_running": { "type": "string", "enum": ["restart", "parallel"] }
                }),
                &["app_id", "name", "stages"],
            )
        },
    },
    ToolDef {
        name: "wait_run",
        description: "Wait for a started run to finish, up to timeout_seconds (default 600). Returns the same result as run_action with wait=true.",
        // Waiting changes nothing, so it is never confirmed.
        read_only: true,
        schema: || {
            object(
                json!({
                    "run_id": { "type": "string" },
                    "timeout_seconds": { "type": "integer", "minimum": 1, "default": 600 },
                    "tail": { "type": "integer", "minimum": 0, "default": 200 }
                }),
                &["run_id"],
            )
        },
    },
    ToolDef {
        name: "stop_run",
        description: "Stop a run and its whole process tree.",
        read_only: false,
        schema: || object(json!({ "run_id": { "type": "string" } }), &["run_id"]),
    },
    ToolDef {
        name: "create_app",
        description: "Add an app. It gets Build, Run, and Build + Run actions without scripts; set them with set_action.",
        read_only: false,
        schema: || {
            object(
                json!({
                    "description": { "type": ["string", "null"], "description": "Multiline plain text. Omit to preserve the current description; blank or null clears it." },
                    "name": { "type": "string" },
                    "group": { "type": "string", "description": "Group id; empty for the default group." },
                    "working_directory": { "type": "string" },
                    "shell": { "type": "string", "enum": ["auto", "pwsh", "powershell"] },
                    "env": env_schema()
                }),
                &["name"],
            )
        },
    },
    ToolDef {
        name: "update_app",
        description: "Change app fields: name, description, group, order, working directory, shell, or environment.",
        read_only: false,
        schema: || {
            object(
                json!({
                    "app_id": { "type": "string" },
                    "description": { "type": ["string", "null"], "description": "Multiline plain text. Omit to preserve the current description; blank or null clears it." },
                    "name": { "type": "string" },
                    "group": { "type": "string" },
                    "order": { "type": "integer" },
                    "working_directory": { "type": "string" },
                    "shell": { "type": "string", "enum": ["auto", "pwsh", "powershell"] },
                    "env": env_schema()
                }),
                &["app_id"],
            )
        },
    },
    ToolDef {
        name: "delete_app",
        description: "Remove an app and its whole history. Always confirmed by the user in RunBay.",
        read_only: false,
        schema: || object(json!({ "app_id": { "type": "string" } }), &["app_id"]),
    },
    ToolDef {
        name: "set_app_icon",
        description: "Copy an image file (png, ico, or svg) as the app icon.",
        read_only: false,
        schema: || {
            object(
                json!({ "app_id": { "type": "string" }, "path": { "type": "string" } }),
                &["app_id", "path"],
            )
        },
    },
    ToolDef {
        name: "set_action_icon",
        description: "Copy an image file (png, ico, or svg) as the custom icon of an action, for example an editor logo from the user's machine. It replaces the action's Material Symbol and keeps its own colors. An empty or missing path removes the image.",
        read_only: false,
        schema: || {
            object(
                json!({ "app_id": { "type": "string" }, "action_id": { "type": "string" }, "path": { "type": "string" } }),
                &["app_id", "action_id"],
            )
        },
    },
    ToolDef {
        name: "set_action",
        description: "Create or update a runnable action, folder, or separator. Use type=folder with path and optional new_path, or type=separator with path and index. Descriptions apply to executable entries. For actions, kind restores a missing standard role; existing kinds cannot change. An empty PowerShell script removes it. working_directory and env override the app. kind=pipeline with stages saves a pipeline; stages replaces the whole list, including inline scripts.",
        read_only: false,
        schema: || {
            object(
                json!({
                    "app_id": { "type": "string" },
                    "action_id": { "type": "string" },
                    "type": { "type": "string", "enum": ["action", "folder", "separator"], "default": "action" },
                    "path": { "type": "string", "default": "/" },
                    "new_path": { "type": "string", "description": "New full path for a folder rename or move." },
                    "index": { "type": "integer", "description": "Unique index among siblings. New entries append when omitted." },
                    "visible": { "type": "boolean", "description": "Show an action or folder subtree on the card. Hidden actions remain runnable." },
                    "kind": { "type": "string", "enum": ["build", "run", "buildRun", "custom", "pipeline"] },
                    "stages": stages_schema(),
                    "description": { "type": ["string", "null"], "description": "Multiline plain text. Omit to preserve the current description; blank or null clears it." },
                    "name": { "type": "string" },
                    "icon": { "type": ["string", "null"], "description": "Action Material Symbol; null restores the default.", "enum": [null, "", "build", "play_arrow", "rocket_launch", "terminal", "refresh", "folder", "folder_open", "description", "settings", "desktop_windows", "bubble_chart", "code", "integration_instructions", "code_blocks", "data_object", "account_tree"] },
                    "script": { "type": "string" },
                    "working_directory": { "type": ["string", "null"] },
                    "env": env_schema(),
                    "when_running": { "type": "string", "enum": ["ask", "reject", "restart", "parallel"] },
                    "child_processes": { "type": "string", "enum": ["wait", "terminate", "keep"], "default": "wait" },
                    "persistent": { "type": "boolean", "default": false, "description": "Custom actions only. Use the steady Run indicator." },
                    "retention": retention_schema()
                }),
                &["app_id"],
            )
        },
    },
    ToolDef {
        name: "delete_action",
        description: "Remove one action, a folder and its contents, or a separator. Active actions and dependencies of active Build + Run must stop first.",
        read_only: false,
        schema: || {
            object(
                json!({ "app_id": { "type": "string" }, "action_id": { "type": "string" },
                    "folder_path": { "type": "string" }, "separator_path": { "type": "string" },
                    "index": { "type": "integer", "description": "Required with separator_path." }
                }),
                &["app_id"],
            )
        },
    },
    ToolDef {
        name: "update_settings",
        description: "Change RunBay settings. MCP access can only be changed in RunBay itself. A renderer change is saved and applies after the user restarts RunBay.",
        read_only: false,
        schema: || {
            object(
                json!({
                    "theme": { "type": "string", "enum": ["system", "light", "dark"] },
                    "console_theme": { "type": "string", "enum": ["follow", "light", "dark"] },
                    "renderer": { "type": "string", "enum": ["hardware", "software"], "description": "How windows are drawn. Applies after RunBay restarts; this call never restarts it." },
                    "autostart": { "type": "boolean" },
                    "start_minimized": { "type": "boolean", "description": "Stay in the system tray when Windows or an agent starts RunBay." },
                    "icon_size": { "type": "string", "enum": ["small", "medium", "large"] },
                    "always_on_top_compact": { "type": "boolean" },
                    "always_on_top_icon": { "type": "boolean" },
                    "taskbar_full": { "type": "boolean" },
                    "taskbar_compact": { "type": "boolean" },
                    "output_line_limit": { "type": "integer", "minimum": 100 },
                    "single_use_history": { "type": "integer", "minimum": 1, "maximum": 1000 },
                    "default_when_running": { "type": "string", "enum": ["ask", "reject", "restart", "parallel"] },
                    "default_retention": { "type": "object", "properties": {
                        "build": retention_schema(), "run": retention_schema(),
                        "build_run": retention_schema(), "custom": retention_schema(),
                        "pipeline": retention_schema()
                    } },
                    "auto_update": { "type": "boolean" }
                }),
                &[],
            )
        },
    },
];

/// Finds a tool by name.
pub fn find(name: &str) -> Option<&'static ToolDef> {
    TOOLS.iter().find(|t| t.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_schema_is_an_object() {
        for tool in TOOLS {
            let schema = (tool.schema)();
            assert_eq!(schema["type"], "object", "{}", tool.name);
        }
        assert!(find("list_apps").unwrap().read_only);
        assert!(!find("run_action").unwrap().read_only);
    }
}
