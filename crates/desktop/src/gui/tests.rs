use super::*;
use slint::{Model, Timer, TimerMode};
use std::{cell::RefCell, env, path::Path, rc::Rc, time::Instant};

use slint::{
    LogicalPosition,
    platform::{PointerEventButton, WindowEvent},
};

fn click(ui: &AppWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    for event in [
        WindowEvent::PointerMoved { position },
        WindowEvent::PointerPressed { position, button },
        WindowEvent::PointerReleased { position, button },
    ] {
        ui.window().dispatch_event(event);
    }
}

fn key(ui: &AppWindow, text: &str) {
    ui.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.into() });
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: text.into() });
}

fn capture(ui: &AppWindow, name: &str) {
    let frame = ui.window().take_snapshot().unwrap();
    let scale = env::var("SLINT_SCALE_FACTOR")
        .unwrap()
        .parse::<f32>()
        .unwrap();
    assert_eq!(scale, ui.window().scale_factor());
    let logical = ui.window().size().to_logical(scale);
    assert!((frame.width() as f32 - logical.width * scale).abs() < 1.);
    if matches!(name, "queue" | "narrow" | "compact") {
        assert_eq!((logical.width, logical.height), (560., 480.));
    }
    if name == "panels" {
        let w = frame.width() as usize;
        let row = &frame.as_slice()[w * 6..w * 7];
        assert_eq!(row[6], row[w - 7], "panels must align to opposite edges");
        assert_ne!(row[6], row[w / 2], "centre must remain clear");
        assert_eq!(ui.get_left_space(), 194.);
        assert_eq!(ui.get_right_space(), 266.);
    }
    let dir = env::var_os("LOCAL_UI_SCREENSHOTS").unwrap();
    let file = Path::new(&dir).join(format!("{name}.png"));
    image::save_buffer(
        file,
        frame.as_bytes(),
        frame.width(),
        frame.height(),
        image::ColorType::Rgba8,
    )
    .unwrap();
}
#[test]
#[ignore = "run only through scripts/test_jellyfin.py --temporary-server --ui"]
fn window_with_temporary_jellyfin() {
    let port = env::var("LOCAL_TEST_PORT").unwrap().parse::<u16>().unwrap();
    let ca = std::fs::read(env::var_os("LOCAL_TEST_CA").unwrap()).unwrap();
    let paths = Paths::under(env::var_os("LOCAL_TEST_DIR").unwrap().into()).unwrap();
    let settings = paths.load().unwrap();
    let restored = settings.account.is_some();
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("skia".into())
        .select()
        .unwrap();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1000., 700.));
    let weak = ui.as_weak();
    let timer = Timer::default();
    let mut step = if restored { 8 } else { 0 };
    let started = Instant::now();
    let outcome = Rc::new(RefCell::new(Err("unexpected close".to_string())));
    let result = outcome.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(450), move || {
        let Some(ui) = weak.upgrade() else { return };
        let p = ui.global::<Playback>();
        let style = ui.global::<Style>();
        if started.elapsed().as_secs() > 35 || !ui.get_error().is_empty() {
            *result.borrow_mut() = Err(format!("UI step {step}, {}", ui.get_error()));
            let _ = ui.hide();
            return;
        }
        match step {
            0 => {
                capture(&ui, "login");
                let size = ui.window().size().to_logical(ui.window().scale_factor());
                let (x, y) = (size.width / 2., size.height / 2.);
                click(&ui, x, y - 94.);
                key(&ui, "x");
                assert_eq!(ui.get_server(), "x");
                key(&ui, "\n");
                key(&ui, "z");
                assert_eq!(ui.get_user(), "z");
                style.set_theme(2);
                ui.set_server(format!("https://127.0.0.1:{port}").into());
                ui.set_user("fixture".into());
                ui.set_password(env::var("LOCAL_TEST_PASSWORD").unwrap().into());
                click(&ui, x, y + 137.);
                assert!(ui.get_password().is_empty());
            }
            1 if ui.get_signed_in() && ui.get_synced() => {
                assert!(!ui.get_nav() && !p.get_loaded() && ui.get_page() == 0);
                capture(&ui, "idle");
                p.invoke_command("volume".into(), 5.);
                let size = ui.window().size().to_logical(ui.window().scale_factor());
                click(&ui, size.width / 2., size.height / 2.);
            }
            2 if p.get_playing() && p.get_progress() > 0.01 && p.get_cover().size().width > 0 => {
                capture(&ui, "wave");
                assert!(p.get_details().contains("48000"));
                click(&ui, 30., 30.);
                assert!(ui.get_nav());
                p.invoke_toggle_queue();
            }
            3 if ui.get_upcoming().row_count() > 0 => {
                capture(&ui, "panels");
                click(&ui, 60., 120.);
                assert_eq!(ui.get_page(), 1);
            }
            4 if ui.get_tracks().row_count() >= 3 => {
                assert!(p.get_playing() && p.get_progress() > 0.1);
                capture(&ui, "tracks");
                ui.set_nav(false);
                ui.invoke_toggle_queue();
                ui.invoke_show_lyrics();
            }
            5 if ui.get_lyrics().row_count() >= 2 => {
                assert!(p.get_playing());
                capture(&ui, "lyrics");
                click(&ui, 70., 30.);
                assert_eq!(ui.get_page(), 1);
                ui.set_page(0);
                ui.invoke_browse(0);
                style.set_theme(1);
                let center = ui.window().size().to_logical(ui.window().scale_factor());
                let (x, y) = (center.width / 2., center.height / 2.);
                click(&ui, x + 77., y + 24.);
            }
            6 if p.get_liked() => {
                capture(&ui, "dark");
                p.invoke_command("toggle".into(), 0.);
            }
            7 if !p.get_playing() => {
                *result.borrow_mut() = Ok(());
                let _ = ui.hide();
                return;
            }
            8 if ui.get_signed_in()
                && ui.get_synced()
                && p.get_loaded()
                && p.get_progress() > 0.01 =>
            {
                assert!(
                    !p.get_playing() && !ui.get_nav() && !p.get_queue_open() && ui.get_page() == 0
                );
                capture(&ui, "restored");
                // Winit converts LogicalSize using monitor DPI, which can differ from SLINT_SCALE_FACTOR.
                let size = slint::LogicalSize::new(560., 480.);
                ui.window()
                    .set_size(size.to_physical(ui.window().scale_factor()));
                ui.set_nav(true);
            }
            9 => {
                capture(&ui, "narrow");
                ui.invoke_toggle_queue();
            }
            10 => {
                assert!(!ui.get_nav() && p.get_queue_open());
                capture(&ui, "queue");
                p.invoke_toggle_queue();
                ui.set_page(1);
                ui.invoke_browse(1);
            }
            11 if ui.get_tracks().row_count() >= 3 => {
                capture(&ui, "compact");
                ui.invoke_logout();
            }
            12 if !ui.get_signed_in() => {
                *result.borrow_mut() = Ok(());
                let _ = ui.hide();
                return;
            }
            _ => return,
        }
        step += 1;
    });
    launch(ui, paths, settings, Some(ca)).unwrap();
    outcome.borrow().as_ref().unwrap();
}
