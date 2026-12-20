//! Desktop SMTC is window-scoped. The controller remains the only player.
use super::*;
use image::ImageEncoder;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    Foundation::TypedEventHandler,
    Media::{
        MediaPlaybackStatus as Status, MediaPlaybackType, SystemMediaTransportControls as Controls,
        SystemMediaTransportControlsButton as Button,
        SystemMediaTransportControlsButtonPressedEventArgs as Pressed,
    },
    Storage::Streams::{DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference},
    Win32::{
        Foundation::HWND,
        System::WinRT::{
            ISystemMediaTransportControlsInterop, RO_INIT_MULTITHREADED, RO_INIT_SINGLETHREADED,
            RO_INIT_TYPE, RoInitialize, RoUninitialize,
        },
    },
    core::{HSTRING, Result as WinResult, factory},
};

// Initialization and release must happen on the same thread.
pub struct Apartment(std::marker::PhantomData<*mut ()>);
impl Apartment {
    fn new(mode: RO_INIT_TYPE) -> WinResult<Self> {
        unsafe { RoInitialize(mode)? };
        Ok(Self(std::marker::PhantomData))
    }
    pub fn ui() -> WinResult<Self> {
        Self::new(RO_INIT_SINGLETHREADED)
    }
    pub fn worker() -> WinResult<Self> {
        Self::new(RO_INIT_MULTITHREADED)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

pub fn hwnd(ui: &AppWindow) -> crate::Result<HWND> {
    let handle = ui.window().window_handle();
    let RawWindowHandle::Win32(win) = handle.window_handle()?.as_raw() else {
        return Err("Expected a Win32 window".into());
    };
    Ok(HWND(win.hwnd.get() as *mut _))
}

pub struct Media {
    controls: Controls,
    token: i64,
}
impl Media {
    pub fn attach(hwnd: HWND, tx: mpsc::Sender<Intent>) -> WinResult<Self> {
        let interop = factory::<Controls, ISystemMediaTransportControlsInterop>()?;
        // The Winit window remains alive until the registration is dropped.
        let controls: Controls = unsafe { interop.GetForWindow(hwnd)? };
        controls.SetIsEnabled(false)?;
        controls.SetIsPlayEnabled(true)?;
        controls.SetIsPauseEnabled(true)?;
        controls.SetIsNextEnabled(true)?;
        controls.SetIsPreviousEnabled(true)?;
        let token = controls.ButtonPressed(&TypedEventHandler::<Controls, Pressed>::new(
            move |_, args| {
                let Some(args) = args.as_ref() else {
                    return Ok(());
                };
                let command = match args.Button()? {
                    Button::Play => Command::Play,
                    Button::Pause => Command::Pause,
                    Button::Next => Command::Next,
                    Button::Previous => Command::Previous,
                    _ => return Ok(()),
                };
                let _ = tx.try_send(Intent::Action(Request::Control(command)));
                Ok(())
            },
        ))?;
        Ok(Self { controls, token })
    }

    pub fn state(&self, loaded: bool, state: State) -> WinResult<()> {
        if !loaded || state == State::ShuttingDown {
            return self.clear();
        }
        let status = match state {
            State::Playing => Status::Playing,
            State::Paused => Status::Paused,
            State::Recovering | State::Buffering | State::Loading => Status::Changing,
            _ => Status::Stopped,
        };
        if self.controls.PlaybackStatus()? != status {
            self.controls.SetPlaybackStatus(status)?;
        }
        if !self.controls.IsEnabled()? {
            self.controls.SetIsEnabled(true)?;
        }
        Ok(())
    }

    pub fn track(&self, title: &str, artist: &str, album: &str) -> WinResult<()> {
        let updater = self.controls.DisplayUpdater()?;
        updater.ClearAll()?;
        updater.SetType(MediaPlaybackType::Music)?;
        let music = updater.MusicProperties()?;
        music.SetTitle(&HSTRING::from(title))?;
        music.SetArtist(&HSTRING::from(artist))?;
        music.SetAlbumTitle(&HSTRING::from(album))?;
        updater.Update()
    }
    pub fn cover(&self, image: RandomAccessStreamReference) -> WinResult<()> {
        let updater = self.controls.DisplayUpdater()?;
        updater.SetThumbnail(&image)?;
        updater.Update()
    }
    pub fn clear(&self) -> WinResult<()> {
        self.controls.SetIsEnabled(false)?;
        self.controls.SetPlaybackStatus(Status::Closed)?;
        let updater = self.controls.DisplayUpdater()?;
        updater.ClearAll()?;
        updater.Update()
    }
}
impl Drop for Media {
    fn drop(&mut self) {
        let _ = self.controls.RemoveButtonPressed(self.token);
        let _ = self.clear();
    }
}

// Encode only the already bounded image. Never give the shell a Jellyfin URL.
pub fn thumbnail(pixels: &image::RgbaImage) -> Option<RandomAccessStreamReference> {
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    let _apartment = Apartment::worker().ok()?;
    let stream = InMemoryRandomAccessStream::new().ok()?;
    let writer = DataWriter::CreateDataWriter(&stream).ok()?;
    writer.WriteBytes(&png).ok()?;
    writer.StoreAsync().ok()?.join().ok()?;
    writer.DetachStream().ok()?;
    stream.Seek(0).ok()?;
    RandomAccessStreamReference::CreateFromStream(&stream).ok()
}

use windows::Win32::{
    Foundation::RECT,
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect},
    UI::WindowsAndMessaging::{
        GetWindowPlacement, SPI_GETCLIENTAREAANIMATION, SW_SHOWMAXIMIZED, SW_SHOWNORMAL,
        SetWindowPlacement, SystemParametersInfoW, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
    },
};

pub type Geometry = (i32, i32, u32, u32, bool);

#[test]
fn disconnected_monitor_and_bad_dimensions() {
    let area = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 1040,
    };
    let normal = (-1600, 100, 800, 600, true);
    assert_eq!(fit(normal, area), rect(normal));
    assert_eq!(
        fit((i32::MAX, i32::MIN, u32::MAX, u32::MAX, false), area),
        area
    );
    assert_eq!(
        fit((9999, 500, 700, 600, false), area),
        RECT {
            left: -700,
            top: 440,
            right: 0,
            bottom: 1040
        }
    );
}

fn rect((x, y, w, h, _): Geometry) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x.saturating_add_unsigned(w),
        bottom: y.saturating_add_unsigned(h),
    }
}
fn fit((x, y, w, h, max): Geometry, bounds: RECT) -> RECT {
    let w = w.min((bounds.right - bounds.left) as u32);
    let h = h.min((bounds.bottom - bounds.top) as u32);
    rect((
        x.clamp(bounds.left, bounds.right - w as i32),
        y.clamp(bounds.top, bounds.bottom - h as i32),
        w,
        h,
        max,
    ))
}
pub fn geometry(hwnd: HWND) -> Option<Geometry> {
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut placement) }.ok()?;
    let r = placement.rcNormalPosition;
    let maximized = placement.showCmd == SW_SHOWMAXIMIZED.0 as u32
        || placement.flags.contains(WPF_RESTORETOMAXIMIZED);
    Some((
        r.left,
        r.top,
        (r.right - r.left) as u32,
        (r.bottom - r.top) as u32,
        maximized,
    ))
}
pub fn restore(hwnd: HWND, saved: Geometry) -> WinResult<()> {
    if saved.2 < 560 || saved.3 < 480 {
        return Ok(());
    }
    let mut monitor = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // WINDOWPLACEMENT uses workspace coordinates excluding top/left taskbars.
    unsafe {
        let nearest = MonitorFromRect(&rect(saved), MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(nearest, &mut monitor).ok()?;
    }
    let mut area = monitor.rcWork;
    area.right -= area.left - monitor.rcMonitor.left;
    area.bottom -= area.top - monitor.rcMonitor.top;
    area.left = monitor.rcMonitor.left;
    area.top = monitor.rcMonitor.top;
    let placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        showCmd: if saved.4 {
            SW_SHOWMAXIMIZED
        } else {
            SW_SHOWNORMAL
        }
        .0 as u32,
        rcNormalPosition: fit(saved, area),
        ..Default::default()
    };
    unsafe { SetWindowPlacement(hwnd, &placement) }
}

pub fn motion() -> bool {
    let mut value = 0i32;
    (unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut value).cast()),
            Default::default(),
        )
        .is_ok()
    }) && value != 0
}

fn russian_language(id: u16) -> bool {
    id & 0x03ff == 0x19
}
pub fn russian() -> bool {
    static RU: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *RU.get_or_init(|| {
        #[cfg(test)]
        if std::env::var("LOCAL_TEST_LANGUAGE").as_deref() == Ok("en") {
            return false;
        }
        russian_language(unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() })
    })
}
#[test]
fn language_fallback() {
    assert!(russian_language(0x0419));
    assert!(!russian_language(0x0409));
    assert!(!russian_language(0x040c));
    assert!(!russian_language(0));
}
