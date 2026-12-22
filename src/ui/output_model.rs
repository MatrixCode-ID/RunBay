//! The output rows of one view. Text stays in compact blocks; styled spans are built
//! only for the rows that the list shows.

use std::cell::RefCell;

use slint::{Model, ModelNotify, ModelTracker};

use super::convert;
use super::selection::Selection;
use crate::OutputRow;
use crate::ansi::Style;
use crate::runner::OutputLine;

/// The lines of a run as a list model, with their selection.
#[derive(Default)]
pub(super) struct OutputModel {
    view: RefCell<View>,
    notify: ModelNotify,
}

#[derive(Default)]
struct View {
    selection: Selection,
    /// The run index of the next line, counting lines of other steps too.
    next: u64,
    /// Only lines of this pipeline step (from 1) are kept, or all lines for 0.
    step: u8,
    /// The style at the end of the last line.
    style: Style,
    /// The length of the longest line so far.
    columns: usize,
}

impl OutputModel {
    /// Keeps only lines of a pipeline step (from 1), or all lines for 0. The caller resets
    /// the view and appends the lines again.
    pub(super) fn show_step(&self, step: u8) {
        self.view.borrow_mut().step = step;
    }

    /// Empties the view for another run whose first line has the index `first`.
    pub(super) fn reset(&self, first: u64) {
        let mut view = View {
            next: first,
            step: self.view.borrow().step,
            ..View::default()
        };
        view.selection.reset(first);
        self.view.replace(view);
        self.notify.reset();
    }

    /// Empties the view; following lines of the same run continue in it.
    pub(super) fn clear(&self) {
        {
            let mut view = self.view.borrow_mut();
            let next = view.selection.next();
            view.selection.reset(next);
            view.columns = 0;
        }
        self.notify.reset();
    }

    /// The run index of the next line.
    pub(super) fn next(&self) -> u64 {
        self.view.borrow().next
    }

    /// The length of the longest line so far.
    pub(super) fn columns(&self) -> i32 {
        self.view.borrow().columns as i32
    }

    /// Appends lines and keeps the last `limit` ones.
    pub(super) fn append(&self, lines: &[OutputLine], limit: usize) {
        let (before, added, dropped, changed) = {
            let mut view = self.view.borrow_mut();
            let view = &mut *view;
            let (before, first) = (view.selection.len(), view.selection.first());
            let range = view.selection.range();
            view.next += lines.len() as u64;
            let step = view.step;
            for line in lines.iter().filter(|line| step == 0 || line.step == step) {
                let start = view.style;
                let columns = view
                    .style
                    .parse_line(&line.text)
                    .iter()
                    .map(|segment| segment.text.chars().count())
                    .sum();
                view.columns = view.columns.max(columns);
                view.selection.push(line, start, columns);
            }
            let added = view.selection.len() - before;
            view.selection.trim(limit);
            let dropped = (view.selection.first() - first) as usize;
            (before, added, dropped, view.selection.changed_rows(range))
        };
        if before == 0 {
            self.notify.reset();
            return;
        }
        // The list moves its first visible row with every notification. Adding before
        // removing keeps the scroll position even when all earlier lines are dropped.
        if added > 0 {
            self.notify.row_added(before, added);
        }
        if dropped > 0 {
            self.notify.row_removed(0, dropped);
        }
        for row in changed {
            self.notify.row_changed(row);
        }
    }

    /// Changes the selection and updates only the rows whose highlight differs.
    pub(super) fn select(&self, change: impl FnOnce(&mut Selection)) {
        let changed = {
            let mut view = self.view.borrow_mut();
            let range = view.selection.range();
            change(&mut view.selection);
            view.selection.changed_rows(range)
        };
        for row in changed {
            self.notify.row_changed(row);
        }
    }

    /// Whether text is selected, and the row of the caret.
    pub(super) fn selection(&self) -> (bool, i32) {
        let view = self.view.borrow();
        (view.selection.range().is_some(), view.selection.focus_row())
    }

    /// The selected text.
    pub(super) fn selected_text(&self) -> String {
        self.view.borrow().selection.text()
    }
}

impl Model for OutputModel {
    type Data = OutputRow;

    fn row_count(&self) -> usize {
        self.view.borrow().selection.len()
    }

    fn row_data(&self, row: usize) -> Option<OutputRow> {
        let view = self.view.borrow();
        let selection = &view.selection;
        let (mut style, text, stderr) = selection.row(row)?;
        let index = selection.first() + row as u64;
        let mut data = convert::output_row(&mut style, text, stderr, index);
        (data.selected_from, data.selected_to) = selection.columns(index);
        Some(data)
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Platform, WindowAdapter, WindowEvent};
    use slint::{ComponentHandle, LogicalPosition, ModelRc, PhysicalSize, Rgb8Pixel, VecModel};

    use super::*;
    use crate::MainWindow;

    const LIMIT: usize = 300;

    fn line(index: usize) -> OutputLine {
        OutputLine {
            // Colors start on one line and end on a later one.
            text: match index % 7 {
                0 => format!("\u{1b}[31mred {index}"),
                1 => "still red".into(),
                2 => format!("\u{1b}[1mbold → 日本\u{1b}[0m plain {index}"),
                3 => String::new(),
                4 => "\u{1b}[38;2;1;2;3mrgb\ttab".into(),
                _ => "x".repeat(index % 50),
            },
            stderr: index.is_multiple_of(4),
            step: 0,
        }
    }

    /// The same rows as a plain list that holds every span.
    fn plain(lines: &[OutputLine]) -> VecModel<OutputRow> {
        let mut style = Style::default();
        let rows: Vec<_> = lines
            .iter()
            .enumerate()
            .map(|(i, line)| convert::output_row(&mut style, &line.text, line.stderr, i as u64))
            .collect();
        VecModel::from(rows)
    }

    fn describe(row: &OutputRow) -> String {
        let spans: Vec<_> = row.spans.iter().collect();
        format!(
            "{} {} {} {spans:?}",
            row.run_index, row.plain_text, row.stderr
        )
    }

    #[test]
    fn rows_equal_a_list_of_prepared_rows() {
        let lines: Vec<_> = (0..1000).map(line).collect();
        let expected = plain(&lines);
        let model = OutputModel::default();
        for batch in lines.chunks(37) {
            model.append(batch, LIMIT);
        }
        assert_eq!(model.row_count(), LIMIT);
        assert_eq!(model.next(), 1000);
        for row in 0..LIMIT {
            assert_eq!(
                describe(&model.row_data(row).unwrap()),
                describe(&expected.row_data(1000 - LIMIT + row).unwrap())
            );
        }
        assert!(model.row_data(LIMIT).is_none());
        let widest = expected.iter().map(|row| row.plain_text.chars().count());
        assert_eq!(model.columns(), widest.max().unwrap() as i32);
    }

    struct Offscreen(Rc<RefCell<Vec<Rc<MinimalSoftwareWindow>>>>);

    impl Platform for Offscreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
            self.0.borrow_mut().push(window.clone());
            Ok(window)
        }
    }

    fn render(window: &MinimalSoftwareWindow) -> Vec<Rgb8Pixel> {
        let size = window.size();
        let mut pixels = vec![Rgb8Pixel::default(); (size.width * size.height) as usize];
        // Scrolling to the end follows the first layout of new rows.
        for _ in 0..3 {
            slint::platform::update_timers_and_animations();
            window.request_redraw();
            window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, size.width as usize);
            });
        }
        pixels
    }

    /// Appending, trimming, scrolling, and selecting draw the same list as a `VecModel`
    /// that is changed row by row.
    #[test]
    fn the_list_is_drawn_like_one_with_prepared_rows() {
        let windows = Rc::new(RefCell::new(Vec::new()));
        slint::platform::set_platform(Box::new(Offscreen(windows.clone()))).unwrap();
        let views = [MainWindow::new().unwrap(), MainWindow::new().unwrap()];
        let windows = windows.borrow().clone();
        let model = Rc::new(OutputModel::default());
        let prepared = Rc::new(VecModel::<OutputRow>::default());
        views[0].set_output(ModelRc::from(model.clone()));
        views[1].set_output(ModelRc::from(prepared.clone()));
        for (view, window) in views.iter().zip(&windows) {
            view.window().set_size(PhysicalSize::new(1100, 740));
            view.show().unwrap();
            window.request_redraw();
        }
        let compare = |step: &str| {
            for view in &views {
                view.set_output_columns(model.columns());
            }
            let [custom, plain] = [render(&windows[0]), render(&windows[1])];
            let different = custom.iter().zip(&plain).filter(|(a, b)| a != b).count();
            assert_eq!(different, 0, "different pixels after {step}");
            custom
        };
        let mut style = Style::default();
        let mut count = 0;
        let mut append = |lines: usize| {
            let lines: Vec<_> = (count..count + lines).map(line).collect();
            for line in &lines {
                let index = count as u64;
                prepared.push(convert::output_row(
                    &mut style,
                    &line.text,
                    line.stderr,
                    index,
                ));
                count += 1;
            }
            while prepared.row_count() > LIMIT {
                prepared.remove(0);
            }
            model.append(&lines, LIMIT);
        };
        let select = |from: i32, to: i32| {
            model.select(|s| s.start(s.position(from, 2)));
            model.select(|s| s.extend(s.position(to, 3)));
            for row in 0..prepared.row_count() {
                let mut data = prepared.row_data(row).unwrap();
                let wanted = model.row_data(row).unwrap();
                (data.selected_from, data.selected_to) = (wanted.selected_from, wanted.selected_to);
                prepared.set_row_data(row, data);
            }
        };
        let scroll = |delta_y: f32| {
            for window in &windows {
                window.dispatch_event(WindowEvent::PointerScrolled {
                    position: LogicalPosition::new(800.0, 400.0),
                    delta_x: 0.0,
                    delta_y,
                });
            }
        };

        let empty = compare("opening");
        append(5);
        let few = compare("the first lines");
        assert_ne!(few, empty, "the output must be visible");
        append(200);
        let filled = compare("filling the view");
        assert_ne!(filled, few);
        append(150);
        compare("dropping the first lines while following");
        scroll(900.0);
        let scrolled = compare("scrolling up");
        append(7);
        compare("dropping lines while scrolled up");
        append(LIMIT + 20);
        compare("replacing every line");
        select(120, 280);
        assert_ne!(compare("selecting"), scrolled);
        append(40);
        compare("dropping lines with a selection");
        scroll(-100_000.0);
        compare("scrolling to the end");
        model.clear();
        prepared.set_vec(Vec::new());
        compare("clearing");
    }

    #[test]
    fn a_lower_limit_applies_to_the_next_lines() {
        let model = OutputModel::default();
        let lines: Vec<_> = (0..LIMIT).map(line).collect();
        model.append(&lines, LIMIT);
        model.append(&[line(LIMIT)], 100);
        assert_eq!((model.row_count(), model.next()), (100, LIMIT as u64 + 1));
        let expected = plain(&(0..=LIMIT).map(line).collect::<Vec<_>>());
        assert_eq!(
            describe(&model.row_data(0).unwrap()),
            describe(&expected.row_data(LIMIT - 99).unwrap())
        );
    }

    #[test]
    fn selection_follows_dropped_lines_and_is_copied_as_plain_text() {
        let model = OutputModel::default();
        let lines: Vec<_> = (0..LIMIT).map(line).collect();
        model.append(&lines, LIMIT);
        model.select(|s| s.start(s.position(1, 6)));
        model.select(|s| s.extend(s.position(2, 4)));
        assert_eq!(model.selected_text(), "red\r\nbold");
        assert_eq!(model.row_data(1).unwrap().selected_from, 6);
        model.append(&[line(LIMIT), line(LIMIT + 1)], LIMIT);
        assert_eq!(model.selected_text(), "bold");
        let row = model.row_data(0).unwrap();
        assert_eq!((row.selected_from, row.selected_to), (0, 4));
        assert_eq!(model.row_data(1).unwrap().selected_from, -1);
        model.clear();
        assert_eq!((model.row_count(), model.columns()), (0, 0));
        assert_eq!(model.next(), LIMIT as u64 + 2);
        assert_eq!(model.selection(), (false, -1));
    }
}
