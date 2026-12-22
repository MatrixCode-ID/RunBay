//! Exercises real filter and keyboard bindings without native windows or input.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use runbay::{
    ActionButton, ActionTreeBridge, ActionTreeRow, AppRow, CompactWindow, EditorBridge,
    HistoryBridge, HistoryRow, HomeRow, IconPopup, MainWindow, MiniBridge, ProfileBridge,
    ProfileRow, SettingsBridge, Theme,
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
    full.set_home_rows(ModelRc::new(VecModel::from(vec![HomeRow::default()])));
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
            290,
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
    full.set_home_rows(ModelRc::new(VecModel::from(vec![HomeRow::default()])));
    full.set_apps(ModelRc::from(rows.clone()));
    let clicked_run = Rc::new(RefCell::new(None));
    let target = clicked_run.clone();
    full.on_select_run(move |id| {
        target.borrow_mut().replace(id);
    });
    let pixels = snapshot(&window, "tree-card-separator-and-hidden-run");
    let outline = full.global::<Theme>().get_outline();
    assert!(
        (278..301).any(|y| (24..30).any(|x| {
            let p = pixels[y * 1100 + x];
            (p.r, p.g, p.b) == (outline.red(), outline.green(), outline.blue())
        })),
        "the root separator is visible"
    );
    click(&window, 230.0, 290.0);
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
        click(&window, 198.0, 290.0);
        assert!(!filters.borrow().is_empty(), "More opened");
        snapshot(&window, &format!("tree-filter-{count}"));
        click(&window, 110.0, 322.0);
        window.dispatch_event(WindowEvent::KeyPressed { text: "h".into() });
        window.dispatch_event(WindowEvent::KeyReleased { text: "h".into() });
        assert_eq!(filters.borrow().iter().any(|text| text == "h"), count == 16);
        click(&window, 400.0, 317.0);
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
    full.set_home_rows(ModelRc::new(VecModel::from(vec![HomeRow::default()])));
    let edits = Rc::new(Cell::new(0));
    let calls = edits.clone();
    full.on_edit_app(move |_| calls.set(calls.get() + 1));
    std::thread::sleep(std::time::Duration::from_millis(400));
    slint::platform::update_timers_and_animations();
    snapshot(&window, "app-menu-closed");
    click(&window, 270.0, 252.0);
    snapshot(&window, "app-menu-light");
    click(&window, 110.0, 284.0);
    snapshot(&window, "app-menu-after-edit");
    assert_eq!(edits.get(), 1, "app menu must retain its Edit action");
    let actions = Rc::new(RefCell::new(Vec::new()));
    let calls = actions.clone();
    full.on_run_action(move |_, id| calls.borrow_mut().push(id.to_string()));
    click(&window, 268.0, 290.0);
    snapshot(&window, "overflow-menu-light");
    click(&window, 110.0, 332.0);
    assert_eq!(actions.borrow().as_slice(), ["action-6"]);
    click(&window, 268.0, 290.0);
    click(&window, 110.0, 432.0);
    assert_eq!(
        actions.borrow().as_slice(),
        ["action-6"],
        "disabled actions must not run"
    );
}

fn capture(
    window: &MinimalSoftwareWindow,
    width: usize,
    height: usize,
    name: &str,
) -> Vec<Rgb8Pixel> {
    slint::platform::update_timers_and_animations();
    let mut pixels = vec![Rgb8Pixel::default(); width * height];
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, width);
    });
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../.artefacts/RunBay/gui/app-group-navigator");
    std::fs::create_dir_all(&folder).unwrap();
    let rgb = pixels
        .iter()
        .flat_map(|p| [p.r, p.g, p.b])
        .collect::<Vec<_>>();
    image::save_buffer(
        folder.join(format!("{name}.png")),
        &rgb,
        width as u32,
        height as u32,
        image::ColorType::Rgb8,
    )
    .unwrap();
    pixels
}

fn scroll(window: &MinimalSoftwareWindow, x: f32, y: f32, delta_y: f32) {
    let position = LogicalPosition::new(x, y);
    window.dispatch_event(WindowEvent::PointerMoved { position });
    window.dispatch_event(WindowEvent::PointerScrolled {
        position,
        delta_x: 0.0,
        delta_y,
    });
}

fn input(window: &MinimalSoftwareWindow, text: &str) {
    window.dispatch_event(WindowEvent::KeyPressed { text: text.into() });
    window.dispatch_event(WindowEvent::KeyReleased { text: text.into() });
}

#[test]
fn home_navigator_scopes_wheel_and_find_shortcuts_offscreen() {
    use slint::platform::Key;
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
    let full = MainWindow::new().unwrap();
    window.set_size(PhysicalSize::new(1100, 736));
    full.invoke_set_theme(1);
    full.set_home_has_branches(true);
    let mut labels = vec![
        "All applications".into(),
        "A very long group name that must elide in the dropdown".into(),
    ];
    labels.extend((2..11).map(|i| format!("Group {i}").into()));
    full.set_home_group_labels(ModelRc::new(VecModel::from(labels)));
    full.set_home_group_indents(ModelRc::new(VecModel::from(vec![
        0, 0, 1, 2, 2, 1, 0, 1, 0, 0, 0,
    ])));
    full.set_home_group_counts(ModelRc::new(VecModel::from(
        (1..12).rev().collect::<Vec<_>>(),
    )));
    full.set_apps(ModelRc::new(VecModel::from(vec![AppRow {
        id: "example".into(),
        name: "Example app".into(),
        initial: "E".into(),
        description: "App description.\nAn additional line with a longer explanation of the app."
            .into(),
        actions: ModelRc::new(VecModel::from(vec![ActionButton {
            name: "Build".into(),
            description: "Build the application and start it when compilation succeeds. Restart the previous instance before opening the new one."
                .into(),
            icon_name: "build".into(),
            enabled: true,
            ..ActionButton::default()
        }])),
        bar_width: 32,
        ..AppRow::default()
    }])));
    let mut rows = vec![HomeRow::default()];
    rows.extend((0..18).map(|i| HomeRow {
        header: true,
        group_id: format!("g-{i}").into(),
        label: format!("Branch {i}").into(),
        expanded: true,
        depth: i % 3,
        ..HomeRow::default()
    }));
    full.set_home_rows(ModelRc::new(VecModel::from(rows)));
    let handle = full.as_weak();
    full.on_home_group_selected(move |index| {
        handle.unwrap().set_home_group_index(index);
    });
    full.show().unwrap();
    let initial = capture(&window, 1100, 736, "home-wide");
    click(&window, 26.0, 156.0);
    assert_eq!(full.get_home_group_index(), 10, "Previous wraps from All");
    click(&window, 290.0, 156.0);
    assert_eq!(full.get_home_group_index(), 0, "Next wraps to All");
    scroll(&window, 135.0, 156.0, -120.0);
    assert_eq!(
        full.get_home_group_index(),
        1,
        "scrolling down over the dropdown picks Next"
    );
    scroll(&window, 135.0, 156.0, 120.0);
    assert_eq!(
        full.get_home_group_index(),
        0,
        "scrolling up over the dropdown picks Previous"
    );
    scroll(&window, 135.0, 156.0, -120.0);
    scroll(&window, 135.0, 450.0, -380.0);
    assert_eq!(
        full.get_home_group_index(),
        1,
        "list wheel leaves selection intact"
    );
    let scrolled = capture(&window, 1100, 736, "home-list-scrolled");
    assert_ne!(
        initial[230 * 1100..400 * 1100],
        scrolled[230 * 1100..400 * 1100]
    );

    click(&window, 145.0, 156.0);
    assert!(full.get_home_group_popup_open());
    capture(&window, 1100, 736, "home-dropdown");
    scroll(&window, 145.0, 156.0, -120.0);
    scroll(&window, 145.0, 300.0, -500.0);
    assert_eq!(
        full.get_home_group_index(),
        1,
        "wheel never changes selection while open"
    );
    capture(&window, 1100, 736, "home-dropdown-scrolled");
    click(&window, 145.0, 356.0);
    assert!(
        full.get_home_group_index() > 5,
        "wheel exposes options beyond the first page"
    );
    assert!(!full.get_home_group_popup_open());

    let control: slint::SharedString = Key::Control.into();
    window.dispatch_event(WindowEvent::KeyPressed {
        text: control.clone(),
    });
    input(&window, "f");
    window.dispatch_event(WindowEvent::KeyReleased { text: control });
    input(&window, "n");
    assert_eq!(full.get_home_query(), "n", "Ctrl+F focuses Find");
    scroll(&window, 135.0, 156.0, -120.0);
    assert_eq!(
        full.get_home_query(),
        "n",
        "group navigation keeps Find text"
    );
    key(&window, Key::Escape);
    assert_eq!(full.get_home_query(), "", "Escape clears the focused field");

    window.set_size(PhysicalSize::new(640, 560));
    full.set_home_group_index(1);
    capture(&window, 640, 560, "home-narrow-long-label");
    let hover = |x, y, name: &str| {
        window.dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(x, y),
        });
        std::thread::sleep(std::time::Duration::from_millis(750));
        capture(&window, 640, 560, name)
    };
    let app_tooltip = hover(105.0, 254.0, "app-description");
    let inverse = full.global::<Theme>().get_inverse_surface();
    assert!(
        app_tooltip
            .iter()
            .any(|p| (p.r, p.g, p.b) == (inverse.red(), inverse.green(), inverse.blue())),
        "tooltip appears on the app name"
    );

    for (theme, scheme) in [(1, "light"), (2, "dark")] {
        full.invoke_set_theme(theme);
        let before = hover(500.0, 240.0, &format!("before-action-tooltip-{scheme}"));
        let pixels = hover(39.0, 290.0, &format!("action-description-{scheme}"));
        let inverse = full.global::<Theme>().get_inverse_surface();
        let tooltip_rows = 316 * 640..400 * 640;
        assert!(
            pixels[tooltip_rows.clone()]
                .iter()
                .any(|p| (p.r, p.g, p.b) == (inverse.red(), inverse.green(), inverse.blue())),
            "action tooltip uses the inverse surface in {scheme} mode"
        );
        for index in tooltip_rows
            .clone()
            .filter(|index| !(39..379).contains(&(index % 640)))
        {
            assert_eq!(
                pixels[index], before[index],
                "extra tooltip frame in {scheme} mode"
            );
        }
        let after = hover(500.0, 240.0, &format!("after-action-tooltip-{scheme}"));
        assert_eq!(&after[tooltip_rows.clone()], &before[tooltip_rows]);
    }
}

#[test]
fn settings_defaults_and_profile_startup_render_in_both_themes_offscreen() {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
    let full = MainWindow::new().unwrap();
    full.set_page("settings".into());
    let settings = full.global::<SettingsBridge>();
    settings.set_retention_build(1);
    settings.set_retention_run(0);
    settings.set_retention_build_run(2);
    settings.set_retention_custom(1);
    settings.set_retention_pipeline(1);
    settings.set_count_build("50".into());
    settings.set_count_custom("25".into());
    settings.set_single_use_history("50".into());
    settings.set_autostart(true);
    let profiles = full.global::<ProfileBridge>();
    profiles.set_names(ModelRc::new(VecModel::from(vec![
        "Default".into(),
        "Workspace".into(),
    ])));
    profiles.set_startup_mode(1);
    profiles.set_startup_index(1);
    full.show().unwrap();
    for (theme, scheme) in [(1, "light"), (2, "dark")] {
        full.invoke_set_theme(theme);
        for (width, size) in [(1100, "wide"), (640, "narrow")] {
            window.set_size(PhysicalSize::new(width, 736));
            render(&window);
            click(&window, 100.0, 224.0);
            let pixels = capture(
                &window,
                width as usize,
                736,
                &format!("settings-action-{scheme}-{size}"),
            );
            let leading = if width == 640 { (245, 194) } else { (253, 174) };
            let icon = pixels[leading.1 * width as usize + leading.0];
            let tonal = full.global::<Theme>().get_secondary_container();
            assert_eq!(
                (icon.r, icon.g, icon.b),
                (tonal.red(), tonal.green(), tonal.blue())
            );

            click(&window, 100.0, 184.0);
            let pixels = capture(
                &window,
                width as usize,
                736,
                &format!("settings-data-{scheme}-{size}"),
            );
            let (startup, edge) = if width == 640 { (245, 226) } else { (189, 950) };
            let primary = full.global::<Theme>().get_primary();
            let pixel = pixels[startup * width as usize + edge];
            assert_eq!(
                (pixel.r, pixel.g, pixel.b),
                (primary.red(), primary.green(), primary.blue())
            );
            assert_eq!(profiles.get_startup_mode(), 1);
            assert_eq!(profiles.get_startup_index(), 1);
        }
    }

    use slint::platform::Key;
    full.set_page("".into());
    full.set_page("settings".into());
    render(&window);
    click(&window, 100.0, 224.0);
    render(&window);
    for _ in 0..45 {
        key(&window, Key::Tab);
        // Let the focus callback scroll the field into view before sending text.
        slint::platform::update_timers_and_animations();
        render(&window);
        input(&window, "7");
        if settings.get_single_use_history() != "50" {
            break;
        }
    }
    let frame = capture(
        &window,
        640,
        736,
        "settings-action-dark-narrow-focused-final-row",
    );
    assert_ne!(
        settings.get_count_build(),
        "50",
        "Tab reaches Build's Last N count"
    );
    assert_eq!(settings.get_count_run(), "", "Off has no count field");
    assert_eq!(
        settings.get_count_build_run(),
        "",
        "Forever has no count field"
    );
    assert_ne!(
        settings.get_count_custom(),
        "25",
        "Tab reaches Custom's Last N count"
    );
    assert_ne!(
        settings.get_single_use_history(),
        "50",
        "Tab reaches the final numeric field"
    );
    let primary = full.global::<Theme>().get_primary();
    assert!(
        (260..695).any(|y| {
            let pixel = frame[y * 640 + 239];
            (pixel.r, pixel.g, pixel.b) == (primary.red(), primary.green(), primary.blue())
        }),
        "the focused field is revealed above the footer"
    );
}

#[test]
fn profile_editor_expands_fields_and_preserves_description_line_breaks() {
    use slint::platform::Key;

    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(window.clone()))).unwrap();
    let full = MainWindow::new().unwrap();
    full.invoke_set_theme(1);
    full.set_page("settings".into());
    let profiles = full.global::<ProfileBridge>();
    profiles.set_category(3);
    full.show().unwrap();

    for (form, width, x) in [("edit", 1100, 550), ("add", 640, 530)] {
        profiles.set_form(form.into());
        profiles.set_form_name("".into());
        profiles.set_form_description("".into());
        profiles.set_form_folder("".into());
        window.set_size(PhysicalSize::new(width as u32, 736));
        let frame = capture(&window, width, 736, &format!("profiles-form-{form}"));
        let outline = full.global::<Theme>().get_outline();
        let top = (130..340)
            .find(|y| {
                let pixel = frame[y * width + x];
                (pixel.r, pixel.g, pixel.b) == (outline.red(), outline.green(), outline.blue())
            })
            .expect("the name field extends across the form");
        click(&window, x as f32, (top + 18) as f32);
        input(&window, "Workspace");
        assert_eq!(profiles.get_form_name(), "Workspace");

        key(&window, Key::Tab);
        input(&window, "First line");
        key(&window, Key::Return);
        input(&window, "Second line");
        assert_eq!(profiles.get_form_description(), "First line\nSecond line");

        key(&window, Key::Tab);
        input(&window, r"C:\src\workspace");
        assert_eq!(profiles.get_form_folder(), r"C:\src\workspace");
        capture(&window, width, 736, &format!("profiles-form-{form}-filled"));
    }
}

#[test]
fn profiles_render_in_all_modes_with_keyboard_recovery_and_confirmation() {
    use slint::platform::Key;

    struct ProfileWindows(Rc<RefCell<Vec<Rc<MinimalSoftwareWindow>>>>);
    impl Platform for ProfileWindows {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
            self.0.borrow_mut().push(window.clone());
            Ok(window)
        }
    }
    let windows = Rc::new(RefCell::new(Vec::new()));
    slint::platform::set_platform(Box::new(ProfileWindows(windows.clone()))).unwrap();
    let full = MainWindow::new().unwrap();
    let compact = CompactWindow::new().unwrap();
    let icon = IconPopup::new().unwrap();
    full.show().unwrap();
    compact.show().unwrap();
    icon.show().unwrap();
    let full_window = windows.borrow()[0].clone();
    let compact_window = windows.borrow()[1].clone();
    let icon_window = windows.borrow()[2].clone();
    full_window.set_size(PhysicalSize::new(1100, 736));
    compact_window.set_size(PhysicalSize::new(360, 580));
    icon_window.set_size(PhysicalSize::new(320, 420));

    let choices: Vec<slint::SharedString> = (0..12)
        .map(|i| {
            format!("Profile {i} with a long display name for a separate project checkout").into()
        })
        .collect();
    let mut entries = choices.clone();
    entries.extend([
        "Reload profile".into(),
        "Manage profiles…".into(),
        "Add profile…".into(),
    ]);
    let mut details = vec![slint::SharedString::default(); entries.len()];
    details[7] = "Startup default".into();
    let clicked = Rc::new(Cell::new(-1));
    for bridge in [
        full.global::<ProfileBridge>(),
        compact.global::<ProfileBridge>(),
        icon.global::<ProfileBridge>(),
    ] {
        bridge.set_names(ModelRc::new(VecModel::from(choices.clone())));
        bridge.set_menu_labels(ModelRc::new(VecModel::from(entries.clone())));
        bridge.set_menu_details(ModelRc::new(VecModel::from(details.clone())));
        bridge.set_active_index(7);
        bridge.set_active_name(choices[7].clone());
        let clicked = clicked.clone();
        bridge.on_menu(move |index| clicked.set(index));
    }
    for (mode, scheme) in [(1, "light"), (2, "dark")] {
        full.invoke_set_theme(mode);
        compact.invoke_set_theme(mode);
        icon.invoke_set_theme(mode);
        capture(&full_window, 1100, 736, &format!("profiles-full-{scheme}"));
        full.invoke_show_profile_menu();
        assert!(full.get_profile_menu_open());
        capture(
            &full_window,
            1100,
            736,
            &format!("profiles-full-menu-{scheme}"),
        );
        key(&full_window, Key::End);
        key(&full_window, Key::Return);
        assert_eq!(clicked.get(), 14);
        assert!(!full.get_profile_menu_open());

        capture(
            &compact_window,
            360,
            580,
            &format!("profiles-compact-{scheme}"),
        );
        compact.invoke_show_profile_menu();
        assert!(compact.get_profile_menu_open());
        capture(
            &compact_window,
            360,
            580,
            &format!("profiles-compact-menu-{scheme}"),
        );
        key(&compact_window, Key::Home);
        key(&compact_window, Key::Return);
        assert_eq!(clicked.get(), 0);

        icon.set_view("menu".into());
        icon_window.set_size(PhysicalSize::new(250, icon.get_popup_height() as u32));
        capture(
            &icon_window,
            250,
            icon.get_popup_height() as usize,
            &format!("profiles-icon-context-{scheme}"),
        );
        let routed = Rc::new(Cell::new(false));
        let action = routed.clone();
        icon.on_menu_action(move |id| action.set(id == "profiles"));
        click(&icon_window, 65.0, 103.0);
        assert!(routed.get(), "context menu exposes Profiles");
        icon.set_view("apps".into());
        icon_window.set_size(PhysicalSize::new(320, 420));
        capture(
            &icon_window,
            320,
            420,
            &format!("profiles-icon-apps-{scheme}"),
        );
        icon.invoke_show_profile_menu();
        assert!(icon.get_profile_menu_open());
        capture(
            &icon_window,
            320,
            420,
            &format!("profiles-icon-menu-{scheme}"),
        );
        key(&icon_window, Key::Escape);
        assert!(!icon.get_profile_menu_open());
    }

    let bridge = full.global::<ProfileBridge>();
    bridge.set_category(3);
    bridge.set_opened(false);
    bridge.set_error(
        "Cannot open the selected profile. Locate its folder or select another profile.".into(),
    );
    bridge.set_rows(ModelRc::new(VecModel::from(vec![ProfileRow {
        id: "work".into(),
        name: "Work".into(),
        description: "Example profile".into(),
        folder: r"C:\src\work".into(),
        error: "The folder is unavailable.".into(),
        operations: ModelRc::new(VecModel::from(vec!["Locate folder".into()])),
        ..ProfileRow::default()
    }])));
    full.set_page("settings".into());
    capture(&full_window, 1100, 736, "profiles-recovery");
    bridge.set_dialog("remove".into());
    bridge.set_dialog_message("Example profile\nC:\\src\\work".into());
    bridge.set_dialog_action("Unregister".into());
    capture(&full_window, 1100, 736, "profiles-removal-confirmation");
    assert!(!bridge.get_delete_folder());
}
