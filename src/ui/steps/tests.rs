//! The step list of real pipeline runs, without a native window.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{LogicalPosition, PhysicalSize, Rgb8Pixel};

use super::*;
use crate::data::{ActionDef, ActionKind, ParallelGroup, Settings, Stage, Step};
use crate::runner::{Run, RunRequest, StartOutcome};
use crate::ui::modes::Surface;
use crate::{HistoryBridge, MainWindow, MiniBridge};

struct Offscreen(Rc<RefCell<Vec<Rc<MinimalSoftwareWindow>>>>);

impl Platform for Offscreen {
    fn create_window_adapter(
        &self,
    ) -> std::result::Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        self.0.borrow_mut().push(window.clone());
        Ok(window)
    }
}

/// Renders a window and stores the picture for a visual check.
fn render(window: &MinimalSoftwareWindow, name: &str) -> Vec<Rgb8Pixel> {
    let size = window.size();
    let mut pixels = vec![Rgb8Pixel::default(); (size.width * size.height) as usize];
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(140));
        slint::platform::update_timers_and_animations();
        window.request_redraw();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, size.width as usize);
        });
    }
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.artefacts/RunBay/gui/pipelines");
    std::fs::create_dir_all(&folder).unwrap();
    let bytes: Vec<_> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
    image::save_buffer(
        folder.join(format!("{name}.png")),
        &bytes,
        size.width,
        size.height,
        image::ColorType::Rgb8,
    )
    .unwrap();
    pixels
}

fn click(window: &MinimalSoftwareWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    window.dispatch_event(WindowEvent::PointerMoved { position });
    window.dispatch_event(WindowEvent::PointerPressed { position, button });
    window.dispatch_event(WindowEvent::PointerReleased { position, button });
}

fn press(window: &MinimalSoftwareWindow, key: Key) {
    let text: SharedString = key.into();
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
}

/// The first row whose pixels at `x` have the color of a selected entry.
fn selected_top(pixels: &[Rgb8Pixel], width: usize, x: usize, color: slint::Color) -> usize {
    (0..pixels.len() / width)
        .find(|y| {
            (*y..*y + 20).all(|y| {
                pixels
                    .get(y * width + x)
                    .is_some_and(|p| (p.r, p.g, p.b) == (color.red(), color.green(), color.blue()))
            })
        })
        .expect("the selected step is visible")
}

fn list(view: &StepsView) -> Vec<String> {
    view.rows
        .iter()
        .map(|row| {
            let indent = if row.nested { "  " } else { "" };
            format!("{indent}{} [{}] {}", row.name, row.detail, row.status)
                .trim_end()
                .to_owned()
        })
        .collect()
}

fn texts(model: ModelRc<crate::OutputRow>) -> Vec<String> {
    model.iter().map(|row| row.plain_text.to_string()).collect()
}

/// Build, then Test and Lint together, then a step that fails, one that is skipped, and one
/// that always runs. Test waits for `gate`.
fn pipeline(c: &Controller, gate: &Path) {
    let settings = Settings::default();
    let mut app = c.store().create_app("Alpha", &settings).unwrap();
    let store = c.store();
    store.write_script(&mut app, "build", "'built'").unwrap();
    let mut action = ActionDef::new(ActionKind::Pipeline, &settings);
    action.id = "check".into();
    action.name = "Check".into();
    let script = |id: &str, name: &str| Step {
        id: id.into(),
        name: Some(name.into()),
        script: Some(format!("actions/check.steps/{id}.ps1")),
        ..Step::default()
    };
    action.stages = vec![
        Stage::Step(Step {
            id: "build".into(),
            action: Some("build".into()),
            ..Step::default()
        }),
        Stage::Parallel(ParallelGroup {
            parallel: vec![script("test", "Test"), script("lint", "Lint")],
            fail_fast: false,
        }),
        Stage::Step(script("pack", "Pack")),
        Stage::Step(script("ship", "Ship")),
        Stage::Step(Step {
            always: true,
            ..script("report", "Report")
        }),
    ];
    app.actions.items.push(action);
    let wait = format!(
        "'test one'; while (-not (Test-Path '{}')) {{ Start-Sleep -Milliseconds 50 }}; 'test two'",
        gate.display()
    );
    for (id, text) in [
        ("test", wait.as_str()),
        ("lint", "'linted'"),
        ("pack", "'packing'; exit 3"),
        ("ship", "'shipped'"),
        ("report", "'reported'"),
    ] {
        store
            .write_step_script(&mut app, "check", id, text)
            .unwrap();
    }
    store.save_app(&app).unwrap();
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn start(c: &Controller) -> Run {
    match c.manager().start(RunRequest::ui("alpha", "check")).unwrap() {
        StartOutcome::Started(run) => run,
        _ => panic!("the pipeline starts"),
    }
}

#[test]
fn pipeline_steps_filter_the_output_live_and_from_history() {
    let windows = Rc::new(RefCell::new(Vec::new()));
    slint::platform::set_platform(Box::new(Offscreen(windows.clone()))).unwrap();
    let ui = MainWindow::new().unwrap();
    let window = windows.borrow()[0].clone();
    window.set_size(PhysicalSize::new(1200, 640));
    ui.invoke_set_theme(1);
    let folder = tempfile::tempdir().unwrap();
    let gate = folder.path().join("gate");
    let c = Controller::for_test(&ui, folder.path());
    ui.set_output(ModelRc::from(c.state.borrow().output.clone()));
    c.bind_output_bridge(ui.global());
    c.bind_history();
    ui.show().unwrap();
    pipeline(&c, &gate);
    c.reload_apps();
    let bridge = ui.global::<OutputBridge>();
    assert!(list(&bridge.get_full_steps()).is_empty());

    // While the group runs, the list shows its steps and the output of all of them.
    let run = start(&c);
    until("the running group", || {
        let steps = run.info().steps;
        steps[1].status == Some(RunStatus::Running)
            && steps[2].status == Some(RunStatus::Success)
            && run
                .step_lines(2)
                .1
                .iter()
                .any(|l| l.text.contains("test one"))
    });
    c.display(Some(run.id()));
    c.sync_clock();
    assert_eq!(
        list(&bridge.get_full_steps()),
        [
            "All steps [2/6: Test] running",
            "Build [Alpha › Build] success",
            "Parallel group [2 steps]",
            "  Test [Inline script] running",
            "  Lint [Inline script] success",
            "Pack [Inline script] pending",
            "Ship [Inline script] pending",
            "Report [Inline script] pending",
        ]
    );
    let all = texts(ui.get_output());
    assert!(all.iter().any(|line| line == "built"), "{all:?}");
    assert!(all.iter().any(|line| line == "[Test] test one"), "{all:?}");

    // Clicking a step shows only its lines; Up and Down skip the group header.
    let pixels = render(&window, "steps-live");
    let color = ui.global::<crate::Theme>().get_secondary_container();
    let top = selected_top(&pixels, 1200, 470, color);
    let row = |index: usize| (top + 22 + index * 44) as f32;
    let shown = || bridge.get_full_steps().selected;
    click(&window, 450.0, row(3));
    assert_eq!(shown(), 2);
    let only = |name: &str| {
        let lines = texts(ui.get_output());
        assert!(!lines.is_empty());
        for line in &lines {
            assert!(line.contains(name), "{line:?} is not from {name}");
        }
    };
    only("Test");
    press(&window, Key::DownArrow);
    assert_eq!(shown(), 3);
    only("Lint");
    press(&window, Key::UpArrow);
    press(&window, Key::UpArrow);
    assert_eq!(shown(), 1);
    press(&window, Key::Home);
    assert_eq!(shown(), 0);
    assert_eq!(texts(ui.get_output()), all);
    // The header of the group is not a step.
    click(&window, 450.0, row(2));
    assert_eq!(shown(), 0);

    // Lines of other steps do not reach the shown one, and no line is lost.
    c.select_step(false, 2);
    render(&window, "steps-live-filtered");
    std::fs::write(&gate, "").unwrap();
    assert!(run.wait(Duration::from_secs(60)));
    c.append_pending_lines(&run.id(), false);
    only("Test");
    assert!(
        texts(ui.get_output())
            .iter()
            .any(|line| line.contains("test two"))
    );
    c.append_pending_lines(&run.id(), false);
    let test_lines = texts(ui.get_output());
    c.reload_apps();
    c.refresh_header();
    let finished = [
        "All steps [6 steps · 1 failed · 1 skipped] failed",
        "Build [Alpha › Build] success",
        "Parallel group [2 steps]",
        "  Test [Inline script] success",
        "  Lint [Inline script] success",
        "Pack [Inline script] failed",
        "Ship [Inline script] skipped",
        "Report [Inline script] success",
    ];
    assert_eq!(list(&bridge.get_full_steps()), finished);
    c.select_step(false, 0);
    let all = texts(ui.get_output());
    render(&window, "steps-finished");
    // Another run without steps has no list, and its output uses the whole width.
    let build = match c.manager().start(RunRequest::ui("alpha", "build")).unwrap() {
        StartOutcome::Started(run) => run,
        _ => panic!("the build starts"),
    };
    assert!(build.wait(Duration::from_secs(60)));
    c.display(Some(build.id()));
    assert!(list(&bridge.get_full_steps()).is_empty());
    render(&window, "steps-none");

    // After a restart the entry in Action History opens the same list from the stored steps.
    let ui = MainWindow::new().unwrap();
    let window = windows.borrow().last().unwrap().clone();
    window.set_size(PhysicalSize::new(1400, 640));
    ui.invoke_set_theme(2);
    let c = Controller::for_test(&ui, folder.path());
    ui.set_output(ModelRc::from(c.state.borrow().output.clone()));
    c.bind_output_bridge(ui.global());
    c.bind_history();
    ui.show().unwrap();
    c.reload_apps();
    c.toggle_history();
    let history = ui.global::<HistoryBridge>();
    let entries: Vec<_> = history
        .get_rows()
        .iter()
        .map(|row| (row.title.to_string(), row.pipeline, row.steps.to_string()))
        .collect();
    assert_eq!(
        entries,
        [
            ("Alpha · Build".into(), false, String::new()),
            (
                "Alpha · Check".into(),
                true,
                "6 steps · 1 failed · 1 skipped".into()
            ),
        ]
    );
    history.invoke_open_run(run.id().into());
    let bridge = ui.global::<OutputBridge>();
    assert_eq!(list(&bridge.get_full_steps()), finished);
    assert_eq!(texts(ui.get_output()), all);
    bridge.invoke_select_step(false, 2);
    assert_eq!(texts(ui.get_output()), test_lines);
    bridge.invoke_select_step(false, 5);
    assert!(
        texts(ui.get_output())
            .iter()
            .all(|line| line.contains("Ship"))
    );
    render(&window, "steps-history");
    // A narrow window has a dropdown instead of the list.
    c.toggle_history();
    window.set_size(PhysicalSize::new(760, 640));
    render(&window, "steps-narrow");

    // Compact shows the dropdown above the output, inside its popup.
    assert!(c.ensure_window(Surface::Compact));
    let window = windows.borrow().last().unwrap().clone();
    let compact = c.modes.compact().unwrap();
    compact.show().unwrap();
    window.set_size(PhysicalSize::new(360, 420));
    c.refresh_nav();
    render(&window, "steps-compact-closed");
    c.open_output("alpha", &run.id());
    let mini = compact.global::<OutputBridge>();
    assert_eq!(list(&mini.get_popup_steps()), finished);
    click(&window, 360.0 - 33.0, 86.0);
    c.open_output("alpha", &run.id());
    let pixels = render(&window, "steps-compact");
    let outline = ui.global::<crate::Theme>().get_console_background();
    let console = selected_top(&pixels, 360, 180, outline) as f32;
    // The dropdown ends 8 px above the output.
    let center = console - 26.0;
    click(&window, 180.0, center);
    render(&window, "steps-compact-menu");
    press(&window, Key::DownArrow);
    press(&window, Key::Return);
    assert_eq!(mini.get_popup_steps().selected, 1);
    let lines = texts(compact.global::<MiniBridge>().get_output());
    assert!(lines.iter().any(|line| line == "built"));
    assert!(!lines.iter().any(|line| line.contains("Lint")));
    render(&window, "steps-compact-filtered");
    // The Full view keeps its own selection.
    assert_eq!(ui.global::<OutputBridge>().get_full_steps().selected, 5);
}

#[test]
fn an_update_changes_only_the_rows_that_differ() {
    let step = |name: &str, status| StepRecord {
        id: name.to_lowercase(),
        name: name.into(),
        status,
        ..StepRecord::default()
    };
    let shown = |steps: Vec<StepRecord>| Shown {
        steps: Arc::new(steps),
        status: "running",
        ..Shown::default()
    };
    let panel = StepPanel::default();
    let first = panel.update(&shown(vec![step("One", None), step("Two", None)]));
    assert_eq!(first.details.row_data(1).unwrap(), "Not started");
    let second = panel.update(&shown(vec![
        step("One", Some(RunStatus::Running)),
        step("Two", None),
    ]));
    // The same models mean that the view keeps its rows, focus, and scroll position.
    assert!(first == second);
    assert_eq!(second.rows.row_data(0).unwrap().detail, "1/2: One");
    assert_eq!(second.details.row_data(1).unwrap(), "Running");
    assert_eq!(panel.update(&Shown::default()).rows.row_count(), 0);
}
