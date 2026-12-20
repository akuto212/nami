mod bench;
mod media;
mod window;
use super::*;
use slint::{Model, Timer, TimerMode};
use std::{cell::RefCell, env, path::Path, rc::Rc, time::Instant};

use slint::{
    LogicalPosition,
    platform::{PointerEventButton, WindowEvent},
};

#[test]
fn paused_seek_matches_the_lyric_millisecond() {
    assert!(at_or_after(1.999994, 2.0));
    assert!(!at_or_after(1.999, 2.0));
    assert!(!at_or_after(2.0, -1.0));
    assert_eq!(clock(1.999994), "0:02");
    assert_eq!(clock(1.999), "0:01");
}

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

fn ctrl(ui: &AppWindow, text: &str) {
    let control = slint::SharedString::from(slint::platform::Key::Control);
    ui.window().dispatch_event(WindowEvent::KeyPressed {
        text: control.clone(),
    });
    key(ui, text);
    ui.window()
        .dispatch_event(WindowEvent::KeyReleased { text: control });
}

fn capture(ui: &AppWindow, name: &str) {
    let style = ui.global::<Style>();
    let original = style.get_theme();
    let dark = style.get_dark();
    let sample = save_frame(ui, name);
    if !cfg!(debug_assertions) && env::var("SLINT_SCALE_FACTOR").unwrap() == "1" {
        style.set_theme(if dark { 2 } else { 1 });
        let alternate = save_frame(
            ui,
            &format!("{name}-{}", if dark { "light" } else { "dark" }),
        );
        style.set_theme(original);
        assert!(
            sample.abs_diff(alternate) > 80,
            "theme must change the background of {name}"
        );
    }
}
fn save_frame(ui: &AppWindow, name: &str) -> u8 {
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
    if cfg!(debug_assertions) && !name.ends_with("seek") {
        return frame.as_bytes()[0];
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
    frame.as_bytes()[0]
}
#[test]
#[ignore = "run only through scripts/test_jellyfin.py --temporary-server --ui"]
fn window_with_temporary_jellyfin() {
    let port = env::var("LOCAL_TEST_PORT").unwrap().parse::<u16>().unwrap();
    let ca = std::fs::read(env::var_os("LOCAL_TEST_CA").unwrap()).unwrap();
    let paths = Paths::under(env::var_os("LOCAL_TEST_DIR").unwrap().into()).unwrap();
    let settings = paths.load().unwrap();
    let restored = settings.account.is_some();
    let saved = settings.geometry;
    assert_eq!(restored, saved.is_some());
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("skia".into())
        .select()
        .unwrap();
    let ui = AppWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1000., 700.));
    let weak = ui.as_weak();
    let timer = Timer::default();
    let offline = env::var_os("LOCAL_TEST_OFFLINE").is_some();
    let mut step = if offline {
        90
    } else if restored {
        8
    } else {
        0
    };
    let mut initial_title = slint::SharedString::default();
    let folder = std::path::PathBuf::from(env::var_os("LOCAL_TEST_DIR").unwrap());
    let mut first_queued = slint::SharedString::default();
    let started = Instant::now();
    let mut other = LibraryRow::default();
    let mut original = slint::SharedString::default();
    let mut reads = 0;
    let mut media_job = None;
    let mut paused_at = 0.;
    let read_count = || library::CATALOG_READS.load(std::sync::atomic::Ordering::Relaxed);
    let outcome = Rc::new(RefCell::new(Err("unexpected close".to_string())));
    let result = outcome.clone();
    let mut listener = None;
    let exit_started = Rc::new(RefCell::new(None));
    let closing = exit_started.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(450), move || {
        let Some(ui) = weak.upgrade() else { return };
        let p = ui.global::<Playback>();
        let style = ui.global::<Style>();
        let lib = ui.global::<Library>();
        let ready = |page| ui.get_page() == page && !lib.get_loading() && lib.get_count() > 0;
        let action = |name: &str| lib.invoke_action(name.into(), lib.get_heading());
        if started.elapsed().as_secs() > 65 || (!offline && !ui.get_error().is_empty()) {
            *result.borrow_mut() = Err(format!(
                "UI step {step}, page={}, count={}, liked={}, {}",
                ui.get_page(),
                lib.get_count(),
                p.get_liked(),
                ui.get_error()
            ));
            let _ = ui.hide();
            return;
        }
        match step {
            90 if ui.get_signed_in()
                && !ui.global::<Prefs>().get_syncing()
                && !ui.get_error().is_empty() =>
            {
                assert!(!ui.get_synced() && !p.get_playing());
                ui.invoke_browse(1);
            }
            91 if ready(1) => {
                assert_eq!(lib.get_count(), 3);
                assert!(
                    lib.get_rows()
                        .iter()
                        .all(|row| row.title.starts_with("Песня "))
                );
                assert!(!p.get_playing());
                capture(&ui, "offline-catalog");
                *result.borrow_mut() = Ok(());
                ui.window().dispatch_event(WindowEvent::CloseRequested);
                return;
            }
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
                ctrl(&ui, "b");
                assert!(ui.get_nav());
                ctrl(&ui, "q");
                assert!(p.get_queue_open());
            }
            3 if ui.get_upcoming().row_count() > 0
                && ui.get_left_space() == 194.
                && ui.get_right_space() == 266. =>
            {
                capture(&ui, "panels");
                click(&ui, 60., 120.);
                assert_eq!(ui.get_page(), 1);
            }
            4 if ui.global::<Library>().get_rows().row_count() >= 3 => {
                assert!(p.get_playing() && p.get_progress() > 0.1);
                capture(&ui, "tracks");
                key(
                    &ui,
                    &slint::SharedString::from(slint::platform::Key::Escape),
                );
                assert!(ui.get_nav() && !p.get_queue_open());
                key(
                    &ui,
                    &slint::SharedString::from(slint::platform::Key::Escape),
                );
                assert!(!ui.get_nav());
                ctrl(&ui, "l");
            }
            5 if ui.get_lyrics().row_count() >= 2 => {
                assert!(p.get_playing());
                capture(&ui, "lyrics");
                click(&ui, 70., 30.);
                ui.set_page(0);
                ui.invoke_browse(0);
                style.set_theme(1);
                let center = ui.window().size().to_logical(ui.window().scale_factor());
                let (x, y) = (center.width / 2., center.height / 2.);
                click(&ui, x + 77., y + 24.);
            }
            6 if p.get_liked() => {
                capture(&ui, "dark");
                key(&ui, " ");
            }
            7 if !p.get_playing() => {
                *result.borrow_mut() = Ok(());
                ui.window().dispatch_event(WindowEvent::CloseRequested);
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
                assert_eq!(platform::geometry(platform::hwnd(&ui).unwrap()), saved);
                capture(&ui, "restored");
                paused_at = p.get_seconds();
                ui.window().set_minimized(true);
                media_job = Some(media::check(p.get_title().to_string()));
                step = 80;
                return;
            }
            80 if media_job
                .as_ref()
                .is_some_and(std::thread::JoinHandle::is_finished)
                && !p.get_playing() =>
            {
                if media_job.take().unwrap().join().is_err()
                    || p.get_seconds() <= paused_at
                    || !ui.window().is_minimized()
                {
                    *result.borrow_mut() = Err("SMTC playback while minimized failed".into());
                    let _ = ui.hide();
                    return;
                }
                ui.window().set_minimized(false);
                initial_title = p.get_title();
                ctrl(
                    &ui,
                    &slint::SharedString::from(slint::platform::Key::RightArrow),
                );
            }
            81 if p.get_title() != initial_title => {
                assert!(!p.get_playing());
                ctrl(
                    &ui,
                    &slint::SharedString::from(slint::platform::Key::LeftArrow),
                );
            }
            82 if p.get_title() == initial_title => {
                assert!(!p.get_playing());
                step = 8;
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
            10 if ui.get_upcoming().row_count() == 2 => {
                assert!(!ui.get_nav() && p.get_queue_open());
                capture(&ui, "queue");
                first_queued = ui.get_upcoming().row_data(0).unwrap().key;
                let button = PointerEventButton::Left;
                let a = LogicalPosition::new(322., 140.);
                let b = LogicalPosition::new(322., 190.);
                for event in [
                    WindowEvent::PointerMoved { position: a },
                    WindowEvent::PointerPressed {
                        position: a,
                        button,
                    },
                    WindowEvent::PointerMoved { position: b },
                    WindowEvent::PointerReleased {
                        position: b,
                        button,
                    },
                ] {
                    ui.window().dispatch_event(event);
                }
                step = 101;
                return;
            }
            101 if ui
                .get_upcoming()
                .row_data(1)
                .is_some_and(|r| r.key == first_queued) =>
            {
                click(&ui, 322., 190.);
                key(
                    &ui,
                    &slint::SharedString::from(slint::platform::Key::UpArrow),
                );
                step = 102;
                return;
            }
            102 if ui
                .get_upcoming()
                .row_data(0)
                .is_some_and(|r| r.key == first_queued) =>
            {
                click(&ui, 322., 190.);
                key(
                    &ui,
                    &slint::SharedString::from(slint::platform::Key::Delete),
                );
                step = 103;
                return;
            }
            103 if ui.get_upcoming().row_count() == 1 => {
                step = 10;
                p.invoke_toggle_queue();
                ui.set_page(1);
                ui.invoke_browse(1);
            }
            11 if ui.global::<Library>().get_rows().row_count() >= 3 => {
                capture(&ui, "compact");
                ui.window().set_size(
                    slint::LogicalSize::new(960., 680.).to_physical(ui.window().scale_factor()),
                );
                ui.invoke_browse(3);
            }
            12 if ready(3) => {
                capture(&ui, "albums");
                assert!(lib.get_grid());
                action("view");
            }
            13 if ready(3) && !lib.get_grid() => {
                capture(&ui, "album-list");
                click(&ui, 86., 133.);
            }
            14 if ready(9) => {
                capture(&ui, "album");
                assert_eq!(lib.get_count(), 3);
                action("back");
            }
            15 if ready(3) => {
                assert!(!lib.get_grid());
                ui.invoke_browse(4);
            }
            16 if ready(4) => {
                capture(&ui, "artists");
                assert!(lib.get_grid());
                click(&ui, 82., 155.);
            }
            17 if ready(10) => {
                capture(&ui, "artist");
                ctrl(&ui, "f");
            }
            18 if ui.get_page() == 7 => {
                click(&ui, 60., 75.);
                key(&ui, "Несуществующая");
                key(&ui, " ");
                assert!(lib.get_term().ends_with(' '));
                ctrl(&ui, "q");
                assert!(!p.get_queue_open());
                lib.set_term("".into());
                key(&ui, "пЕсН");
            }
            19 if ready(7) => {
                capture(&ui, "search");
                assert_eq!(lib.get_count(), 4);
                other = lib
                    .get_rows()
                    .iter()
                    .find(|r| r.kind == 1 && !r.liked)
                    .unwrap();
                lib.invoke_action("album".into(), other.clone());
                step = 200;
                return;
            }
            200 if ready(9) => {
                assert_eq!(lib.get_heading().id, other.album_id);
                lib.invoke_action("artist".into(), other.clone());
            }
            201 if ready(10) => {
                assert_eq!(lib.get_heading().id, other.artist_id);
                ui.invoke_browse(1);
            }
            202 if ready(1) => {
                lib.invoke_action("next".into(), other.clone());
                p.invoke_toggle_queue();
            }
            203 if ui
                .get_upcoming()
                .row_data(0)
                .is_some_and(|r| r.key == other.key) =>
            {
                lib.invoke_action("append".into(), other.clone());
            }
            204 if ui.get_upcoming().row_count() == 3 => {
                assert_eq!(ui.get_upcoming().row_data(2).unwrap().key, other.key);
                p.invoke_toggle_queue();
                lib.invoke_action("favorite".into(), other.clone());
            }
            205 if lib.get_rows().iter().any(|r| r.id == other.id && r.liked) => {
                let liked = lib.get_rows().iter().find(|r| r.id == other.id).unwrap();
                lib.invoke_action("favorite".into(), liked);
            }
            206 if lib.get_rows().iter().any(|r| r.id == other.id && !r.liked) => {
                lib.invoke_action("play".into(), other.clone());
            }
            207 if p.get_playing() && p.get_track_key() == other.key && p.get_progress() > 0.01 => {
                assert!(!p.get_wave());
                p.invoke_command("toggle".into(), 0.);
                ui.invoke_show_lyrics();
            }
            208 if !p.get_playing() && ui.get_lyrics().row_count() >= 2 => {
                assert_eq!(ui.get_lyrics().row_data(1).unwrap().seconds, 2.);
                click(&ui, 480., 371.);
            }
            209 => {
                eprintln!(
                    "paused lyric seek: {:.6} s, active line {}",
                    p.get_seconds(),
                    ui.get_active_line()
                );
                if (p.get_seconds() - 2.).abs() >= 0.25 || ui.get_active_line() != 1 {
                    *result.borrow_mut() = Err("paused lyric seek failed".into());
                    let _ = ui.hide();
                    return;
                }
                capture(&ui, "lyrics-after-seek");
                ui.invoke_browse(5);
                step = 19;
            }
            20 if ready(5) => {
                capture(&ui, "favorites");
                assert_eq!(lib.get_count(), 1);
                let track = lib.get_rows().row_data(0).unwrap();
                lib.invoke_playlist("create".into(), track, "Проверка".into());
                ui.invoke_browse(6);
            }
            21 if ready(6) => {
                capture(&ui, "playlists");
                lib.invoke_action("open".into(), lib.get_rows().row_data(0).unwrap());
            }
            22 if ready(11) => {
                capture(&ui, "playlist");
                let row = lib.get_rows().row_data(0).unwrap();
                assert!(!row.entry.is_empty());
                assert_ne!(row.id, other.id);
                original = row.id;
                lib.invoke_playlist("lists".into(), other.clone(), "0".into());
                step = 220;
                return;
            }
            220 if lib.get_choices().row_count() == 1 => {
                lib.invoke_playlist(
                    "add".into(),
                    other.clone(),
                    lib.get_choices().row_data(0).unwrap().id,
                );
                step = 22;
            }
            23 if ready(11) && lib.get_count() == 2 => {
                let row = lib.get_rows().row_data(0).unwrap();
                lib.invoke_playlist("down".into(), row, "".into());
            }
            24 if ready(11)
                && lib.get_count() == 2
                && lib.get_rows().row_data(1).unwrap().id == original =>
            {
                let row = lib.get_rows().row_data(1).unwrap();
                lib.invoke_playlist("remove".into(), row, "".into());
            }
            25 if ready(11) && lib.get_count() == 1 => {
                lib.invoke_playlist("rename".into(), lib.get_heading(), "Новый".into());
            }
            26 if ready(11) && lib.get_heading().title == "Новый" => {
                lib.invoke_playlist("delete".into(), lib.get_heading(), "".into());
            }
            27 if ui.get_page() == 6 && !lib.get_loading() && lib.get_count() == 0 => {
                ctrl(&ui, ",");
            }
            28 if ui.get_page() == 8 => {
                capture(&ui, "settings");
                let prefs = ui.global::<Prefs>();
                assert_eq!(prefs.get_libraries().row_count(), 1);
                prefs.invoke_change("theme".into(), "2".into());
                prefs.invoke_change("accent".into(), "2".into());
                prefs.invoke_change("section".into(), "0".into());
            }
            29 if !style.get_dark() && style.get_accent_index() == 2 => {
                capture(&ui, "settings-light");
                let prefs = ui.global::<Prefs>();
                assert!(!prefs.get_sections().row_data(0).unwrap().selected);
                prefs.invoke_change(
                    "library".into(),
                    prefs.get_libraries().row_data(0).unwrap().key,
                );
            }
            30 if ui.global::<Prefs>().get_no_library() && !ui.global::<Prefs>().get_syncing() => {
                ui.invoke_browse(1);
            }
            31 if ui.get_page() == 1 && !lib.get_loading() && lib.get_count() == 0 => {
                let prefs = ui.global::<Prefs>();
                prefs.invoke_change(
                    "library".into(),
                    prefs.get_libraries().row_data(0).unwrap().key,
                );
            }
            32 if ready(1) && lib.get_count() == 3 => {
                ui.invoke_browse(0);
                std::fs::write(folder.join("seed-request"), []).unwrap();
            }
            33 if folder.join("seed-ready").exists() => {
                ui.invoke_browse(1);
            }
            34 if ready(1) && lib.get_count() == 10003 => {
                assert!(lib.get_rows().row_count() <= 200);
                capture(&ui, "large-start");
                reads = read_count();
                // Repeated visibility callbacks, within the same page.
                for _ in 0..5 {
                    lib.invoke_range(0, 24);
                }
                step = 340;
                return;
            }
            340 => {
                assert_eq!(read_count(), reads, "the current range must stay cached");
                step = 34;
                ui.window().dispatch_event(WindowEvent::PointerScrolled {
                    position: LogicalPosition::new(120., 300.),
                    delta_x: 0.,
                    delta_y: -600000.,
                });
            }
            35 if lib.get_offset() > 9800 => {
                capture(&ui, "large-end");
                assert_eq!(read_count(), reads + 1, "one new page, no recount");
                assert!(
                    lib.get_rows()
                        .iter()
                        .any(|r| r.title.starts_with("Тест 09999"))
                );
                ui.invoke_logout();
            }
            36 if !ui.get_signed_in() => {
                assert!(!p.get_loaded() && !p.get_playing() && !p.get_queue_open());
                assert!(
                    p.get_title().is_empty()
                        && p.get_artist().is_empty()
                        && p.get_track_key().is_empty()
                );
                assert_eq!(lib.get_rows().row_count(), 0);
                assert_eq!(ui.get_upcoming().row_count(), 0);
                // A loopback listener that never finishes the TLS handshake.
                let pending = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
                pending.set_nonblocking(true).unwrap();
                ui.invoke_login(
                    format!("https://{}", pending.local_addr().unwrap()).into(),
                    "fixture".into(),
                    "".into(),
                );
                listener = Some(pending);
            }
            37 if ui.get_busy() => {
                let Ok((connection, _)) = listener.as_ref().unwrap().accept() else {
                    return;
                };
                *result.borrow_mut() = Ok(());
                *closing.borrow_mut() = Some((Instant::now(), connection));
                ui.window().dispatch_event(WindowEvent::CloseRequested);
                return;
            }
            _ => return,
        }
        eprintln!("checked UI step {step}");
        step += 1;
    });
    launch(ui, paths, settings, Some(ca.clone())).unwrap();
    if outcome.borrow().is_err() {
        cleanup_interrupted_session(port, &ca);
    }
    outcome.borrow().as_ref().unwrap();
    if let Some((started, _)) = exit_started.borrow().as_ref() {
        eprintln!(
            "Shutdown with pending TLS handshake: {:?}",
            started.elapsed()
        );
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}

#[test]
fn closing_cancels_pending_network_work() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (stop, mut closing) = tokio::sync::oneshot::channel();
        let work = async move {
            stop.send(()).unwrap();
            std::future::pending::<()>().await
        };
        assert!(
            tokio::time::timeout(Duration::from_secs(1), until_close(&mut closing, work))
                .await
                .unwrap()
                .is_none()
        );
    });
}

fn cleanup_interrupted_session(port: u16, ca: &[u8]) {
    let paths = Paths::under(env::var_os("LOCAL_TEST_DIR").unwrap().into()).unwrap();
    let settings = paths.load().unwrap();
    if let Some(account) = settings.account
        && account
            .base()
            .starts_with(&format!("https://127.0.0.1:{port}/"))
    {
        let client = Client::new(account.base(), &settings.device, Some(ca)).unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                if let Ok(session) = client.restore(account).await {
                    let _ = session.logout().await;
                }
            });
    }
}
