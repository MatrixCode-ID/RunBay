//! Read-only feature guides and catalog-backed tool reference for agents.

use super::catalog;
use anyhow::{Result, bail};
use serde_json::{Value, json};

const TOPICS: &[(&str, &str, &[&str])] = &[
    (
        "profiles",
        "Profile IDs are machine-local. App, action, history, output, run, and settings tools accept profile_id. Omission captures the active profile when the request is accepted. Read and edit inactive profiles, and explicitly activate them before starting actions. Activation and active reload require stop_running=true to stop existing runs. The access policy and agent grants are global. Profile removal always needs GUI approval.",
        &[
            "list_profiles",
            "get_profile",
            "add_profile",
            "copy_profile",
            "update_profile",
            "activate_profile",
            "reload_profile",
            "delete_profile",
            "set_profile_startup",
        ],
    ),
    (
        "apps",
        "Register apps with a working directory, then configure their PowerShell actions. Standard Build, Run, and Build + Run roles may be removed or restored. Build + Run requires both dependency scripts. create_app and update_app accept a multiline description. Omission preserves it on updates; blank text or null clears it. list_apps and get_app show configured descriptions.",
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
        "Actions belong to an app and run PowerShell scripts. working_directory and env override the app. An empty script removes it. Standard roles are unique. Active actions and dependencies of active Build + Run must stop before deletion. set_action accepts a multiline description for an executable action. Omission preserves it; blank text or null clears it. list_apps and get_app show configured descriptions.",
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
        "single-use",
        "Use run_once when an agent needs one immediate PowerShell run. Use set_action followed by run_action for reusable actions. run_once requires app_id, name, and script. working_directory and env override the app. wait defaults to false; timeout_seconds defaults to 600 and tail to 200. The default action conflict rule applies; use if_running for the Ask rule. In Ask first, the confirmation shows the script and covers creation and launch. The hidden action and script are deleted once the run ends. In the editor, turn off Delete after its run to keep it as a hidden custom action. Read the record by run_id with get_run or read_output. Each app keeps 50 single-use runs by default, independent of ordinary action retention; change this in Action defaults.",
        &["run_once", "get_run", "read_output", "list_runs"],
    ),
    (
        "pipelines",
        "Use run_pipeline to run several steps in one call instead of waiting for each run_action. stages is an ordered list. A stage is one step or a parallel group {parallel: [steps], fail_fast}. A step has either action_id (a saved action, with app_id for another app) or script with a name (temporary PowerShell in the pipeline's app). The pipeline stops at the first failing step and skips the rest: continue_on_error tolerates a failure, always runs a step even after a failure (cleanup), and fail_fast stops the rest of a group. timeout_seconds terminates one step. Steps share the folder in $env:RUNBAY_PIPELINE_DIR, which is deleted after the run, and read RUNBAY_STEP_ID, RUNBAY_STEP_INDEX, RUNBAY_STEP_COUNT, RUNBAY_PIPELINE_STATUS (success or failed so far), RUNBAY_PREVIOUS_STEP_STATUS, and RUNBAY_PREVIOUS_STEP_EXIT_CODE. Values in env override the target action's; a step's env overrides the pipeline's. The whenRunning rule and if_running apply to every app involved, and nothing starts when one refuses. A run has one status, exit code, and log; steps lists every step with its status (pending, running, success, failed, stopped, skipped). Read one step with read_output and its id in step. stop_run stops every step. Pipelines do not nest; the limits are 64 steps and 16 per group. To keep a pipeline as an action with a card button, use set_action with kind pipeline, a name, and the same stages and env, then start it with run_action. get_app returns the stages with their inline scripts in the form set_action accepts; stages replaces the whole list, so send every step you want to keep. Removing an action does not remove the pipelines that use it: their step fails to resolve until you change it.",
        &[
            "run_pipeline",
            "set_action",
            "run_action",
            "wait_run",
            "get_run",
            "read_output",
            "stop_run",
        ],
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
        "Read settings before changing them. update_settings changes supplied fields only. MCP access can only be changed in the GUI. Other settings include theme, console theme, renderer, startup, output limits, and action defaults. renderer is hardware (GPU) or software (CPU, for GPU driver problems); a change is only saved and applies after the user restarts RunBay.",
        &["get_settings", "update_settings"],
    ),
    (
        "agents",
        "Settings > Agents offers Connect for Claude Code, Claude Desktop, and Codex. CLI registration is preferred where available; direct file edits make a backup and require restarting the client. Copy MCP setup remains available. Off rejects all tool calls; Ask first permits reads and asks before mutations; Unrestricted skips mutation confirmation. delete_app and delete_profile are always confirmed. Allow all lasts only until the session disconnects. Stream bridges reconnect across RunBay updates; retry interrupted calls.",
        &["help", "list_apps"],
    ),
];

fn example(name: &str) -> Value {
    let args = match name {
        "help" => json!({"topic":"running"}),

        "get_profile" | "activate_profile" | "delete_profile" => json!({"profile_id":"sandbox"}),
        "add_profile" => json!({"name":"Sandbox","folder":"C:\\src\\sandbox","mode":"existing"}),
        "copy_profile" => {
            json!({"source_profile_id":"default","name":"Sandbox","folder":"C:\\src\\sandbox","categories":{"history":true}})
        }
        "update_profile" => json!({"profile_id":"sandbox","description":"Development apps"}),
        "set_profile_startup" => json!({"mode":"default","profile_id":"sandbox"}),
        "get_app" | "delete_app" => json!({"app_id":"my-app"}),
        "run_action" => json!({"app_id":"my-app","action_id":"build","wait":true}),
        "run_once" => {
            json!({"app_id":"my-app","name":"Check once","script":"Write-Output 'Checking once'","wait":true})
        }
        "run_pipeline" => {
            json!({"app_id":"my-app","name":"Verify","wait":true,"stages":[
                {"action_id":"build"},
                {"parallel":[
                    {"action_id":"check","timeout_seconds":300},
                    {"name":"Count files","script":"(Get-ChildItem -Recurse -File).Count"}
                ],"fail_fast":true},
                {"name":"Report","script":"Write-Output \"Result: $env:RUNBAY_PIPELINE_STATUS\"","always":true}
            ]})
        }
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
        "list_apps" => {
            "{apps: [{id, name, group, order, last_status, actions}]}; actions include path, visible, and singleUse; a pipeline includes its stages."
        }
        "get_app" => {
            "Full app definition with typed action entries and scripts keyed by action id. A pipeline's stages include their inline scripts."
        }
        "list_runs" => "{runs: [run summaries]}, newest first.",
        "get_run" => {
            "Run summary: run_id, app_id, action_id, actionName, singleUse, pipeline, status, exit_code, start, end, source, agent, log_path. A pipeline adds steps: [{id, name, group, app_id, action_id, status, exit_code, start, end}]."
        }
        "read_output" => "Output lines and paging information.",
        "run_action" | "run_once" | "run_pipeline" | "wait_run" => {
            "Run id and status; a waited result includes exit_code, duration, tail, timeout state, and the steps of a pipeline."
        }
        "stop_run" => {
            "Run id, action id, status, exit code, duration, completion flag, and log path."
        }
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
        } else if *name == "single-use" {
            vec![
                example("run_once"),
                json!({"name":"get_run","arguments":{"run_id":"20261027-101530-check-once-a3f1"}}),
                json!({"name":"read_output","arguments":{"run_id":"20261027-101530-check-once-a3f1","tail":50}}),
                example("list_runs"),
            ]
        } else if *name == "pipelines" {
            vec![
                example("run_pipeline"),
                json!({"name":"run_pipeline","arguments":{"app_id":"my-app","name":"Restart services","stages":[
                    {"app_id":"my-service","action_id":"build","working_directory":"C:\\src\\my-service"},
                    {"id":"migrate","name":"Migrate","script":"Write-Output 'Migrating'","env":{"TARGET":"local"},"continue_on_error":true}
                ],"if_running":"restart"}}),
                json!({"name":"set_action","arguments":{"app_id":"my-app","kind":"pipeline","name":"Release","stages":[
                    {"action_id":"build"},
                    {"name":"Package","script":"Write-Output 'Packaging'"}
                ]}}),
                json!({"name":"run_action","arguments":{"app_id":"my-app","action_id":"release","wait":true}}),
                json!({"name":"get_run","arguments":{"run_id":"20261222-101530-verify-a3f1"}}),
                json!({"name":"read_output","arguments":{"run_id":"20261222-101530-verify-a3f1","step":"count-files","tail":50}}),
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

    fn check_schema(schema: &Value, input: &Value) {
        let matches_type = |kind: &str| match kind {
            "object" => input.is_object(),
            "string" => input.is_string(),
            "integer" => input.is_i64() || input.is_u64(),
            "boolean" => input.is_boolean(),
            "null" => input.is_null(),
            "array" => input.is_array(),
            other => panic!("unhandled schema type {other}"),
        };
        if let Some(kind) = schema["type"].as_str() {
            assert!(matches_type(kind), "{schema}: {input}");
        } else if let Some(kinds) = schema["type"].as_array() {
            assert!(
                kinds
                    .iter()
                    .any(|kind| matches_type(kind.as_str().unwrap())),
                "{schema}: {input}"
            );
        }
        if let Some(values) = schema["enum"].as_array() {
            assert!(values.contains(input), "{schema}: {input}");
        }
        if let Some(minimum) = schema["minimum"].as_f64() {
            assert!(input.as_f64().unwrap() >= minimum, "{schema}: {input}");
        }
        if let Some(maximum) = schema["maximum"].as_f64() {
            assert!(input.as_f64().unwrap() <= maximum, "{schema}: {input}");
        }
        if let Some(required) = schema["required"].as_array() {
            for key in required {
                assert!(
                    input.get(key.as_str().unwrap()).is_some(),
                    "{schema}: {input}"
                );
            }
        }
        if let Some(items) = input.as_array() {
            assert!(items.len() as u64 >= schema["minItems"].as_u64().unwrap_or(0));
            for item in items {
                check_schema(&schema["items"], item);
            }
        }
        if let Some(object) = input.as_object() {
            for (key, value) in object {
                let property = schema["properties"]
                    .get(key)
                    .or_else(|| schema.get("additionalProperties"))
                    .unwrap_or_else(|| panic!("unknown example field {key}"));
                check_schema(property, value);
            }
        }
    }

    fn check_examples(examples: &Value) {
        for example in examples.as_array().unwrap() {
            let tool = catalog::find(example["name"].as_str().unwrap()).unwrap();
            check_schema(&(tool.schema)(), &example["arguments"]);
        }
    }

    #[test]
    fn reference_and_examples_cover_catalog() {
        for tool in catalog::TOOLS {
            let help = get(Some(tool.name)).unwrap();
            assert_eq!(help["arguments"], (tool.schema)());
            check_examples(&help["examples"]);
        }
        for (topic, _, _) in TOPICS {
            check_examples(&get(Some(topic)).unwrap()["examples"]);
        }
        let overview = get(None).unwrap();
        for workflow in overview["workflows"].as_array().unwrap() {
            check_examples(workflow);
        }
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
