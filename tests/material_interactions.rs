//! Exercises real filter and keyboard bindings without native windows or input.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use runbay::{
    ActionButton, ActionTreeBridge, ActionTreeRow, AppRow, CompactWindow, EditorBridge,
    HistoryBridge, HistoryRow, IconPopup, MainWindow, MiniBridge, SettingsBridge, Theme,
};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, Model, ModelRc, PhysicalSize, Rgb8Pixel, VecModel};

struct Offscreen(Rc<MinimalSoftwareWindow>);

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

fn render(window: &MinimalSoftwareWindow) -> Vec<Rgb8Pixel> {
    let mut pixels = vec![Rgb8Pixel::default(); 1100 * 736];
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, 1100);
    });
    pixels
}

fn snapshot(window: &MinimalSoftwareWindow, name: &str) -> Vec<Rgb8Pixel> {
    render(window);
    std::thread::sleep(std::time::Duration::from_millis(150));
    slint::platform::update_timers_and_animations();
    let pixels = render(window);
    let folder =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.artefacts/RunBay/gui/menus");
    std::fs::create_dir_all(&folder).unwrap();
    let bytes: Vec<_> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
    image::save_buffer(
        folder.join(format!("{name}.png")),
        &bytes,
        1100,
        736,
        image::ColorType::Rgb8,
    )
    .unwrap();
    pixels
}

fn click(window: &MinimalSoftwareWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    for event in [
        WindowEvent::PointerMoved { position },
        WindowEvent::PointerPressed {
            position,
            button: PointerEventButton::Left,
        },
        WindowEvent::PointerReleased {
            position,
            button: PointerEventButton::Left,
        },
    ] {
        window.dispatch_event(event);
    }
}

fn key(window: &MinimalSoftwareWindow, key: slint::platform::Key) {
    let text: slint::SharedString = key.into();
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
}

#[test]
fn grouped_more_centers_the_busy_indicator_in_all_modes() {
    struct Windows(Rc<RefCell<Vec<Rc<MinimalSoftwareWindow>>>>);
    impl Platform for Windows {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
            self.0.borrow_mut().push(window.clone());
            Ok(window)
        }
    }
    let windows = Rc::new(RefCell::new(Vec::new()));
    slint::platform::set_platform(Box::new(Windows(windows.clone()))).unwrap();
    let full = MainWindow::new().unwrap();
    let compact = CompactWindow::new().unwrap();
    let popup = IconPopup::new().unwrap();
    full.invoke_set_theme(1);
    compact.invoke_set_theme(1);
    popup.invoke_set_theme(1);
    let app = AppRow {
        id: "tree".into(),
        name: "Explorer".into(),
        initial: "E".into(),
        visible_folders: true,
        visible_entries: 2,
        tree: ModelRc::new(VecModel::from(vec![
            ActionTreeRow {
                key: "f:/Checks".into(),
                entry_type: "folder".into(),
                top_level: true,
                shown: true,
                expanded: true,
                count: 1,
                action: ActionButton {
                    name: "Checks".into(),
                    ..ActionButton::default()
                },
                ..ActionTreeRow::default()
            },
            ActionTreeRow {
                key: "a:verify".into(),
                entry_type: "action".into(),
                depth: 1,
                shown: true,
                action: ActionButton {
                    id: "verify".into(),
                    name: "Verification".into(),
                    icon_name: "build".into(),
                    status: "running".into(),
                    enabled: true,
                    busy: true,
                    ..ActionButton::default()
                },
                ..ActionTreeRow::default()
            },
        ])),
        ..AppRow::default()
    };
    let apps = ModelRc::new(VecModel::from(vec![app]));
    full.set_apps(apps.clone());
    compact.global::<MiniBridge>().set_apps(apps.clone());
    popup.global::<MiniBridge>().set_apps(apps);
    for (i, (name, bridge, theme, width, height, candidate_x, candidate_y)) in [
        (
            "full",
            full.global::<ActionTreeBridge>(),
            full.global::<Theme>(),
            1100,
            736,
            275,
            208,
        ),
        (
            "compact",
            compact.global::<ActionTreeBridge>(),
            compact.global::<Theme>(),
            360,
            420,
            290,
            80,
        ),
        (
            "icon",
            popup.global::<ActionTreeBridge>(),
            popup.global::<Theme>(),
            320,
            420,
            240,
            46,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        match name {
            "full" => full.show().unwrap(),
            "compact" => compact.show().unwrap(),
            _ => popup.show().unwrap(),
        }
        let window = windows.borrow()[i].clone();
        window.set_size(PhysicalSize::new(width, height));
        let did_open = Rc::new(Cell::new(None));
        let opened = did_open.clone();
        bridge.on_filter(move |_, _| opened.set(Some(true)));
        render(&window);
        let mut anchor = None;
        'find: for y in ((candidate_y - 16)..=candidate_y + 16).step_by(4) {
            for x in ((candidate_x - 24)..=candidate_x + 24).step_by(4) {
                click(&window, x as f32, y as f32);
                if did_open.get().is_some() {
                    anchor = Some(y as usize);
                    break 'find;
                }
            }
        }
        let y =
            anchor.unwrap_or_else(|| panic!("the {name} More button must open the action tree"));
        let pixels = snapshot(&window, &format!("more-tree-{name}"));
        let target = theme.get_primary();
        let spinner: Vec<_> = ((y + 40)..(y + 90))
            .filter(|row| {
                (40..width as usize).any(|x| {
                    let pixel = pixels[row * 1100 + x];
                    (pixel.r, pixel.g, pixel.b) == (target.red(), target.green(), target.blue())
                })
            })
            .collect();
        assert!(
            !spinner.is_empty(),
            "{name} More shows the busy icon in the action row"
        );
        let middle = (spinner[0] + spinner[spinner.len() - 1]) as f32 / 2.0;
        assert!(
            middle >= (y + 43) as f32 && middle <= (y + 88) as f32,
            "{name} spinner is centered in the action row"
        );
        match name {
            "full" => full.hide().unwrap(),
            "compact" => compact.hide().unwrap(),
            _ => popup.hide().unwrap(),
        }
    }
}

#[test]
fn action_tree_exposes_eyes_filter_separator_and_hidden_run_offscreen() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
    let full = MainWindow::new().unwrap();
    window.set_size(PhysicalSize::new(1100, 736));
    full.invoke_set_theme(1);
    full.show().unwrap();
    let folder = ActionTreeRow {
        top_level: true,
        shown: true,
        key: "f:/Checks".into(),
        entry_type: "folder".into(),
        eye: "mixed".into(),
        action: ActionButton {
            name: "Checks".into(),
            ..ActionButton::default()
        },
        ..ActionTreeRow::default()
    };
    let hidden = ActionTreeRow {
        depth: 1,
        shown: true,
        key: "a:once".into(),
        entry_type: "action".into(),
        eye: "hidden".into(),
        action: ActionButton {
            name: "One-off".into(),
            single_use: true,
            ..ActionButton::default()
        },
        ..ActionTreeRow::default()
    };
    full.set_page("editor".into());
    let editor = full.global::<EditorBridge>();
    editor.set_tree(ModelRc::new(VecModel::from(vec![folder.clone(), hidden])));
    let eyes = Rc::new(RefCell::new(Vec::new()));
    let events = eyes.clone();
    editor.on_tree_eye(move |key| events.borrow_mut().push(key));
    snapshot(&window, "tree-eye-states");
    click(&window, 350.0, 160.0);
    key(&window, slint::platform::Key::Space);
    assert_eq!(eyes.borrow().as_slice(), ["f:/Checks"]);

    editor.set_name("Example app".into());
    editor.set_working_directory(r"C:\src\example".into());
    editor.set_actions(ModelRc::new(VecModel::from(vec![runbay::EditorAction {
        kind: "build".into(),
        ..runbay::EditorAction::default()
    }])));
    editor.set_action_icon_options(ModelRc::new(VecModel::from(vec![
        "Default for action".into(),
    ])));
    editor.set_selected_entry_type("action".into());
    editor.set_action_name("Build Win64".into());
    editor.set_action_has_script_file(true);
    editor.set_script("Write-Host 'Build'\r\nWrite-Host 'Done'\r\n".into());
    editor.on_script_line_count(|script| script.split('\n').count() as i32);
    snapshot(&window, "app-editor-desktop");

    full.set_page("".into());
    let app = AppRow {
        id: "tree".into(),
        name: "Explorer".into(),
        initial: "E".into(),
        status: "running".into(),
        hidden_count: 1,
        hidden_run: "latest".into(),
        hidden_tooltip: "One-off".into(),
        hidden_runs: ModelRc::new(VecModel::from(vec![runbay::RunRow {
            title: "One-off".into(),
            single_use: true,
            ..runbay::RunRow::default()
        }])),
        bar_width: 8,
        actions: ModelRc::new(VecModel::from(vec![ActionButton {
            kind: "separator".into(),
            ..ActionButton::default()
        }])),
        tree: ModelRc::new(VecModel::from(vec![folder])),
        visible_folders: true,
        visible_entries: 15,
        ..AppRow::default()
    };
    let rows = Rc::new(VecModel::from(vec![app.clone()]));
    full.set_apps(ModelRc::from(rows.clone()));
    let clicked_run = Rc::new(RefCell::new(None));
    let target = clicked_run.clone();
    full.on_select_run(move |id| {
        target.borrow_mut().replace(id);
    });
    let pixels = snapshot(&window, "tree-card-separator-and-hidden-run");
    let outline = full.global::<Theme>().get_outline();
    assert!(
        (196..219).any(|y| (24..30).any(|x| {
            let p = pixels[y * 1100 + x];
            (p.r, p.g, p.b) == (outline.red(), outline.green(), outline.blue())
        })),
        "the root separator is visible"
    );
    click(&window, 230.0, 208.0);
    assert_eq!(clicked_run.borrow().as_deref(), Some("latest"));

    let filters = Rc::new(RefCell::new(Vec::new()));
    let changes = filters.clone();
    full.global::<ActionTreeBridge>()
        .on_filter(move |_, text| changes.borrow_mut().push(text));
    for count in [15, 16] {
        rows.set_row_data(
            0,
            AppRow {
                visible_entries: count,
                ..app.clone()
            },
        );
        filters.borrow_mut().clear();
        render(&window);
        click(&window, 198.0, 208.0);
        assert!(!filters.borrow().is_empty(), "More opened");
        snapshot(&window, &format!("tree-filter-{count}"));
        click(&window, 110.0, 240.0);
        window.dispatch_event(WindowEvent::KeyPressed { text: "h".into() });
        window.dispatch_event(WindowEvent::KeyReleased { text: "h".into() });
        assert_eq!(filters.borrow().iter().any(|text| text == "h"), count == 16);
        click(&window, 400.0, 235.0);
    }
}

#[test]
fn chips_keep_filter_indices_and_history_rows_support_keyboard_selection() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
    let full = MainWindow::new().unwrap();
    window.set_size(PhysicalSize::new(1100, 736));
    full.invoke_set_theme(1);
    full.set_history_open(true);
    let history = full.global::<HistoryBridge>();
    history.set_app_filters(ModelRc::new(VecModel::from(vec!["All apps".into()])));
    history.set_action_filters(ModelRc::new(VecModel::from(vec!["All actions".into()])));
    history.set_rows(ModelRc::new(VecModel::from(vec![
        HistoryRow {
            run_id: "first".into(),
            title: "First run".into(),
            status: "success".into(),
            ..HistoryRow::default()
        },
        HistoryRow {
            run_id: "second".into(),
            title: "Second run".into(),
            status: "failed".into(),
            ..HistoryRow::default()
        },
    ])));
    let opened = Rc::new(RefCell::new(Vec::new()));
    let calls = opened.clone();
    history.on_open_run(move |id| calls.borrow_mut().push(id.to_string()));
    full.show().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(400));
    slint::platform::update_timers_and_animations();
    snapshot(&window, "history-filters");

    // Status indices remain 1..4; each selected chip toggles back to 0.
    for (index, x) in [(1, 752.0), (2, 830.0), (3, 900.0), (4, 971.0)] {
        click(&window, x, 175.0);
        assert_eq!(history.get_status_filter(), index);
        render(&window);
        click(&window, x, 175.0);
        assert_eq!(history.get_status_filter(), 0);
        render(&window);
    }
    for (index, x) in [(1, 750.0), (2, 820.0)] {
        click(&window, x, 215.0);
        assert_eq!(history.get_source_filter(), index);
        render(&window);
        click(&window, x, 215.0);
        assert_eq!(history.get_source_filter(), 0);
        render(&window);
    }

    // Tab reaches the first History row; its inward secondary ring is visible.
    // Do not activate intermediate controls, including the dropdowns.
    let secondary = full.global::<Theme>().get_secondary();
    let mut reached_row = false;
    for _ in 0..50 {
        key(&window, slint::platform::Key::Tab);
        std::thread::sleep(std::time::Duration::from_millis(130));
        slint::platform::update_timers_and_animations();
        let pixels = render(&window);
        let ring_pixels = (240..284)
            .flat_map(|y| (724..1076).map(move |x| y * 1100 + x))
            .filter(|&i| {
                let p = pixels[i];
                (p.r, p.g, p.b) == (secondary.red(), secondary.green(), secondary.blue())
            })
            .count();
        if ring_pixels > 200 {
            reached_row = true;
            break;
        }
    }
    assert!(reached_row, "Tab must reach a visibly focused History row");
    key(&window, slint::platform::Key::Return);
    assert_eq!(opened.borrow().last().unwrap(), "first");
    key(&window, slint::platform::Key::DownArrow);
    assert_eq!(opened.borrow().last().unwrap(), "second");
    key(&window, slint::platform::Key::UpArrow);
    assert_eq!(opened.borrow().last().unwrap(), "first");
    key(&window, slint::platform::Key::Space);
    assert_eq!(opened.borrow().last().unwrap(), "first");

    // Exercise the actual Settings selector and saved-index callback through
    // pointer and keyboard input, with the popup rendered by the software backend.
    full.set_history_open(false);
    full.set_page("settings".into());
    let settings = full.global::<SettingsBridge>();
    settings.set_theme_index(0);
    let changed = Rc::new(Cell::new(0));
    let calls = changed.clone();
    settings.on_changed(move || calls.set(calls.get() + 1));
    snapshot(&window, "settings-light");
    click(&window, 820.0, 190.0);
    let pixels = snapshot(&window, "theme-menu-light");
    let selected_color = full.global::<Theme>().get_tertiary_container();
    assert!(
        pixels
            .iter()
            .filter(|p| (p.r, p.g, p.b)
                == (
                    selected_color.red(),
                    selected_color.green(),
                    selected_color.blue()
                ))
            .count()
            > 1000,
        "the open menu must visibly mark the current choice"
    );
    key(&window, slint::platform::Key::DownArrow);
    key(&window, slint::platform::Key::Escape);
    assert_eq!(
        settings.get_theme_index(),
        0,
        "Escape must cancel navigation"
    );
    assert_eq!(changed.get(), 0);
    click(&window, 820.0, 190.0);
    key(&window, slint::platform::Key::End);
    key(&window, slint::platform::Key::Return);
    assert_eq!(settings.get_theme_index(), 2);
    assert_eq!(changed.get(), 1);
    full.invoke_set_theme(2);
    click(&window, 820.0, 190.0);
    snapshot(&window, "theme-menu-dark");
    click(&window, 400.0, 60.0);
    assert_eq!(settings.get_theme_index(), 2, "outside click must cancel");
    assert_eq!(changed.get(), 1);

    full.set_page("".into());
    full.set_history_open(true);
    history.set_app_filters(ModelRc::new(VecModel::from(
        (0..20)
            .map(|i| format!("Application {i}").into())
            .collect::<Vec<_>>(),
    )));
    let filters_changed = Rc::new(Cell::new(0));
    let calls = filters_changed.clone();
    history.on_filters_changed(move || calls.set(calls.get() + 1));
    std::thread::sleep(std::time::Duration::from_millis(400));
    slint::platform::update_timers_and_animations();
    render(&window);
    click(&window, 780.0, 120.0);
    key(&window, slint::platform::Key::End);
    snapshot(&window, "long-menu-last-choice");
    key(&window, slint::platform::Key::Return);
    assert_eq!(
        history.get_app_filter(),
        19,
        "End must reveal the final row"
    );
    assert_eq!(filters_changed.get(), 1);
    // Keyboard selection restores focus to the same field, allowing reopening.
    key(&window, slint::platform::Key::Space);
    key(&window, slint::platform::Key::Home);
    key(&window, slint::platform::Key::Return);
    assert_eq!(history.get_app_filter(), 0);
    assert_eq!(filters_changed.get(), 2);

    full.set_history_open(false);
    full.invoke_set_theme(1);
    let actions = (0..10)
        .map(|i| ActionButton {
            id: format!("action-{i}").into(),
            name: format!("Action {i}").into(),
            enabled: i != 9,
            bar_offset: i * 36,
            ..ActionButton::default()
        })
        .collect::<Vec<_>>();
    full.set_apps(ModelRc::new(VecModel::from(vec![AppRow {
        id: "preview".into(),
        name: "Preview application".into(),
        initial: "P".into(),
        bar_width: 356,
        visible_entries: 10,
        tree: ModelRc::new(VecModel::from(
            actions
                .iter()
                .cloned()
                .map(|action| ActionTreeRow {
                    key: action.id.clone(),
                    top_level: true,
                    shown: true,
                    entry_type: "action".into(),
                    action,
                    ..ActionTreeRow::default()
                })
                .collect::<Vec<_>>(),
        )),
        actions: ModelRc::new(VecModel::from(actions)),
        ..AppRow::default()
    }])));
    let edits = Rc::new(Cell::new(0));
    let calls = edits.clone();
    full.on_edit_app(move |_| calls.set(calls.get() + 1));
    std::thread::sleep(std::time::Duration::from_millis(400));
    slint::platform::update_timers_and_animations();
    snapshot(&window, "app-menu-closed");
    click(&window, 270.0, 170.0);
    snapshot(&window, "app-menu-light");
    click(&window, 110.0, 202.0);
    snapshot(&window, "app-menu-after-edit");
    assert_eq!(edits.get(), 1, "app menu must retain its Edit action");
    let actions = Rc::new(RefCell::new(Vec::new()));
    let calls = actions.clone();
    full.on_run_action(move |_, id| calls.borrow_mut().push(id.to_string()));
    click(&window, 268.0, 208.0);
    snapshot(&window, "overflow-menu-light");
    click(&window, 110.0, 250.0);
    assert_eq!(actions.borrow().as_slice(), ["action-6"]);
    click(&window, 268.0, 208.0);
    click(&window, 110.0, 350.0);
    assert_eq!(
        actions.borrow().as_slice(),
        ["action-6"],
        "disabled actions must not run"
    );
}
