//! Release-only measurement driver. Timers sleep through the steady intervals.
use super::*;
use std::cell::Cell;
use std::fs;

#[test]
#[ignore = "run via scripts/benchmark.py with a fresh local Jellyfin"]
fn performance() {
    let origin = Instant::now();
    let folder = std::path::PathBuf::from(env::var_os("LOCAL_TEST_DIR").unwrap());
    let paths = Paths::under(folder.clone()).unwrap();
    let settings = paths.load().unwrap();
    let warm = settings.account.is_some();
    let full = env::var("BENCH_MODE").unwrap() == "full";
    let ca = fs::read(env::var_os("LOCAL_TEST_CA").unwrap()).unwrap();
    let port = env::var("LOCAL_TEST_PORT").unwrap().parse::<u16>().unwrap();
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("skia".into())
        .select()
        .unwrap();
    let ui = AppWindow::new().unwrap();
    let weak = ui.as_weak();
    let timer = Rc::new(Timer::default());
    let tick = Rc::downgrade(&timer);
    let draws = Rc::new(Cell::new(0u64));
    let frames = draws.clone();
    let render_stats = Rc::new(RefCell::new(Vec::new()));
    let render_log = render_stats.clone();
    let mut before = Instant::now();
    let notifier = ui
        .window()
        .set_rendering_notifier(move |state, _| match state {
            slint::RenderingState::BeforeRendering => before = Instant::now(),
            slint::RenderingState::AfterRendering => {
                frames.set(frames.get() + 1);
                if render_log.borrow().len() < 20000 {
                    render_log
                        .borrow_mut()
                        .push((origin.elapsed().as_millis(), before.elapsed().as_micros()));
                }
            }
            _ => {}
        });
    eprintln!("BENCH render_notifier={}", notifier.is_ok());
    let done = Rc::new(Cell::new(false));
    let finished = done.clone();
    let mut step = 0;
    let mut switched = 0;
    let mut scroll = 0;
    let mut last = origin;
    let mut last_draws = 0;
    let mut expected = String::new();
    let mut previous = 0.;
    let poll = Duration::from_millis(50);
    timer.start(TimerMode::Repeated, poll, move || {
        let Some(ui) = weak.upgrade() else { return };
        let timer = tick.upgrade().unwrap();
        let p = ui.global::<Playback>();
        let lib = ui.global::<Library>();
        let mut mark = |stage: &str| {
            eprintln!(
                "BENCH mark={stage} at_ms={} prev_ms={} draws={} position={:.3}",
                origin.elapsed().as_millis(),
                last.elapsed().as_millis(),
                draws.get() - last_draws,
                p.get_seconds()
            );
            last = Instant::now();
            last_draws = draws.get();
            fs::write(folder.join("phase"), stage).unwrap();
        };
        let sleep =
            |seconds: u64| timer.set_interval(Duration::from_secs(if full { seconds } else { 4 }));
        let play = |title: &str| {
            let item = lib
                .get_rows()
                .iter()
                .find(|row| row.title == title)
                .unwrap();
            lib.invoke_action("play".into(), item);
        };
        if !ui.get_error().is_empty() || origin.elapsed().as_secs() > if full { 2600 } else { 180 }
        {
            eprintln!("BENCH failed step={step} error={}", ui.get_error());
            let _ = ui.hide();
            return;
        }
        match step {
            0 => {
                mark("responsive");
                if !warm {
                    ui.invoke_login(
                        format!("https://127.0.0.1:{port}").into(),
                        "fixture".into(),
                        env::var("LOCAL_TEST_PASSWORD").unwrap().into(),
                    );
                }
            }
            1 if ui.get_signed_in() && ui.get_synced() => {
                ui.invoke_browse(1);
            }
            2 if !lib.get_loading() && lib.get_count() == 3 && lib.get_rows().row_count() == 3 => {
                mark("usable");
                if !warm {
                    finished.set(true);
                    ui.window().dispatch_event(WindowEvent::CloseRequested);
                    return;
                }
                ui.invoke_browse(0);
                p.invoke_command("volume".into(), 5.);
            }
            3 if ui.get_page() == 0 && p.get_volume() == 5. => {
                mark("idle");
                sleep(60);
            }
            4 => {
                timer.set_interval(poll);
                mark("browse");
                ui.invoke_browse(1);
            }
            5 if ui.get_page() == 1 && !lib.get_loading() && lib.get_count() == 3 => {
                play("Песня 1");
                ui.invoke_browse(0);
            }
            6 if p.get_playing() && p.get_seconds() > 0.3 && p.get_details().contains("44100") => {
                previous = p.get_seconds();
                mark("flac16");
                sleep(300);
            }
            7 | 8 | 9 | 11 => {
                let required = if full {
                    if step == 9 { 1198. } else { 298. }
                } else {
                    2.
                };
                if !p.get_playing() || p.get_seconds() - previous < required {
                    eprintln!(
                        "BENCH playback stalled step={step} position={}",
                        p.get_seconds()
                    );
                    let _ = ui.hide();
                    return;
                }
                previous = p.get_seconds();
                match step {
                    7 => {
                        ui.window().set_minimized(true);
                        mark("minimized");
                        sleep(300);
                    }
                    8 => {
                        ui.window().set_minimized(false);
                        mark("continuous");
                        sleep(1200);
                    }
                    9 => {
                        timer.set_interval(poll);
                        mark("change");
                        p.invoke_command("next".into(), 0.);
                    }
                    _ => {
                        timer.set_interval(poll);
                        mark("sync_search");
                        p.invoke_command("refresh".into(), 0.);
                        ui.invoke_browse(7);
                    }
                }
            }
            10 if p.get_playing()
                && p.get_title() == "Песня 2"
                && p.get_details().contains("96000")
                && p.get_seconds() > 0.3 =>
            {
                previous = p.get_seconds();
                mark("flac24");
                sleep(300);
            }
            12 if ui.get_page() == 7 => {
                lib.invoke_search("Песня".into());
            }
            13 if !lib.get_loading()
                && lib.get_count() >= 3
                && !ui.global::<Prefs>().get_syncing()
                && p.get_seconds() > previous =>
            {
                mark("switches");
                ui.invoke_browse(1);
            }
            14 if ui.get_page() == 1 && !lib.get_loading() && lib.get_count() == 3 => {
                if !expected.is_empty()
                    && (p.get_title() != expected.as_str()
                        || p.get_seconds() < 0.1
                        || !p.get_playing())
                {
                    return;
                }
                if switched < if full { 100 } else { 10 } {
                    expected = format!("Песня {}", 1 + switched % 2);
                    play(&expected);
                    switched += 1;
                    return;
                }
                eprintln!("BENCH switched={switched}");
                p.invoke_command("toggle".into(), 0.);
                ui.invoke_browse(0);
            }
            15 if !p.get_playing() => {
                mark("seed");
                fs::write(folder.join("seed-request"), []).unwrap();
            }
            16 if folder.join("seed-ready").exists() => {
                mark("catalog");
                ui.invoke_browse(1);
            }
            17 if lib.get_count() == 10003 && !lib.get_loading() => {
                assert!(lib.get_rows().row_count() <= 200);
                if scroll < 100 {
                    ui.window().dispatch_event(WindowEvent::PointerScrolled {
                        position: LogicalPosition::new(120., 300.),
                        delta_x: 0.,
                        delta_y: -5600.,
                    });
                    scroll += 1;
                    return;
                }
                eprintln!("BENCH last_offset={}", lib.get_offset());
                mark("search");
                ui.invoke_browse(7);
            }
            18 if ui.get_page() == 7 => lib.invoke_search("Тест 09999".into()),
            19 if !lib.get_loading()
                && lib
                    .get_rows()
                    .iter()
                    .any(|r| r.title.starts_with("Тест 09999")) =>
            {
                mark("logout");
                ui.invoke_logout();
            }
            20 if !ui.get_signed_in() => {
                mark("close");
                finished.set(true);
                ui.window().dispatch_event(WindowEvent::CloseRequested);
                return;
            }
            _ => return,
        }
        step += 1;
    });
    launch(ui, paths, settings, Some(ca)).unwrap();
    eprintln!("BENCH exit_ms={}", origin.elapsed().as_millis());
    for (at, micros) in render_stats.borrow().iter() {
        eprintln!("FRAME {at} {micros}");
    }
    assert!(done.get());
}
