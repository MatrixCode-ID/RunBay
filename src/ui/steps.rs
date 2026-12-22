//! The steps of a pipeline run beside its output, and the output of a single step.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use anyhow::{Context, Result};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};

use super::{Controller, convert};
use crate::data::{History, RunRecord, RunStatus, StepRecord};
use crate::runner::OutputLine;
use crate::{OutputBridge, StepRow, StepsView};

/// The step list of one output view. Its models stay the same while a run goes on, so an
/// event redraws only the rows that changed.
#[derive(Default)]
pub(super) struct StepPanel {
    /// Shown step from 1, or 0 for the output of the whole run.
    pub(super) selected: u8,
    rows: Rc<VecModel<StepRow>>,
    labels: Rc<VecModel<SharedString>>,
    details: Rc<VecModel<SharedString>>,
    indents: Rc<VecModel<i32>>,
}

/// The run whose steps are shown.
#[derive(Default)]
struct Shown {
    steps: Arc<Vec<StepRecord>>,
    status: &'static str,
    agent: bool,
    /// Start in Clock seconds.
    started: i32,
    /// Final duration, empty while running.
    duration: String,
}

/// Replaces only the values that differ.
fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, values: Vec<T>) {
    if model.row_count() != values.len() {
        model.set_vec(values);
        return;
    }
    for (row, value) in values.into_iter().enumerate() {
        if model.row_data(row).as_ref() != Some(&value) {
            model.set_row_data(row, value);
        }
    }
}

/// Status name for people, as in the badge tooltips.
fn status_label(step: &StepRecord) -> &'static str {
    match step.status {
        None => "Not started",
        Some(RunStatus::Running) => "Running",
        Some(RunStatus::Success) => "Succeeded",
        Some(RunStatus::Failed) => "Failed",
        Some(RunStatus::Stopped) => "Stopped",
        Some(RunStatus::Skipped) => "Skipped",
    }
}

/// `2/5: Lint` while steps run, otherwise for example `5 steps · 1 failed · 2 skipped`.
pub(super) fn summary(steps: &[StepRecord]) -> String {
    let progress = convert::step_progress(steps);
    if !progress.is_empty() || steps.is_empty() {
        return progress;
    }
    let count = |status| {
        steps
            .iter()
            .filter(|step| step.status == Some(status))
            .count()
    };
    let plural = if steps.len() == 1 { "" } else { "s" };
    let mut text = format!("{} step{plural}", steps.len());
    for (status, name) in [
        (RunStatus::Failed, "failed"),
        (RunStatus::Stopped, "stopped"),
        (RunStatus::Skipped, "skipped"),
    ] {
        let count = count(status);
        if count > 0 {
            text.push_str(&format!(" · {count} {name}"));
        }
    }
    text
}

/// The rows of the list: all steps, then every step below the header of its group.
fn rows(shown: &Shown) -> Vec<StepRow> {
    let steps = shown.steps.as_slice();
    if steps.is_empty() {
        return Vec::new();
    }
    let mut rows = vec![StepRow {
        name: "All steps".into(),
        detail: summary(steps).into(),
        status: shown.status.into(),
        started: shown.started,
        duration: shown.duration.as_str().into(),
        ..StepRow::default()
    }];
    let mut group = None;
    for (index, step) in steps.iter().enumerate() {
        if step.group.is_some() && step.group != group {
            let size = steps.iter().filter(|s| s.group == step.group).count();
            rows.push(StepRow {
                step: -1,
                name: "Parallel group".into(),
                detail: format!("{size} step{}", if size == 1 { "" } else { "s" }).into(),
                ..StepRow::default()
            });
        }
        group = step.group;
        rows.push(StepRow {
            step: index as i32 + 1,
            nested: step.group.is_some(),
            name: step.name.as_str().into(),
            detail: step.target.as_str().into(),
            status: step.status_name().into(),
            started: step.start.as_ref().map_or(0, convert::clock_seconds),
            duration: step
                .start
                .as_ref()
                .map(|start| convert::final_duration(start, step.end.as_ref()))
                .unwrap_or_default()
                .into(),
        });
    }
    rows
}

impl StepPanel {
    /// Updates the list from the steps of a run; a run without steps has no list.
    fn update(&self, shown: &Shown) -> StepsView {
        let rows = rows(shown);
        let selected = i32::from(self.selected);
        let selected_row = rows.iter().position(|row| row.step == selected);
        // The narrow form lists the steps without group headers.
        let mut labels: Vec<SharedString> = Vec::new();
        let mut details: Vec<SharedString> = Vec::new();
        let mut indents = Vec::new();
        for row in rows.iter().filter(|row| row.step >= 0) {
            labels.push(row.name.clone());
            details.push(match usize::try_from(row.step - 1) {
                Ok(index) => status_label(&shown.steps[index]).into(),
                Err(_) => SharedString::default(),
            });
            indents.push(i32::from(row.nested));
        }
        sync(&self.rows, rows);
        sync(&self.labels, labels);
        sync(&self.details, details);
        sync(&self.indents, indents);
        StepsView {
            rows: ModelRc::from(self.rows.clone()),
            labels: ModelRc::from(self.labels.clone()),
            details: ModelRc::from(self.details.clone()),
            indents: ModelRc::from(self.indents.clone()),
            selected,
            selected_row: selected_row.unwrap_or_default() as i32,
            agent: shown.agent,
        }
    }
}

/// The last `limit` lines of a log, or of one step in it, with the index of the first one.
fn read_log(path: &Path, step: u8, limit: usize) -> Result<(u64, Vec<OutputLine>)> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let ranges = step.checked_sub(1).map(|index| {
        History::read_steps(path)
            .into_iter()
            .nth(usize::from(index))
            .map(|step| step.lines)
            .unwrap_or_default()
    });
    let included = |line: u64| {
        ranges
            .as_ref()
            .is_none_or(|ranges| ranges.iter().any(|&[from, to]| (from..to).contains(&line)))
    };
    let lines: Vec<&str> = text
        .lines()
        .enumerate()
        .filter(|(index, _)| included(*index as u64))
        .map(|(_, line)| line)
        .collect();
    let first = lines.len().saturating_sub(limit);
    let lines = lines[first..]
        .iter()
        .map(|line| OutputLine {
            text: (*line).to_owned(),
            stderr: false,
            step,
        })
        .collect();
    Ok((first as u64, lines))
}

impl Controller {
    /// The steps of a finished run from the file next to its log. They are read once, because
    /// the history list asks for them on every change.
    pub(super) fn stored_steps(&self, record: &RunRecord, log: &Path) -> Arc<Vec<StepRecord>> {
        if !record.pipeline {
            return Arc::default();
        }
        if let Some(steps) = self.state.borrow().stored_steps.get(&record.run_id) {
            return steps.clone();
        }
        let steps = Arc::new(History::read_steps(log));
        self.state
            .borrow_mut()
            .stored_steps
            .insert(record.run_id.clone(), steps.clone());
        steps
    }

    /// Lines of a run from memory or its log, with the index of the first one. Lines from
    /// memory belong to all steps; the output view keeps those of the shown step.
    pub(super) fn output_lines(
        &self,
        run_id: &str,
        step: u8,
        limit: usize,
    ) -> Result<(u64, Vec<OutputLine>)> {
        let Some(run) = self.manager().find(run_id) else {
            return match self.find_record(run_id) {
                Some((_, path)) => read_log(&path, step, limit),
                None => Ok((0, Vec::new())),
            };
        };
        let (first, lines) = run.lines();
        // Early steps of a long run may have left memory, but not the log.
        if step != 0
            && first > 0
            && run.is_done()
            && let Some(path) = run.info().log_path
            && let Ok(stored) = read_log(&path, step, limit)
        {
            return Ok(stored);
        }
        Ok((first, lines))
    }

    /// Updates the step list of the Full view, or of the Compact and Icon popup.
    pub(super) fn refresh_steps(&self, popup: bool) {
        let run_id = {
            let state = self.state.borrow();
            if popup {
                state.popup.run_id.clone()
            } else {
                state.displayed.clone()
            }
        };
        let live = run_id.as_deref().and_then(|id| self.manager().find(id));
        let shown = match live {
            Some(run) => {
                let info = run.info();
                Shown {
                    status: info.status.as_str(),
                    agent: info.agent.is_some(),
                    started: convert::clock_seconds(&info.start),
                    duration: convert::final_duration(&info.start, info.end.as_ref()),
                    steps: info.steps,
                }
            }
            None => match run_id.as_deref().and_then(|id| self.find_record(id)) {
                Some((record, log)) => Shown {
                    steps: self.stored_steps(&record, &log),
                    status: record.status.as_str(),
                    agent: record.agent.is_some(),
                    started: convert::clock_seconds(&record.start),
                    duration: convert::final_duration(&record.start, record.end.as_ref()),
                },
                None => Shown::default(),
            },
        };
        let view = {
            let state = self.state.borrow();
            let panel = if popup {
                &state.popup.steps
            } else {
                &state.steps
            };
            panel.update(&shown)
        };
        if popup {
            self.each_mini_output(|bridge| bridge.set_popup_steps(view.clone()));
        } else {
            self.ui().global::<OutputBridge>().set_full_steps(view);
        }
    }

    /// Shows the output of one step, or of the whole run for 0.
    pub(super) fn select_step(&self, popup: bool, step: i32) {
        let Ok(step) = u8::try_from(step) else {
            return;
        };
        {
            let mut state = self.state.borrow_mut();
            let panel = if popup {
                &mut state.popup.steps
            } else {
                &mut state.steps
            };
            if panel.selected == step {
                return;
            }
            panel.selected = step;
        }
        if popup {
            self.load_popup_output();
        } else {
            self.load_output();
        }
        self.refresh_steps(popup);
    }
}

#[cfg(test)]
mod tests;
