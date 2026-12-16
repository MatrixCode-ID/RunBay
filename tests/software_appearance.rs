//! Offscreen checks of the appearance in Software rendering.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use runbay::{IconWindow, MainWindow, Theme};
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, PhysicalSize, Rgb8Pixel};

struct OffscreenPlatform(Rc<RefCell<Vec<Rc<MinimalSoftwareWindow>>>>);

impl Platform for OffscreenPlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        self.0.borrow_mut().push(window.clone());
        Ok(window)
    }
}

fn render(window: &MinimalSoftwareWindow, name: &str) -> Vec<Rgb8Pixel> {
    let size = window.size();
    let mut pixels = vec![Rgb8Pixel::default(); (size.width * size.height) as usize];
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.render(&mut pixels, size.width as usize);
    });
    if let Some(folder) = std::env::var_os("RUNBAY_GUI_ARTIFACT_DIR") {
        let folder = std::path::PathBuf::from(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let rgb: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
        let path = folder.join(format!("software-{name}.png"));
        let format = image::ColorType::Rgb8;
        image::save_buffer(path, &rgb, size.width, size.height, format).unwrap();
    }
    pixels
}

/// Lets time pass and counts the frames that the window asked for.
fn frames(window: &MinimalSoftwareWindow, time: Duration) -> Vec<Vec<Rgb8Pixel>> {
    let size = window.size();
    let mut frames = Vec::new();
    let end = std::time::Instant::now() + time;
    while std::time::Instant::now() < end {
        slint::platform::update_timers_and_animations();
        let mut pixels = vec![Rgb8Pixel::default(); (size.width * size.height) as usize];
        if window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, size.width as usize);
        }) {
            frames.push(pixels);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    frames
}

/// The pixels of a rectangle.
fn crop(pixels: &[Rgb8Pixel], width: usize, area: [usize; 4]) -> Vec<Vec<Rgb8Pixel>> {
    let [left, top, right, bottom] = area;
    (top..bottom)
        .map(|y| pixels[y * width + left..y * width + right].to_vec())
        .collect()
}

#[test]
fn software_mode_pulses_busy_icons_and_outlines_open_menus() {
    let windows = Rc::new(RefCell::new(Vec::new()));
    slint::platform::set_platform(Box::new(OffscreenPlatform(windows.clone()))).unwrap();

    // The status badge of the floating icon.
    let icon = IconWindow::new().unwrap();
    let icon_window = windows.borrow()[0].clone();
    icon.set_size(56.0);
    icon.show().unwrap();
    icon_window.set_size(PhysicalSize::new(56, 56));
    icon.set_status("running".into());
    render(&icon_window, "icon-running");

    for software in [false, true] {
        icon.global::<Theme>().set_software(software);
        icon.set_status_busy(false);
        frames(&icon_window, Duration::from_millis(150));
        let idle = frames(&icon_window, Duration::from_millis(400));
        assert!(
            idle.is_empty(),
            "software {software}: idle icons must not draw"
        );
    }

    icon.set_status_busy(true);
    let start = std::time::Instant::now();
    let pulse = frames(&icon_window, Duration::from_millis(1300));
    let limit = start.elapsed().as_millis() as usize / 100 + 2;
    assert!(
        (8..=limit).contains(&pulse.len()),
        "{} frames, at most {limit}",
        pulse.len()
    );
    let mut different = pulse.clone();
    different.sort_by_key(|f| f.iter().map(|p| [p.r, p.g, p.b]).collect::<Vec<_>>());
    different.dedup();
    assert!(
        different.len() >= 5,
        "the pulse must change the icon visibly"
    );

    // A hidden window keeps its state but stops the timer.
    icon.global::<Theme>().set_on_screen(false);
    frames(&icon_window, Duration::from_millis(150));
    assert!(frames(&icon_window, Duration::from_millis(400)).is_empty());
    icon.global::<Theme>().set_on_screen(true);
    assert!(!frames(&icon_window, Duration::from_millis(400)).is_empty());

    // Hardware keeps the continuous rotation.
    icon.global::<Theme>().set_software(false);
    assert!(frames(&icon_window, Duration::from_millis(500)).len() > 10);

    // The Theme selector in Settings.
    let full = MainWindow::new().unwrap();
    let full_window = windows.borrow()[1].clone();
    full.show().unwrap();
    full_window.set_size(PhysicalSize::new(1100, 900));
    full.invoke_set_theme(1);
    full.set_page("settings".into());
    full.global::<Theme>().set_software(true);
    frames(&full_window, Duration::from_millis(400));
    let arrow = [922, 178, 942, 202];
    let closed = crop(&render(&full_window, "menu-closed"), 1100, arrow);
    for event in [
        WindowEvent::PointerMoved {
            position: LogicalPosition::new(850.0, 190.0),
        },
        WindowEvent::PointerPressed {
            position: LogicalPosition::new(850.0, 190.0),
            button: PointerEventButton::Left,
        },
        WindowEvent::PointerReleased {
            position: LogicalPosition::new(850.0, 190.0),
            button: PointerEventButton::Left,
        },
    ] {
        full_window.dispatch_event(event);
    }
    frames(&full_window, Duration::from_millis(400));
    let pixels = render(&full_window, "menu-open");
    let open = crop(&pixels, 1100, arrow);
    assert_ne!(
        closed, open,
        "the arrow must point up while the menu is open"
    );
    let dark = |rows: &[Vec<Rgb8Pixel>]| -> Vec<usize> {
        rows.iter()
            .enumerate()
            .filter(|(_, row)| row.iter().any(|p| p.r < 140))
            .map(|(y, _)| y)
            .collect()
    };
    assert!(!dark(&open).is_empty(), "the arrow must stay visible");

    let outline = full.global::<Theme>().get_outline_variant();
    let outlined = (220..400)
        .filter(|y| {
            let p = pixels[y * 1100 + 753];
            (p.r, p.g, p.b) == (outline.red(), outline.green(), outline.blue())
        })
        .count();
    assert!(
        outlined > 60,
        "the open menu needs an outline, {outlined} pixels"
    );
    assert!(
        frames(&full_window, Duration::from_millis(400)).is_empty(),
        "an open menu must not animate"
    );
}
