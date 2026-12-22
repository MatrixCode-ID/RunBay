//! Connects the shared output component to each view's cached selection model.

use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::ComponentHandle;

use super::{Controller, output_model::OutputModel};
use crate::{OutputBridge, platform};

impl Controller {
    /// The output of the Full view, or of the Compact and Icon popup.
    fn output_model(&self, popup: bool) -> Rc<OutputModel> {
        let state = self.state.borrow();
        if popup {
            state.popup.output.clone()
        } else {
            state.output.clone()
        }
    }

    /// Reads only lines not already displayed, avoiding duplicate batched events
    /// when a run is opened between output collection and event delivery.
    pub(super) fn append_pending_lines(&self, run_id: &str, popup: bool) {
        let output = self.output_model(popup);
        let next = output.next();
        let Some(run) = self.manager().find(run_id) else {
            return;
        };
        let (first, lines) = run.lines_from(next);
        if first > next {
            output.reset(first);
        }
        if popup {
            self.append_popup_lines(&lines);
        } else {
            self.append_lines(&lines);
        }
    }

    /// Connects the selection and the console theme button of one window's output.
    pub(super) fn bind_output_bridge(self: &Rc<Self>, bridge: OutputBridge<'_>) {
        let weak = Rc::downgrade(self);
        bridge.on_selection_event(move |popup, kind, row, column, shift| {
            if let Some(controller) = weak.upgrade() {
                controller.selection_event(popup, &kind, row, column, shift);
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_select_step(move |popup, step| {
            if let Some(controller) = weak.upgrade() {
                controller.select_step(popup, step);
            }
        });
        let weak = Rc::downgrade(self);
        bridge.on_cycle_console_theme(move || {
            if let Some(controller) = weak.upgrade() {
                controller.cycle_console_theme();
            }
        });
    }

    fn selection_event(&self, popup: bool, kind: &str, row: i32, column: i32, shift: bool) {
        let output = self.output_model(popup);
        if kind == "copy" {
            let text = output.selected_text();
            if !text.is_empty() {
                self.report(platform::copy_text(&text));
            }
            return;
        }
        let mut clicks = 1;
        {
            let mut state = self.state.borrow_mut();
            if kind == "start" {
                let now = Instant::now();
                if !shift
                    && let Some((previous, previous_popup, previous_row, previous_column, count)) =
                        state.selection_click
                    && previous_popup == popup
                    && previous_row == row
                    && (previous_column - column).abs() <= 1
                    && now.duration_since(previous) <= Duration::from_millis(500)
                {
                    clicks = count % 3 + 1;
                }
                state.selection_click = Some((now, popup, row, column, clicks));
            } else {
                state.selection_click = None;
            }
        }
        output.select(|selection| {
            let position = selection.position(row, column);
            match kind {
                "start" if shift => selection.extend(position),
                "start" if clicks == 2 => selection.word(position),
                "start" if clicks == 3 => selection.line(position),
                "start" => selection.start(position),
                "extend" => selection.extend(position),
                "word" => selection.word(position),
                "line" => selection.line(position),
                "all" => selection.all(),
                "clear" => selection.clear(),
                key => selection.key(key),
            }
        });
        self.refresh_selection(popup);
    }

    /// Tells the output views whether text is selected and where the caret is.
    pub(super) fn refresh_selection(&self, popup: bool) {
        let (selected, focus) = self.output_model(popup).selection();
        if popup {
            self.each_mini_output(|bridge| {
                bridge.set_popup_selected(selected);
                bridge.set_popup_focus(focus);
            });
        } else {
            let ui = self.ui();
            let bridge = ui.global::<OutputBridge>();
            bridge.set_full_selected(selected);
            bridge.set_full_focus(focus);
        }
    }
}
