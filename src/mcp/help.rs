//! Read-only feature guides and catalog-backed tool reference for agents.

use super::catalog;
use anyhow::{Result, bail};
use serde_json::{Value, json};

const TOPICS: &[(&str, &str, &[&str])] = &[
    (
        "apps",
        "Register apps with a working directory, then configure their PowerShell actions. Standard Build, Run, and Build + Run roles may be removed or restored. Build + Run requires both dependency scripts.",
        &[
            "list_apps",
            "get_app",
            "create_app",
            "update_app",
            "delete_app",
        ],
    ),
    (
        "actions",
        "Actions belong to an app and run PowerShell scripts. working_directory and env override the app. An empty script removes it. Standard roles are unique. Active actions and dependencies of active Build + Run must stop before deletion.",
        &["get_app", "set_action", "set_action_icon", "delete_action"],
    ),
    (
        "groups",
        "Organize actions with set_action and get_app. Folder paths are case-sensitive, start with /, and contain 1–64 characters per segment. Segments cannot start or end with spaces, be . or .., or contain a backslash or control characters. The parent and the sibling index determine the position; an index must be unique among siblings. Rename a folder with path and new_path to move descendants together. Delete a folder with folder_path, or a separator with separator_path and index. Folders and separators cannot run. Hidden actions remain runnable by id. Setting a folder's visibility changes the entire subtree.",
        &["get_app", "set_action", "delete_action"],
    ),
    (
        "running",
        "Use run_action for an existing action. wait defaults to false; true waits up to timeout_seconds (600 by default). Timeout leaves the run active. For whenRunning=ask, supply if_running=restart or parallel when the app is active; reject always refuses. Stop ends the entire process tree. After a GUI restart, retry calls that report RunBay restarted; retry the call.",
        &["run_action", "wait_run", "stop_run"],
    ),
    (
        "output",
        "Read live or completed output with read_output. Without a range, the last 200 lines are returned. Use tail, or offset with limit. With a progress token, waiting calls also emit new output lines as progress notifications.",
        &["read_output", "wait_run", "get_run"],
    ),
    (
        "history",
        "Use list_runs to find runs by app, action, status, or source, newest first. get_run returns status, timings, exit code, and log location. Retention is per action: off, last N, or forever; off keeps only session output.",
        &["list_runs", "get_run", "read_output"],
    ),
    (
        "settings",
        "Read settings before changing them. update_settings changes supplied fields only. MCP access can only be changed in the GUI. Other settings include theme, console theme, startup, output limits, and action defaults.",
        &["get_settings", "update_settings"],
    ),
    (
        "agents",
        "Settings > Agents offers Connect for Claude Code, Claude Desktop, and Codex. CLI registration is preferred where available; direct file edits make a backup and require restarting the client. Copy MCP setup remains available. Off rejects all tool calls; Ask first permits reads and asks before mutations; Unrestricted skips mutation confirmation. delete_app is always confirmed. Allow all lasts only until the session disconnects. Stream bridges reconnect across RunBay updates; retry interrupted calls.",
        &["help", "list_apps"],
    ),
];

fn example(name: &str) -> Value {
    let args = match name {
        "help" => json!({"topic":"running"}),
        "get_app" | "delete_app" => json!({"app_id":"my-app"}),
        "run_action" => json!({"app_id":"my-app","action_id":"build","wait":true}),
        "get_run" | "stop_run" => json!({"run_id":"20261027-101530-build-a3f1"}),
        "wait_run" => json!({"run_id":"20261027-101530-build-a3f1","timeout_seconds":60}),
        "read_output" => json!({"run_id":"20261027-101530-build-a3f1","tail":50}),
        "list_runs" => json!({"app_id":"my-app","limit":20}),
        "create_app" => json!({"name":"My App","working_directory":"C:\\src\\my-app"}),
        "update_app" => json!({"app_id":"my-app","name":"My App"}),
        "set_action" => {
            json!({"app_id":"my-app","action_id":"check","name":"Check","script":"Write-Output 'Checking'"})
        }
        "delete_action" => json!({"app_id":"my-app","action_id":"check"}),
        "set_app_icon" => json!({"app_id":"my-app","path":"C:\\assets\\icon.png"}),
        "set_action_icon" => {
            json!({"app_id":"my-app","action_id":"check","path":"C:\\assets\\icon.png"})
        }
        "update_settings" => json!({"theme":"dark"}),
        _ => json!({}),
    };
    json!({"name":name,"arguments":args})
}

fn result_shape(name: &str) -> &'static str {
    match name {
        "help" => "Overview, feature guide, or tool reference with examples.",
        "list_apps" => "{apps: [{id, name, group, order, last_status, actions}]}",
        "get_app" => "Full app definition and scripts keyed by action id.",
        "list_runs" => "{runs: [run summaries]}, newest first.",
        "get_run" => {
            "Run summary: run_id, app_id, action_id, status, exit_code, start, end, source, agent, log."
        }
        "read_output" => "Output lines and paging information.",
        "run_action" | "wait_run" => {
            "Run id and status; a waited result includes exit_code, duration, tail, and timeout state."
        }
        "stop_run" => "The run id and stopped status.",
        "get_settings" | "update_settings" => {
            "Settings after reading or applying the supplied fields."
        }
        "create_app" | "update_app" => "App definition after the change.",
        "set_action" => "Action definition after the change.",
        _ => "Confirmation of the completed change, or isError=true with an explanatory message.",
    }
}

/// Returns the overview or reference without reading or modifying user data.
pub(crate) fn get(topic: Option<&str>) -> Result<Value> {
    let names: Vec<_> = catalog::TOOLS.iter().map(|t| t.name).collect();
    let topics: Vec<_> = TOPICS.iter().map(|t| t.0).collect();
    let Some(topic) = topic.filter(|s| !s.trim().is_empty()) else {
        let mut run_check = example("run_action");
        run_check["arguments"]["action_id"] =
            example("set_action")["arguments"]["action_id"].clone();
        return Ok(
            json!({"overview":"RunBay manages apps and PowerShell actions, captures output and history, and keeps agent activity visible in the GUI.",
            "topics":topics,"tools":names,"workflows":[
                [example("list_apps"),example("get_app"),example("run_action"),example("read_output")],
                [example("create_app"),example("set_action"),run_check]
            ],"access":"Read-only tools need no confirmation in Ask first. Off refuses all tool calls. Mutations may require user approval; a denial is reported as a tool error."}),
        );
    };
    if let Some(tool) = catalog::find(topic) {
        return Ok(
            json!({"tool":tool.name,"purpose":tool.description,"read_only":tool.read_only,
            "arguments":(tool.schema)(),"result":result_shape(tool.name),"examples":[example(tool.name)],
            "errors":"Errors are returned with isError=true. Read the message before retrying; denied requests require user consent. Off refuses all calls. Never assume a timeout stopped a run."}),
        );
    }
    if let Some((name, guide, tools)) = TOPICS.iter().find(|t| t.0 == topic) {
        let examples = if *name == "groups" {
            vec![
                example("get_app"),
                json!({"name":"set_action","arguments":{"app_id":"my-app","type":"folder","path":"/Checks","index":80}}),
                json!({"name":"set_action","arguments":{"app_id":"my-app","action_id":"check","name":"Check","path":"/Checks","script":"Write-Output 'Checking'"}}),
                json!({"name":"set_action","arguments":{"app_id":"my-app","type":"folder","path":"/Checks","new_path":"/Tests"}}),
            ]
        } else {
            tools.iter().map(|n| example(n)).collect()
        };
        return Ok(json!({"topic":name,"guide":guide,"tools":tools,"examples":examples}));
    }
    bail!(
        "unknown help topic \"{topic}\"; valid topics: {}; tool names: {}",
        topics.join(", "),
        names.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_and_examples_cover_catalog() {
        for tool in catalog::TOOLS {
            let help = get(Some(tool.name)).unwrap();
            assert_eq!(help["arguments"], (tool.schema)());
            let args = &help["examples"][0]["arguments"];
            for required in (tool.schema)()["required"].as_array().unwrap() {
                assert!(
                    args.get(required.as_str().unwrap()).is_some(),
                    "{}: {required}",
                    tool.name
                );
            }
            for (name, value) in args.as_object().unwrap() {
                let schema = (tool.schema)();
                let prop = &schema["properties"][name];
                assert!(!prop.is_null(), "{}: {name}", tool.name);
                if let Some(values) = prop["enum"].as_array() {
                    assert!(values.contains(value));
                }
            }
        }
        for (topic, _, _) in TOPICS {
            assert!(get(Some(topic)).is_ok());
        }
        let overview = get(None).unwrap();
        assert_eq!(
            overview["workflows"][1][1]["arguments"]["action_id"],
            overview["workflows"][1][2]["arguments"]["action_id"]
        );
        assert!(
            get(None).unwrap()["tools"]
                .as_array()
                .unwrap()
                .contains(&json!("help"))
        );
        assert!(
            get(Some("missing"))
                .unwrap_err()
                .to_string()
                .contains("valid topics")
        );
    }
}
