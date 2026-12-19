//! libmpv stream_cb.h. Only opaque, numbered slots ever reach the demuxer.
//! Each open (including prefetch) has its own cursor and bounded range buffer.
use std::{
    collections::BTreeMap,
    ffi::{CStr, c_char, c_void},
    mem::ManuallyDrop,
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
        mpsc::SyncSender,
    },
    time::Duration,
};

use jellyfin_music_core::{INTERRUPTED, Original, Server};
use libmpv2::Mpv;
use libmpv2_sys as ffi;

use super::{Message, Result};

pub struct Media {
    pub server: Server,
    pub files: Vec<Arc<Original>>,
    pub catalog: Option<(
        tokio::runtime::Handle,
        jellyfin_music_core::storage::Database,
    )>,
    pub resolved: Mutex<BTreeMap<u64, Arc<Original>>>,
    pub bytes: AtomicU64,
    pub failures: Mutex<BTreeMap<u64, &'static str>>,
}

impl Media {
    pub fn limit(&self) -> usize {
        if self.catalog.is_some() {
            usize::MAX
        } else {
            self.files.len()
        }
    }
    fn resolve(&self, slot: usize, stream: u64) -> Result<Arc<Original>> {
        let Some((runtime, db)) = &self.catalog else {
            return Ok(self.files[slot].clone());
        };
        let item = runtime
            .block_on(db.track(slot as u64))
            .map_err(|_| "catalog unavailable")?
            .ok_or("track unavailable")?;
        let source = match self.server.original(&item.id, None) {
            Ok(v) => Arc::new(v),
            Err(e) => {
                self.failure_for(stream, e);
                return Err(e.into());
            }
        };
        let mut sources = self.resolved.lock().map_err(|_| "source lock failed")?;
        sources.insert(stream, source.clone());
        while sources.len() > 4 {
            sources.pop_first();
        }
        Ok(source)
    }
    fn failure_for(&self, stream: u64, reason: &'static str) {
        if let Ok(mut failures) = self.failures.lock() {
            failures.insert(stream, reason);
            while failures.len() > 16 {
                failures.pop_first();
            }
        }
    }

    pub fn failure(&self, stream: u64) -> Option<&'static str> {
        self.failures.lock().ok()?.get(&stream).copied()
    }
}

struct Context {
    media: Arc<Media>,
    events: SyncSender<Message>,
}

pub struct Player {
    // libmpv2's Drop detaches the client. stream_cb requires the stronger
    // terminate_destroy guarantee before freeing the registration context.
    mpv: ManuallyDrop<Mpv>,
    context: Arc<Context>,
}

impl Player {
    pub fn new(mpv: Mpv, media: Media, events: SyncSender<Message>) -> Result<Self> {
        let player = Self {
            mpv: ManuallyDrop::new(mpv),
            context: Arc::new(Context {
                media: Arc::new(media),
                events,
            }),
        };
        let ctx = player.mpv.ctx.as_ptr();
        let data = Arc::as_ptr(&player.context).cast_mut().cast();
        // SAFETY: context has a stable address, is shared immutably, and lives
        // through synchronous destruction. The callbacks never call mpv.
        unsafe {
            if ffi::mpv_stream_cb_add_ro(ctx, c"jfprobe".as_ptr(), data, Some(open)) < 0 {
                return Err("cannot register stream callback".into());
            }
            ffi::mpv_set_wakeup_callback(ctx, Some(wakeup), data);
        }
        Ok(player)
    }

    pub fn mpv(&self) -> &Mpv {
        &self.mpv
    }

    pub fn media(&self) -> &Media {
        &self.context.media
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // SAFETY: sole owner, no secondary handles or Rust wakeup closures.
        // ManuallyDrop prevents a second destruction via libmpv2.
        unsafe { ffi::mpv_terminate_destroy(self.mpv.ctx.as_ptr()) };
    }
}

unsafe extern "C" fn wakeup(data: *mut c_void) {
    // SAFETY: see Player::new. A full inbox already wakes the event loop.
    let ctx = unsafe { &*data.cast::<Context>() };
    let _ = ctx.events.try_send(Message::Wake);
}

pub fn index(uri: &str, count: usize) -> Option<usize> {
    let path = uri.strip_prefix("jfprobe://")?;
    let (slot, generation) = path.split_once('/')?;
    generation.parse::<u64>().ok()?;
    let n = slot.parse::<usize>().ok()?;
    (n < count).then_some(n)
}

struct Cookie {
    media: Arc<Media>,
    slot: usize,
    source: Arc<Original>,
    stream: u64,
    cancelled: Mutex<bool>,
    wake: Condvar,
    cursor: Mutex<Cursor>,
}

// stream_cb registers cancel separately from close. Pass a non-reused opaque
// ID, so a late cancel can never access freed memory or a replacement stream.
// The lock covers only lookup, insertion and removal, never reads or HTTP.
static OPEN: Mutex<BTreeMap<usize, Arc<Cookie>>> = Mutex::new(BTreeMap::new());
static NEXT_ID: AtomicUsize = AtomicUsize::new(1);

fn lookup(data: *mut c_void) -> Option<Arc<Cookie>> {
    OPEN.lock().ok()?.get(&data.addr()).cloned()
}

struct Cursor {
    pos: u64,
    start: u64,
    valid: usize,
    buf: Vec<u8>,
}

unsafe extern "C" fn open(
    data: *mut c_void,
    uri: *mut c_char,
    info: *mut ffi::mpv_stream_cb_info,
) -> i32 {
    catch_unwind(|| {
        // SAFETY: libmpv supplies a C string and writable info for this call.
        let ctx = unsafe { &*data.cast::<Context>() };
        let uri = unsafe { CStr::from_ptr(uri) }.to_str().ok()?;
        let slot = index(uri, ctx.media.limit())?;
        let stream = uri.split_once("://")?.1.split_once('/')?.1.parse().ok()?;
        let source = ctx.media.resolve(slot, stream).ok()?;
        let cookie = Arc::new(Cookie {
            source,
            media: ctx.media.clone(),
            slot,
            stream,
            cancelled: Mutex::new(false),
            wake: Condvar::new(),
            cursor: Mutex::new(Cursor {
                pos: 0,
                start: 0,
                valid: 0,
                buf: vec![0; 512 * 1024],
            }),
        });
        let id = NEXT_ID
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok()?;
        OPEN.lock().ok()?.insert(id, cookie);
        unsafe {
            info.write(ffi::mpv_stream_cb_info {
                cookie: ptr::without_provenance_mut(id),
                read_fn: Some(read),
                seek_fn: Some(seek),
                size_fn: Some(size),
                close_fn: Some(close),
                cancel_fn: Some(cancel),
            });
        }
        Some(0)
    })
    .ok()
    .flatten()
    .unwrap_or(libmpv2::mpv_error::LoadingFailed)
}

unsafe extern "C" fn close(data: *mut c_void) {
    if let Ok(mut open) = OPEN.lock() {
        open.remove(&data.addr());
    }
}

unsafe extern "C" fn cancel(data: *mut c_void) {
    if let Some(stream) = lookup(data) {
        stream.cancel();
    }
}

unsafe extern "C" fn size(data: *mut c_void) -> i64 {
    let Some(stream) = lookup(data) else {
        return -1;
    };
    stream.source.size() as i64
}

unsafe extern "C" fn seek(data: *mut c_void, offset: i64) -> i64 {
    let Some(stream) = lookup(data) else {
        return -1;
    };
    if stream.is_cancelled() || offset < 0 || offset as u64 > stream.source.size() {
        return -1;
    }
    let Ok(mut cursor) = stream.cursor.lock() else {
        return -1;
    };
    cursor.pos = offset as u64;
    offset
}

unsafe extern "C" fn read(data: *mut c_void, dst: *mut c_char, len: u64) -> i64 {
    let Some(stream) = lookup(data) else {
        return -1;
    };
    catch_unwind(AssertUnwindSafe(|| {
        let Ok(mut cursor) = stream.cursor.lock() else {
            return -1;
        };
        let pos = cursor.pos;
        if stream.is_cancelled() {
            return -1;
        }
        if pos == stream.source.size() || len == 0 {
            return 0;
        }
        if !(cursor.start..cursor.start + cursor.valid as u64).contains(&pos) {
            cursor.valid = 0;
            let Some(n) = stream.fetch(pos, &mut cursor.buf) else {
                return -1;
            };
            cursor.start = pos;
            cursor.valid = n;
        }
        let i = (pos - cursor.start) as usize;
        let n = (cursor.valid - i).min(len as usize);
        // SAFETY: dst is mpv's output buffer of len bytes, distinct from buf.
        unsafe { ptr::copy_nonoverlapping(cursor.buf[i..].as_ptr(), dst.cast(), n) };
        cursor.pos += n as u64;
        n as i64
    }))
    .unwrap_or(-1)
}

impl Cookie {
    fn cancel(&self) {
        if let Ok(mut cancelled) = self.cancelled.lock() {
            *cancelled = true;
            self.wake.notify_all();
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.lock().map_or(true, |v| *v)
    }

    fn fetch(&self, pos: u64, buf: &mut [u8]) -> Option<usize> {
        let file = &self.source;
        const RETRIES: u32 = 4;
        for attempt in 0..=RETRIES {
            if self.is_cancelled() {
                break;
            }
            let response = self.media.server.read_range(file, pos, buf);
            if self.is_cancelled() {
                break;
            }
            match response {
                Ok(n) => {
                    self.media.bytes.fetch_add(n as u64, Ordering::Relaxed);
                    return Some(n);
                }
                Err(INTERRUPTED) if attempt < RETRIES => {
                    eprintln!("interrupted, retrying same range");
                    let delay = Duration::from_millis(250 << attempt);
                    let cancelled = self.cancelled.lock().ok()?;
                    let (cancelled, _) = self
                        .wake
                        .wait_timeout_while(cancelled, delay, |v| !*v)
                        .ok()?;
                    if *cancelled {
                        break;
                    }
                }
                Err(reason) => {
                    self.cancel();
                    self.media.failure_for(self.stream, reason);
                    eprintln!("slot {}: {reason}", self.slot + 1);
                    break;
                }
            }
        }
        None
    }
}
