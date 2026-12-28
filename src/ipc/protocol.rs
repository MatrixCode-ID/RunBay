//! Messages of the internal pipe protocol (JSON lines).
//!
//! A bridge keeps one **session** connection open while it runs (it tells the GUI which
//! agent is connected and ends with the bridge), and opens a new **call** connection for
//! every tool call, so no connection is ever read and written at the same time.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::PROTOCOL_VERSION;

/// The first message of every connection.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Hello {
    /// Another RunBay process asks the running instance to show its window.
    Activate,
    /// Frozen framing: one hello followed by bidirectional MCP JSON lines.
    Stream {
        /// Stream framing version; all versions at least two are accepted.
        protocol: u32,
        /// Stable bridge session identifier.
        session: String,
        /// The bridge is reconnecting after a GUI restart.
        #[serde(default)]
        resume: bool,
    },
    /// A bridge announces an agent; the connection stays open until the bridge exits.
    Session {
        /// Protocol version of the bridge.
        protocol: u32,
        /// Session id chosen by the bridge (unique per bridge process).
        session: String,
        /// Agent name from MCP `clientInfo.name`.
        agent: String,
    },
    /// One tool call.
    Call {
        /// Protocol version of the bridge.
        protocol: u32,
        /// Session id of the bridge making the call.
        session: String,
        /// Tool name.
        tool: String,
        /// Tool arguments.
        #[serde(default)]
        args: Value,
        /// The agent wants progress messages.
        #[serde(default)]
        progress: bool,
    },
    /// One command of the command-line interface.
    Cli {
        /// Protocol version of the client.
        protocol: u32,
        /// What to do.
        command: CliCommand,
    },
}

/// A request of the command-line interface. Apps and actions are given by id or name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "name", rename_all = "camelCase")]
pub enum CliCommand {
    /// Lists the apps with their actions.
    List {
        /// Only this app.
        #[serde(default)]
        app: Option<String>,
    },
    /// Runs a saved action.
    Run {
        /// App id or name.
        app: String,
        /// Action id or name.
        action: String,
        /// `restart` or `parallel`, for actions that ask while their app is running.
        #[serde(default)]
        if_running: Option<String>,
        /// Send the output and answer when the run ends.
        wait: bool,
    },
    /// Stops the active runs of an app.
    Stop {
        /// App id or name.
        app: String,
        /// Only the runs of this action.
        #[serde(default)]
        action: Option<String>,
    },
}

/// One output line for the command line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputText {
    /// The text, possibly with ANSI escape sequences.
    pub text: String,
    /// The line came from stderr.
    #[serde(default)]
    pub stderr: bool,
}

impl Hello {
    /// The protocol version carried by the message (activation has none).
    pub fn protocol(&self) -> Option<u32> {
        match self {
            Hello::Activate => None,
            Hello::Session { protocol, .. }
            | Hello::Call { protocol, .. }
            | Hello::Cli { protocol, .. }
            | Hello::Stream { protocol, .. } => Some(*protocol),
        }
    }

    /// Whether the host understands this hello's framing.
    pub fn accepted(&self) -> bool {
        match self {
            Self::Activate => true,
            Self::Stream { protocol, .. } => *protocol >= 2,
            Self::Session { protocol, .. }
            | Self::Call { protocol, .. }
            | Self::Cli { protocol, .. } => *protocol == 1,
        }
    }
}

/// A message from the GUI on a session or call connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Reply {
    /// The session was accepted.
    Welcome {
        /// Protocol version of the GUI.
        protocol: u32,
    },
    /// The connection was refused (e.g. protocol mismatch).
    Refused {
        /// Why.
        error: String,
    },
    /// New output of a run being waited on.
    Progress {
        /// Number of lines delivered so far.
        progress: u64,
        /// The new lines.
        lines: Vec<String>,
    },
    /// A run was started from the command line.
    Started {
        /// Run id.
        run_id: String,
        /// App name.
        app: String,
        /// Action name.
        action: String,
    },
    /// New output of the run that the command line follows.
    Output {
        /// Lines that left memory before they could be sent.
        #[serde(default)]
        skipped: u64,
        /// The new lines.
        lines: Vec<OutputText>,
    },
    /// The tool succeeded.
    Result {
        /// The tool result (JSON).
        value: Value,
    },
    /// The tool failed; the message is meant for the agent.
    Error {
        /// What went wrong.
        message: String,
    },
}

/// The error text for a bridge and GUI with different protocol versions.
pub fn mismatch_error(bridge: u32) -> String {
    format!(
        "RunBay protocol mismatch: this client speaks version {bridge}, the running RunBay \
         speaks version {PROTOCOL_VERSION}. Restart RunBay (it was probably just updated)."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_round_trip() {
        let call = Hello::Call {
            protocol: 1,
            session: "s".into(),
            tool: "list_apps".into(),
            args: serde_json::json!({}),
            progress: false,
        };
        let text = serde_json::to_string(&call).unwrap();
        assert!(text.contains("\"type\":\"call\""));
        let back: Hello = serde_json::from_str(&text).unwrap();
        assert_eq!(back.protocol(), Some(1));
        let activate: Hello = serde_json::from_str(r#"{"type":"activate"}"#).unwrap();
        assert!(matches!(activate, Hello::Activate));
    }

    #[test]
    fn reply_round_trip() {
        let r = Reply::Progress {
            progress: 3,
            lines: vec!["a".into()],
        };
        let text = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<Reply>(&text).unwrap(), r);
    }

    #[test]
    fn frozen_stream_accepts_future_versions_and_unknown_fields() {
        for version in [2, 3, u32::MAX] {
            let hello: Hello = serde_json::from_value(serde_json::json!({"type":"stream","protocol":version,"session":"test","resume":true,"future":true})).unwrap();
            assert!(hello.accepted());
            let back: Hello =
                serde_json::from_str(&serde_json::to_string(&hello).unwrap()).unwrap();
            assert_eq!(back.protocol(), Some(version));
        }
        for version in [0, 1] {
            assert!(
                !Hello::Stream {
                    protocol: version,
                    session: "test".into(),
                    resume: false
                }
                .accepted()
            );
        }
        for version in [0, 1, 2] {
            assert_eq!(
                Hello::Session {
                    protocol: version,
                    session: "test".into(),
                    agent: "Agent".into()
                }
                .accepted(),
                version == 1
            );
        }
    }
}
