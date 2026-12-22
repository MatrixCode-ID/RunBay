//! Conversions from runner and data types to the Slint models.

use chrono::{DateTime, FixedOffset, Local, TimeZone, Utc};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{ModelRc, VecModel};
use std::collections::BTreeSet;

use crate::ansi::Style;
use crate::data::{
    ActionDef, ActionKind, ActionTree, EntryKey, RunRecord, RunStatus, Visibility, action_tree,
};
use crate::runner::RunInfo;
use crate::{ActionButton, ActionTreeRow, OutputRow, RunRow, Span};

pub(super) fn entry_key(key: &EntryKey) -> String {
    match key {
        EntryKey::Action(id) => format!("a:{id}"),
        EntryKey::Folder(path) => format!("f:{path}"),
        EntryKey::Separator(path, index) => format!("s:{index}:{path}"),
    }
}

pub(super) fn parse_entry_key(key: &str) -> Option<EntryKey> {
    let (kind, value) = key.split_once(':')?;
    match kind {
        "a" => Some(EntryKey::Action(value.into())),
        "f" => Some(EntryKey::Folder(value.into())),
        "s" => {
            let (index, path) = value.split_once(':')?;
            Some(EntryKey::Separator(path.into(), index.parse().ok()?))
        }
        _ => None,
    }
}

/// Builds the rows shared by the editor and the More popup.
pub(super) fn action_tree_rows(
    tree: &ActionTree,
    expanded: Option<&BTreeSet<String>>,
    filter: Option<&str>,
    mut button: impl FnMut(&str) -> ActionButton,
) -> Vec<ActionTreeRow> {
    let editor = filter.is_none();
    let filter = filter.unwrap_or_default().trim().to_lowercase();
    let matches =
        |a: &crate::data::ActionDef| a.position.visible && a.name.to_lowercase().contains(&filter);
    let mut root = tree.siblings("/");
    if !editor {
        root.sort_by_key(|(_, key)| matches!(key, EntryKey::Folder(_)));
    }
    let mut pending: Vec<_> = root
        .into_iter()
        .rev()
        .map(|(_, key)| (key, 0, true))
        .collect();
    let mut rows = Vec::new();
    let mut offset = 0;
    while let Some((key, depth, parent_shown)) = pending.pop() {
        let mut row = ActionTreeRow {
            key: entry_key(&key).into(),
            depth,
            shown: parent_shown,
            top_level: depth == 0,
            eye: match tree.visibility(&key) {
                Visibility::Visible => "visible",
                Visibility::Hidden => "hidden",
                Visibility::Mixed => "mixed",
            }
            .into(),
            ..ActionTreeRow::default()
        };
        match &key {
            EntryKey::Action(id) => {
                if !editor && !tree.items.iter().any(|a| a.id == *id && matches(a)) {
                    continue;
                }
                row.entry_type = "action".into();
                row.action = button(id);
            }
            EntryKey::Folder(path) => {
                let mut active = ActionButton::default();
                let mut count = 0;
                for action in tree.items.iter().filter(|a| {
                    a.position.path == *path || action_tree::inside(&a.position.path, path)
                }) {
                    count += i32::from(matches(action));
                    let state = button(&action.id);
                    if state.status == "running" {
                        active.status = state.status;
                        active.busy |= state.busy;
                        active.agent |= state.agent;
                    }
                }
                if !editor && count == 0 {
                    continue;
                }
                row.expanded = !filter.is_empty() || expanded.is_some_and(|set| set.contains(path));
                row.entry_type = "folder".into();
                row.count = count;
                row.action = ActionButton {
                    name: tree.name(&key).into(),
                    ..active
                };
                pending.extend(
                    tree.siblings(path)
                        .into_iter()
                        .rev()
                        .map(|(_, child)| (child, depth + 1, parent_shown && row.expanded)),
                );
            }
            EntryKey::Separator(..) => {
                if !filter.is_empty() {
                    continue;
                }
                row.entry_type = "separator".into();
                row.action.kind = "separator".into();
                row.action.name = "Separator".into();
            }
        }
        if depth == 0 && row.entry_type != "folder" {
            row.action.bar_offset = offset;
            offset += if row.entry_type == "separator" {
                12
            } else {
                36
            };
        }
        rows.push(row);
    }
    rows
}

/// The Win32 window handle of a Slint window, once it is shown.
pub fn hwnd(window: &slint::Window) -> Option<isize> {
    let handle = window.window_handle();
    match handle.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

/// The uppercase first letter of a name, for avatars.
pub fn initial(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".into())
}

/// Converts one output line into styled spans.
pub fn output_row(style: &mut Style, text: &str, stderr: bool, index: u64) -> OutputRow {
    let mut next_column = 0;
    let spans: Vec<Span> = style
        .parse_line(text)
        .into_iter()
        .map(|s| {
            let (colored, color, dark_color) = match s.fg {
                Some(c) => {
                    let (r, g, b) = c.to_rgb(false);
                    let (dr, dg, db) = c.to_rgb(true);
                    (
                        true,
                        slint::Color::from_rgb_u8(r, g, b),
                        slint::Color::from_rgb_u8(dr, dg, db),
                    )
                }
                None => (false, slint::Color::default(), slint::Color::default()),
            };
            let column = next_column;
            next_column += s.text.chars().count() as i32;
            Span {
                column,
                text: s.text.into(),
                color,
                dark_color,
                colored,
                bold: s.bold,
            }
        })
        .collect();
    OutputRow {
        run_index: index.min(i32::MAX as u64) as i32,
        plain_text: spans
            .iter()
            .map(|s| s.text.as_str())
            .collect::<String>()
            .into(),
        selected_from: -1,
        selected_to: -1,
        spans: ModelRc::new(VecModel::from(spans)),
        stderr,
    }
}

/// Short time label: `HH:mm` today, `dd MMM HH:mm` otherwise.
pub fn time_label(start: &DateTime<FixedOffset>) -> String {
    let local = start.with_timezone(&Local);
    if local.date_naive() == Local::now().date_naive() {
        local.format("%H:%M").to_string()
    } else {
        local.format("%d %b %H:%M").to_string()
    }
}

/// Short duration label: `850 ms`, `12.3 s`, `4 min 05 s`, `1 h 02 min`.
pub fn duration_label(d: chrono::Duration) -> String {
    let ms = d.num_milliseconds().max(0);
    match ms {
        0..1_000 => format!("{ms} ms"),
        1_000..60_000 => format!("{:.1} s", ms as f64 / 1000.0),
        60_000..3_600_000 => format!("{} min {:02} s", ms / 60_000, ms / 1000 % 60),
        _ => format!("{} h {:02} min", ms / 3_600_000, ms / 60_000 % 60),
    }
}

/// The moment `Clock.now` counts from: the first time a clock value is needed.
fn clock_base() -> DateTime<Utc> {
    static BASE: std::sync::OnceLock<DateTime<Utc>> = std::sync::OnceLock::new();
    *BASE.get_or_init(Utc::now)
}

/// `t` in `Clock` seconds; earlier runs are negative.
pub fn clock_seconds<Tz: TimeZone>(t: &DateTime<Tz>) -> i32 {
    (t.with_timezone(&Utc) - clock_base()).num_seconds() as i32
}

/// The current `Clock.now` value.
pub fn clock_now() -> i32 {
    clock_seconds(&Utc::now())
}

/// Final duration label of a finished run; empty while running or when the end is unknown.
pub fn final_duration(
    start: &DateTime<FixedOffset>,
    end: Option<&DateTime<FixedOffset>>,
) -> String {
    end.map(|end| duration_label(*end - *start))
        .unwrap_or_default()
}

/// A run row for the navigation (`tab == false`) or the tab strip.
pub fn run_row(info: &RunInfo, displayed: Option<&str>, tab: bool) -> RunRow {
    RunRow {
        run_id: info.run_id.clone().into(),
        title: if tab {
            format!("{} · {}", info.app_name, info.action_name)
        } else {
            info.action_name.clone()
        }
        .into(),
        status: info.status.as_str().into(),
        busy: info.is_busy(),
        agent: info.agent.clone().unwrap_or_default().into(),
        time: time_label(&info.start).into(),
        duration: final_duration(&info.start, info.end.as_ref()).into(),
        started: clock_seconds(&info.start),
        selected: displayed == Some(info.run_id.as_str()),
        single_use: info.single_use,
    }
}

/// The running steps of a pipeline, such as `2/5: Lint`; empty when no step is running.
pub fn step_progress(steps: &[crate::data::StepRecord]) -> String {
    let running = |step: &&crate::data::StepRecord| step.status == Some(RunStatus::Running);
    let Some(first) = steps.iter().position(|step| running(&step)) else {
        return String::new();
    };
    let names: Vec<_> = steps
        .iter()
        .filter(running)
        .map(|step| step.name.as_str())
        .collect();
    format!("{}/{}: {}", first + 1, steps.len(), names.join(", "))
}

/// The state of one action's button, for cards and the editor. `active` holds the runs of
/// `app` and the pipelines with a step in it.
pub fn button_state(app_id: &str, action: &ActionDef, active: &[RunInfo]) -> ActionButton {
    let own: Vec<_> = active
        .iter()
        .filter(|info| info.is_action(app_id, &action.id))
        .collect();
    // Pipelines that run this action as a step right now.
    let hosts: Vec<_> = active
        .iter()
        .filter(|info| {
            info.steps.iter().any(|step| {
                step.status == Some(RunStatus::Running)
                    && step.app_id == app_id
                    && step.action_id.as_deref() == Some(action.id.as_str())
            })
        })
        .collect();
    let mut notes: Vec<String> = own
        .iter()
        .map(|info| step_progress(&info.steps))
        .filter(|progress| !progress.is_empty())
        .collect();
    notes.extend(hosts.iter().map(|info| {
        format!(
            "Running in the pipeline {} of {}",
            info.action_name, info.app_name
        )
    }));
    let steady = action.kind == ActionKind::Run || action.persistent;
    ActionButton {
        id: action.id.clone().into(),
        name: action.name.clone().into(),
        description: action.description.as_deref().unwrap_or_default().into(),
        note: notes.join("\n").into(),
        kind: format!("{:?}", action.kind).to_lowercase().into(),
        icon_name: action.icon_name().into(),
        status: if own.is_empty() && hosts.is_empty() {
            ""
        } else {
            "running"
        }
        .into(),
        busy: own.iter().any(|info| info.is_busy()) || (!hosts.is_empty() && !steady),
        agent: own.iter().chain(&hosts).any(|info| info.agent.is_some()),
        single_use: action.single_use,
        ..ActionButton::default()
    }
}

/// A run row for a history record.
pub fn record_row(record: &RunRecord, action_name: &str, displayed: Option<&str>) -> RunRow {
    RunRow {
        run_id: record.run_id.clone().into(),
        title: record
            .action_name
            .as_deref()
            .filter(|_| record.single_use)
            .unwrap_or(action_name)
            .into(),
        status: record.status.as_str().into(),
        busy: false,
        agent: record.agent.clone().unwrap_or_default().into(),
        time: time_label(&record.start).into(),
        duration: final_duration(&record.start, record.end.as_ref()).into(),
        started: clock_seconds(&record.start),
        selected: displayed == Some(record.run_id.as_str()),
        single_use: record.single_use,
    }
}

/// Loads user-owned images from their current bytes, bypassing Slint's path cache.
pub(super) fn load_image(path: &std::path::Path) -> Option<slint::Image> {
    let bytes = std::fs::read(path).ok()?;
    let format = path
        .extension()
        .and_then(std::ffi::OsStr::to_str)?
        .to_ascii_lowercase();
    if format == "svg" {
        slint::Image::load_from_svg_data(&bytes).ok()
    } else {
        slint::Image::load_from_data(&bytes, Some(&format)).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    #[test]
    fn buttons_show_the_pipelines_that_use_their_action() {
        use crate::data::{Settings, Source, StepRecord};
        let settings = Settings::default();
        let step = |id: &str, app: &str, status| StepRecord {
            id: id.into(),
            name: id.to_uppercase(),
            app_id: app.into(),
            action_id: Some("build".into()),
            status,
            ..StepRecord::default()
        };
        let mut info = RunInfo {
            app_id: "owner".into(),
            app_name: "Owner".into(),
            action_id: "release".into(),
            action_name: "Release".into(),
            kind: ActionKind::Pipeline,
            phase: ActionKind::Pipeline,
            persistent: false,
            single_use: false,
            run_id: "run".into(),
            status: RunStatus::Running,
            source: Source::Mcp,
            agent: Some("Agent".into()),
            start: Local::now().fixed_offset(),
            end: None,
            exit_code: None,
            log_path: None,
            steps: Default::default(),
        };
        let mut pipeline = ActionDef::new(ActionKind::Pipeline, &settings);
        pipeline.id = "release".into();
        let build = ActionDef::new(ActionKind::Build, &settings);
        assert_eq!(button_state("owner", &pipeline, &[]).status, "");

        let running = Some(RunStatus::Running);
        info.steps = std::sync::Arc::new(vec![
            step("one", "owner", Some(RunStatus::Success)),
            step("two", "other", running),
            step("three", "third", running),
            step("four", "owner", None),
        ]);
        let active = [info];
        let button = button_state("owner", &pipeline, &active);
        assert_eq!(button.status, "running");
        assert_eq!(button.note, "2/4: TWO, THREE");
        assert!(button.busy && button.agent);
        // Only the actions of the running steps show it, on their own card.
        assert_eq!(button_state("owner", &build, &active).status, "");
        let button = button_state("other", &build, &active);
        assert_eq!(button.status, "running");
        assert_eq!(button.note, "Running in the pipeline Release of Owner");
        assert!(button.busy && button.agent);
        let mut run = ActionDef::new(ActionKind::Run, &settings);
        assert_eq!(button_state("other", &run, &active).status, "");
        run.id = "build".into();
        assert!(!button_state("other", &run, &active).busy);
    }

    #[test]
    fn output_keeps_both_palettes_and_preserves_explicit_colors() {
        let row = output_row(
            &mut Style::default(),
            "\x1b[31mred\x1b[38;5;200mindexed\x1b[38;2;12;34;56mrgb\x1b[0mplain",
            false,
            42,
        );
        assert_eq!(row.plain_text, "redindexedrgbplain");
        assert_eq!(row.run_index, 42);
        let spans: Vec<_> = row.spans.iter().collect();
        assert_ne!(spans[0].color, spans[0].dark_color);
        assert_eq!(spans[1].color, spans[1].dark_color);
        assert_eq!(spans[2].color, slint::Color::from_rgb_u8(12, 34, 56));
        assert_eq!(spans[2].color, spans[2].dark_color);
        assert!(!spans[3].colored);
        let columns: Vec<_> = spans.iter().map(|s| s.column).collect();
        assert_eq!(columns, [0, 3, 10, 13]);
    }
}
