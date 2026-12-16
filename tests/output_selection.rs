//! Offscreen checks that output selection follows the drawn text.

use std::cell::RefCell;
use std::rc::Rc;

use runbay::{AppRow, CompactWindow, MainWindow, MiniBridge, OutputBridge, OutputRow, Span};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, ModelRc, PhysicalSize, Rgb8Pixel, VecModel};

struct OffscreenPlatform(Rc<RefCell<Vec<Rc<MinimalSoftwareWindow>>>>);

impl Platform for OffscreenPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        self.0.borrow_mut().push(window.clone());
        Ok(window)
    }
}

/// Columns of the bold, colored span that starts every test line.
const PREFIX: usize = 12;
/// Columns of every test line.
const COLUMNS: usize = 220;

type SetRow = Box<dyn Fn(OutputRow)>;

/// One output view and the way to fill it.
struct View {
    name: &'static str,
    window: Rc<MinimalSoftwareWindow>,
    set_row: SetRow,
    /// Columns reported by the start and extend events of the view.
    events: Rc<RefCell<Vec<(String, i32)>>>,
}

/// Horizontal and vertical pixel bounds; right and bottom are exclusive.
#[derive(Clone, Copy, Debug)]
struct Bounds {
    left: f32,
    right: f32,
    middle: f32,
}

impl View {
    fn render(&self, row: OutputRow) -> Vec<Rgb8Pixel> {
        (self.set_row)(row);
        let size = self.window.size();
        let mut pixels = vec![Rgb8Pixel::default(); (size.width * size.height) as usize];
        self.window.request_redraw();
        // The first pass lays out a replaced row; the second draws its final place.
        for _ in 0..2 {
            slint::platform::update_timers_and_animations();
            self.window.request_redraw();
            self.window.draw_if_needed(|renderer| {
                renderer.render(&mut pixels, size.width as usize);
            });
        }
        if let Some(folder) = std::env::var_os("RUNBAY_GUI_ARTIFACT_DIR") {
            let folder = std::path::PathBuf::from(folder);
            std::fs::create_dir_all(&folder).unwrap();
            let rgb: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
            let path = folder.join(format!("selection-{}.png", self.name));
            let format = image::ColorType::Rgb8;
            image::save_buffer(path, &rgb, size.width, size.height, format).unwrap();
        }
        pixels
    }

    /// The pixels that change between two versions of the test line.
    fn changed(&self, a: OutputRow, b: OutputRow) -> Bounds {
        let width = self.window.size().width as usize;
        let (a, b) = (self.render(a), self.render(b));
        let points: Vec<_> = a
            .iter()
            .zip(&b)
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(i, _)| (i % width, i / width))
            .collect();
        assert!(!points.is_empty(), "{}: nothing was drawn", self.name);
        let xs = points.iter().map(|p| p.0);
        let ys = points.iter().map(|p| p.1);
        Bounds {
            left: xs.clone().min().unwrap() as f32,
            right: xs.max().unwrap() as f32 + 1.0,
            middle: (ys.clone().min().unwrap() + ys.max().unwrap() + 1) as f32 / 2.0,
        }
    }

    /// The highlight of a column range.
    fn highlight(&self, from: usize, to: usize) -> Bounds {
        let mut selected = line(&" ".repeat(COLUMNS), false);
        selected.selected_from = from as i32;
        selected.selected_to = to as i32;
        self.changed(line(&" ".repeat(COLUMNS), false), selected)
    }

    /// The drawn glyph at one column of the same line.
    fn glyph(&self, column: usize, bold: bool) -> Bounds {
        let mut text = " ".repeat(COLUMNS);
        text.replace_range(column..column + 1, "M");
        self.changed(line(&" ".repeat(COLUMNS), bold), line(&text, bold))
    }

    fn drag(&self, from: f32, to: f32, y: f32) -> (usize, usize) {
        let scale = self.window.scale_factor();
        let at = |x: f32| LogicalPosition::new(x / scale, y / scale);
        self.events.borrow_mut().clear();
        self.window.dispatch_event(WindowEvent::PointerPressed {
            position: at(from),
            button: PointerEventButton::Left,
        });
        self.window
            .dispatch_event(WindowEvent::PointerMoved { position: at(to) });
        self.window.dispatch_event(WindowEvent::PointerReleased {
            position: at(to),
            button: PointerEventButton::Left,
        });
        let events = self.events.borrow();
        let column = |kind: &str| {
            events
                .iter()
                .rev()
                .find(|(k, _)| k == kind)
                .unwrap_or_else(|| panic!("{}: no {kind} event", self.name))
                .1 as usize
        };
        (column("start"), column("extend"))
    }
}

/// A bold, colored span followed by one regular or bold span.
fn line(text: &str, bold: bool) -> OutputRow {
    let color = slint::Color::from_rgb_u8(20, 180, 90);
    OutputRow {
        plain_text: text.into(),
        selected_from: -1,
        selected_to: -1,
        spans: ModelRc::new(VecModel::from(vec![
            Span {
                text: text[..PREFIX].into(),
                color,
                dark_color: color,
                colored: true,
                bold: true,
                ..Span::default()
            },
            Span {
                text: text[PREFIX..].into(),
                column: PREFIX as i32,
                bold,
                ..Span::default()
            },
        ])),
        ..OutputRow::default()
    }
}

fn record(bridge: OutputBridge) -> Rc<RefCell<Vec<(String, i32)>>> {
    let events = Rc::new(RefCell::new(Vec::new()));
    let calls = events.clone();
    bridge.on_selection_event(move |_, kind, _, column, _| {
        calls.borrow_mut().push((kind.to_string(), column));
    });
    events
}

fn check(view: &View, scale: f32) {
    let name = format!("{} at {scale}", view.name);
    let origin = view.highlight(0, 1);
    for bold in [false, true] {
        // Comparing the same glyph at two columns cancels its side bearing.
        let first = view.glyph(PREFIX, bold);
        let last = view.glyph(PREFIX + 200, bold);
        let drawn = last.left - first.left;
        let measured =
            view.highlight(PREFIX + 200, COLUMNS).left - view.highlight(PREFIX, COLUMNS).left;
        assert!(
            (drawn - measured).abs() <= 1.0,
            "{name}, bold {bold}: 200 characters are {drawn} px wide but measured {measured} px"
        );
    }

    let text: String = (0..COLUMNS)
        .map(|i| (b'a' + (i % 26) as u8) as char)
        .collect();
    let bearing = view.glyph(0, false).left - origin.left;
    for (from, to) in [(PREFIX + 2, PREFIX + 10), (160, 185)] {
        let left = view.glyph(from, false).left - bearing;
        let right = view.glyph(to, false).left - bearing;
        let highlight = view.highlight(from, to);
        assert!(
            (highlight.left - left).abs() <= 1.0 && (highlight.right - right).abs() <= 1.0,
            "{name}: columns {from}..{to} are drawn at {left}..{right}, highlighted {highlight:?}"
        );
        view.render(line(&text, false));
        let (start, end) = view.drag(left + 2.0, right + 2.0, origin.middle);
        assert_eq!(
            text.get(start..end),
            text.get(from..to),
            "{name}: dragging over the drawn text must select exactly that text"
        );
    }
}

#[test]
fn selection_matches_the_drawn_text_in_full_and_popup_views() {
    let windows = Rc::new(RefCell::new(Vec::new()));
    slint::platform::set_platform(Box::new(OffscreenPlatform(windows.clone()))).unwrap();
    let newest = || windows.borrow().last().unwrap().clone();

    // The Icon popup has a fixed width and shows the same output card as Compact.
    let full = MainWindow::new().unwrap();
    let full_window = newest();
    let compact = CompactWindow::new().unwrap();
    let compact_window = newest();

    full.set_output_columns(COLUMNS as i32);
    let apps = ModelRc::new(VecModel::from(vec![AppRow {
        id: "preview".into(),
        name: "Preview".into(),
        initial: "P".into(),
        ..AppRow::default()
    }]));
    let bridge = compact.global::<MiniBridge>();
    bridge.set_apps(apps);
    bridge.set_output_columns(COLUMNS as i32);
    bridge.set_output_title("Preview".into());
    full.show().unwrap();
    compact.show().unwrap();

    let views = [
        View {
            name: "full",
            window: full_window,
            events: record(full.global::<OutputBridge>()),
            set_row: {
                let full = full.as_weak();
                Box::new(move |row| {
                    full.unwrap()
                        .set_output(ModelRc::new(VecModel::from(vec![row])));
                })
            },
        },
        View {
            name: "compact",
            window: compact_window,
            events: record(compact.global::<OutputBridge>()),
            set_row: {
                let compact = compact.as_weak();
                Box::new(move |row| {
                    compact
                        .unwrap()
                        .global::<MiniBridge>()
                        .set_output(ModelRc::new(VecModel::from(vec![row])));
                })
            },
        },
    ];
    for scale in [1.0, 1.25, 1.5] {
        for view in &views {
            // Wide enough to show every test column without scrolling.
            let width = if view.name == "full" { 2400.0 } else { 1900.0 };
            view.window.dispatch_event(WindowEvent::ScaleFactorChanged {
                scale_factor: scale,
            });
            view.window.set_size(PhysicalSize::new(
                (width * scale) as u32,
                (420.0 * scale) as u32,
            ));
            view.render(line(&" ".repeat(COLUMNS), false));
            if scale == 1.0 && view.name != "full" {
                // The message action of the app row opens the output popup.
                let position = LogicalPosition::new(width - 33.0, 86.0);
                for event in [
                    WindowEvent::PointerPressed {
                        position,
                        button: PointerEventButton::Left,
                    },
                    WindowEvent::PointerReleased {
                        position,
                        button: PointerEventButton::Left,
                    },
                ] {
                    view.window.dispatch_event(event);
                }
            }
            check(view, scale);
        }
    }
}
