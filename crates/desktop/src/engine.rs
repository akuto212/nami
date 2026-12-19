//! MPV adapter. Only the worker accesses this handle or drains its event queue.
use super::{Player, Result, prop};
use jellyfin_music_core::app::{Action, AudioEngine, Format, Key, Snapshot};
use libmpv2_sys as ffi;
use std::ffi::CStr;

#[derive(Clone, Copy)]
pub struct Binding {
    native: i64,
    pub key: Key,
    pub stream: u64,
}

pub enum Notice {
    Start(i64),
    End(i64, ffi::mpv_end_file_reason),
    Restart,
    Property(usize),
    Other,
}

pub struct Backend<'a> {
    player: &'a Player,
    bindings: Vec<Binding>,
}

impl<'a> Backend<'a> {
    pub fn new(player: &'a Player) -> Self {
        Self {
            player,
            bindings: Vec::with_capacity(2),
        }
    }
    pub fn lookup(&self, native: i64) -> Option<Binding> {
        self.bindings.iter().find(|b| b.native == native).copied()
    }
    fn current_id(&self) -> Result<i64> {
        let mpv = self.player.mpv();
        let pos = mpv.get_property::<i64>("playlist-pos")?;
        Ok(mpv.get_property::<i64>(&format!("playlist/{pos}/id"))?)
    }
    fn execute(&mut self, cmd: Action) -> Result<()> {
        let mpv = self.player.mpv();
        match cmd {
            Action::Load(key, seconds, paused) => {
                mpv.set_property("pause", if paused { "yes" } else { "no" })?;
                self.bindings.clear();
                self.insert(key, Some(seconds))?;
            }
            Action::Prepare(next) => {
                let id = self.current_id()?;
                self.bindings.retain(|b| b.native == id);
                mpv.command("playlist-clear", &[])?;
                if let Some(key) = next {
                    self.insert(key, None)?;
                }
            }
            Action::Seek(key, percent) => {
                let id = self.current_id()?;
                let binding = self
                    .bindings
                    .iter_mut()
                    .find(|b| b.native == id && b.key.entry == key.entry)
                    .ok_or("lost active entry")?;
                mpv.command("seek", &[&percent.to_string(), "absolute-percent+exact"])?;
                binding.key = key;
            }
            Action::Mute(mute) => mpv.set_property("mute", if mute { "yes" } else { "no" })?,
            Action::Volume(volume) => mpv.set_property("volume", volume)?,
            Action::Pause(pause) => mpv.set_property("pause", if pause { "yes" } else { "no" })?,
            Action::Stop => {
                self.bindings.clear();
                mpv.command("stop", &[])?;
            }
        }
        Ok(())
    }
    fn insert(&mut self, key: Key, replace: Option<f64>) -> Result<()> {
        if key.entry.track >= self.player.media().files.len() as u64 {
            return Err("no source".into());
        }
        let mpv = self.player.mpv();
        let url = format!("jfprobe://{}/{}", key.entry.track, key.generation);
        if let Some(seconds) = replace {
            if seconds == 0. {
                mpv.command("loadfile", &[&url, "replace"])?;
            } else {
                mpv.command(
                    "loadfile",
                    &[&url, "replace", "-1", &format!("start={seconds:.6}")],
                )?;
            }
        } else {
            mpv.command("loadfile", &[&url, "append"])?;
        }
        let last = mpv.get_property::<i64>("playlist-count")? - 1;
        let native = mpv.get_property::<i64>(&format!("playlist/{last}/id"))?;
        self.bindings.push(Binding {
            native,
            key,
            stream: key.generation,
        });
        Ok(())
    }
    pub fn snapshot(&self) -> Snapshot {
        let mpv = self.player.mpv();
        let format = |prefix: &str| Format {
            rate: mpv
                .get_property::<i64>(&format!("{prefix}/samplerate"))
                .ok()
                .and_then(|v| v.try_into().ok()),
            sample: mpv.get_property(&format!("{prefix}/format")).ok(),
            channels: mpv.get_property(&format!("{prefix}/channels")).ok(),
        };
        Snapshot {
            duration: mpv.get_property("duration").ok(),
            position: mpv.get_property("time-pos").unwrap_or_default(),
            volume: mpv.get_property("volume").unwrap_or_default(),
            muted: prop(mpv, "mute") == "yes",
            source: format("audio-params"),
            output: format("audio-out-params"),
            codec: mpv.get_property("current-tracks/audio/codec").ok(),
            driver: mpv.get_property("current-ao").ok(),
            direct_play: Some(true),
            ..Snapshot::default()
        }
    }

    pub fn poll(&self) -> Result<Option<Notice>> {
        use ffi::*;
        // libmpv2 Event discards playlist_entry_id. Read the corresponding
        // client.h union here, copying all data before the next mpv_wait_event.
        // SAFETY: sole event consumer, live context, payload type selected by
        // event_id. All strings are borrowed only during this call.
        unsafe {
            let raw = &*mpv_wait_event(self.player.mpv().ctx.as_ptr(), 0.);
            let notice = match raw.event_id {
                ffi::mpv_event_id_MPV_EVENT_NONE => return Ok(None),
                ffi::mpv_event_id_MPV_EVENT_START_FILE => {
                    Notice::Start((*raw.data.cast::<mpv_event_start_file>()).playlist_entry_id)
                }
                ffi::mpv_event_id_MPV_EVENT_END_FILE => {
                    let end = &*raw.data.cast::<mpv_event_end_file>();
                    if end.error == libmpv2::mpv_error::AoInitFailed {
                        return Err(
                            "audio device rejected the requested WASAPI configuration".into()
                        );
                    }
                    Notice::End(end.playlist_entry_id, end.reason)
                }
                ffi::mpv_event_id_MPV_EVENT_PLAYBACK_RESTART => Notice::Restart,
                ffi::mpv_event_id_MPV_EVENT_PROPERTY_CHANGE => {
                    Notice::Property(raw.reply_userdata as usize)
                }
                ffi::mpv_event_id_MPV_EVENT_QUEUE_OVERFLOW => {
                    return Err("MPV event overflow".into());
                }
                ffi::mpv_event_id_MPV_EVENT_SHUTDOWN => {
                    return Err("unexpected MPV shutdown".into());
                }
                ffi::mpv_event_id_MPV_EVENT_LOG_MESSAGE => {
                    let msg = &*raw.data.cast::<mpv_event_log_message>();
                    if CStr::from_ptr(msg.prefix).to_bytes() == b"ao/wasapi" {
                        let text = CStr::from_ptr(msg.text).to_string_lossy();
                        if text.starts_with("Accepted as ") {
                            for mode in ["shared", "exclusive"] {
                                if text.trim_end().ends_with(&format!("({mode})")) {
                                    println!("wasapi-accepted={mode}");
                                }
                            }
                        }
                    }
                    Notice::Other
                }
                ffi::mpv_event_id_MPV_EVENT_FILE_LOADED => {
                    println!("file-loaded");
                    Notice::Other
                }
                ffi::mpv_event_id_MPV_EVENT_SEEK => {
                    println!("seek");
                    Notice::Other
                }
                ffi::mpv_event_id_MPV_EVENT_AUDIO_RECONFIG => {
                    println!("audio-reconfig");
                    Notice::Other
                }
                _ => Notice::Other,
            };
            Ok(Some(notice))
        }
    }
}

impl AudioEngine for Backend<'_> {
    fn apply(&mut self, action: Action) -> jellyfin_music_core::app::Result {
        self.execute(action).map_err(|_| "MPV command failed")
    }
}
