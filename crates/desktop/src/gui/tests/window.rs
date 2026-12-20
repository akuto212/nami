//! Opt-in on an interactive desktop. No credentials, network or audio.
use super::*;
use windows::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    UI::WindowsAndMessaging::*,
};

#[test]
#[ignore = "interactive Windows only: snap the test window to the left half, then close"]
fn caption_and_snap() {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("skia".into())
        .select()
        .unwrap();
    let ui = AppWindow::new().unwrap();
    ui.set_signed_in(true);
    ui.global::<Style>().set_russian(platform::russian());
    ui.window()
        .set_position(slint::PhysicalPosition::new(-7, 100));
    let window = ui.as_weak();
    let timer = Timer::default();
    let done = Rc::new(std::cell::Cell::new(false));
    let finished = done.clone();
    let started = Instant::now();
    timer.start(TimerMode::Repeated, Duration::from_millis(650), move || {
        let ui = window.upgrade().unwrap();
        let hwnd = platform::hwnd(&ui).unwrap();
        if started.elapsed() > Duration::from_secs(120) {
            let _ = ui.hide();
            return;
        }
        if finished.get() {
            return;
        }
        let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
        assert_eq!(style & WS_OVERLAPPEDWINDOW.0, WS_OVERLAPPEDWINDOW.0);
        let mut monitor = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut r = RECT::default();
        unsafe {
            GetMonitorInfoW(
                MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
                &mut monitor,
            )
            .ok()
            .unwrap();
            GetWindowRect(hwnd, &mut r).unwrap();
        }
        let area = monitor.rcWork;
        let width = area.right - area.left;
        if (r.left - area.left).abs() < 32
            && (r.top - area.top).abs() < 32
            && (r.bottom - area.bottom).abs() < 32
            && (r.right - r.left - width / 2).abs() < 32
        {
            eprintln!(
                "Windows Snap: {} x {}, work area {} x {}",
                r.right - r.left,
                r.bottom - r.top,
                width,
                area.bottom - area.top
            );
            finished.set(true);
        }
    });
    ui.run().unwrap();
    assert!(done.get());
}
