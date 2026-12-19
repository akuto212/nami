//! Serial playback controller. The engine mirrors only current and prepared.
use crate::queue::{Entry, EntryId, Queue, Repeat, TrackId};

pub type Result = std::result::Result<(), &'static str>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub entry: Entry,
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Load(Key, f64, bool),
    Prepare(Option<Key>),
    Seek(Key, f64),
    Pause(bool),
    Volume(f64),
    Mute(bool),
    Stop,
}

pub trait AudioEngine {
    fn apply(&mut self, action: Action) -> Result;
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    Play,
    Pause,
    Next,
    Previous,
    Seek(f64),
    Volume(f64),
    Mute(bool),
    Enqueue(TrackId, bool),
    ReplaceUpcoming(Option<TrackId>),
    Reorder(EntryId, usize),
    Remove(EntryId),
    Shuffle(bool),
    Repeat(Repeat),
    Stop,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    Ready,
    Buffering(bool),
    Eof,
    Failed,
    Disconnected,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum State {
    #[default]
    Idle,
    Loading,
    Playing,
    Paused,
    Buffering,
    Recovering,
    Error,
    ShuttingDown,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Format {
    pub rate: Option<u32>,
    pub sample: Option<String>,
    pub channels: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Snapshot {
    pub state: State,
    pub key: Option<Key>,
    pub position: f64,
    pub duration: Option<f64>,
    pub volume: f64,
    pub muted: bool,
    pub buffering: bool,
    pub codec: Option<String>,
    pub source: Format,
    pub output: Format,
    pub driver: Option<String>,
    pub direct_play: Option<bool>,
    pub error: Option<&'static str>,
}

pub struct Controller<E> {
    engine: E,
    queue: Queue,
    snapshot: Snapshot,
    generation: u64,
    prepared: Option<Key>,
    ready: bool,
    pending_seek: Option<f64>,
    wants_play: bool,
    disconnected: bool,
}

impl<E: AudioEngine> Controller<E> {
    pub fn new(engine: E) -> Self {
        Self {
            engine,
            queue: Queue::default(),
            snapshot: Snapshot::default(),
            generation: 0,
            prepared: None,
            ready: false,
            pending_seek: None,
            wants_play: false,
            disconnected: false,
        }
    }
    pub fn engine(&self) -> &E {
        &self.engine
    }
    pub fn queue(&self) -> &Queue {
        &self.queue
    }
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
    pub fn state(&self) -> State {
        self.snapshot.state
    }
    pub fn wants_play(&self) -> bool {
        self.wants_play
    }
    pub fn position(&mut self, key: Key, seconds: f64) {
        if self.active() == Some(key) && !self.disconnected && seconds.is_finite() && seconds >= 0.
        {
            self.snapshot.position = seconds;
        }
    }
    pub fn reconcile(&mut self, available: &std::collections::HashSet<TrackId>) -> Result {
        self.queue.reconcile(available, true);
        self.prepare()
    }
    pub fn active(&self) -> Option<Key> {
        self.snapshot.key
    }
    fn issue(&mut self, entry: Entry) -> Key {
        self.generation += 1;
        Key {
            entry,
            generation: self.generation,
        }
    }
    fn apply(&mut self, action: Action) -> Result {
        if let Err(reason) = self.engine.apply(action) {
            self.snapshot.state = State::Error;
            self.snapshot.error = Some(reason);
            self.snapshot.key = None;
            self.prepared = None;
            self.ready = false;
            self.disconnected = false;
            let _ = self.engine.apply(Action::Stop);
            return Err(reason);
        }
        Ok(())
    }
    pub fn start(&mut self, queue: Queue, seconds: f64, play: bool) -> Result {
        if self.state() == State::ShuttingDown
            || !seconds.is_finite()
            || seconds < 0.
            || queue.current().is_none()
        {
            return Err("invalid start");
        }
        self.queue = queue;
        self.wants_play = play;
        self.load(seconds)
    }
    fn reset(&mut self, key: Option<Key>, position: f64) {
        self.pending_seek = None;
        self.prepared = None;
        self.ready = false;
        self.disconnected = false;
        self.snapshot = Snapshot {
            key,
            position,
            state: if key.is_some() {
                State::Loading
            } else {
                State::Idle
            },
            volume: self.snapshot.volume,
            muted: self.snapshot.muted,
            ..Snapshot::default()
        };
    }
    fn load(&mut self, seconds: f64) -> Result {
        let entry = self.queue.current().ok_or("no current item")?;
        let key = self.issue(entry);
        self.reset(Some(key), seconds);
        self.apply(Action::Load(key, seconds, !self.wants_play))
    }
    fn prepare(&mut self) -> Result {
        if !self.ready {
            return Ok(());
        }
        let entry = self.queue.next_entry(true);
        if entry != self.prepared.map(|v| v.entry) {
            let next = entry.map(|e| self.issue(e));
            self.apply(Action::Prepare(next))?;
            self.prepared = next;
        }
        Ok(())
    }
    fn update_state(&mut self) {
        self.snapshot.state = if self.disconnected && self.wants_play {
            State::Recovering
        } else if !self.wants_play {
            State::Paused
        } else if self.snapshot.buffering {
            State::Buffering
        } else if self.ready {
            State::Playing
        } else {
            State::Loading
        };
    }
    pub fn retry(&mut self, key: Key) -> Result {
        if self.active() == Some(key) && self.state() == State::Recovering {
            self.load(self.snapshot.position)
        } else {
            Ok(())
        }
    }
    pub fn command(&mut self, cmd: Command) -> Result {
        use Command::*;
        if self.state() == State::ShuttingDown {
            return Err("closed");
        }
        match cmd {
            Stop | Shutdown => {
                self.wants_play = false;
                self.reset(None, 0.);
                self.apply(Action::Stop)?;
                if cmd == Shutdown {
                    self.snapshot.state = State::ShuttingDown
                }
                return Ok(());
            }
            Play | Pause => {
                self.wants_play = cmd == Play;
                if self.disconnected || self.active().is_none() {
                    if self.wants_play {
                        return self.load(self.snapshot.position);
                    }
                    if self.disconnected {
                        self.update_state()
                    }
                    return Ok(());
                }
                self.apply(Action::Pause(!self.wants_play))?;
                self.update_state();
            }
            Next | Previous => {
                if if cmd == Next {
                    self.queue.advance(false)
                } else {
                    self.queue.back()
                } {
                    return self.load(0.);
                }
                return Err("no adjacent entry");
            }
            Seek(n) if (0.0..=100.0).contains(&n) && !self.disconnected => {
                let entry = self.active().ok_or("no track")?.entry;
                if !self.ready {
                    self.pending_seek = Some(n);
                    return Ok(());
                }
                let key = self.issue(entry);
                self.apply(Action::Seek(key, n))?;
                self.snapshot.key = Some(key);
                self.ready = false;
                self.snapshot.state = State::Loading;
                self.snapshot.buffering = false;
            }
            Volume(n) if (0.0..=100.0).contains(&n) => {
                self.apply(Action::Volume(n))?;
                self.snapshot.volume = n;
            }
            Mute(v) => {
                self.apply(Action::Mute(v))?;
                self.snapshot.muted = v;
            }
            ReplaceUpcoming(track) => {
                self.queue.clear_pending();
                if let Some(id) = track {
                    self.queue.enqueue(id, false);
                }
            }
            Enqueue(track, first) => {
                self.queue.enqueue(track, first);
            }
            Reorder(id, to) => {
                if !self.queue.reorder(id, to) {
                    return Err("invalid move");
                }
            }
            Remove(id) => {
                if !self.queue.remove(id) {
                    return Err("invalid removal");
                }
            }
            Shuffle(on) => self.queue.shuffle(on),
            Repeat(mode) => self.queue.repeat = mode,
            _ => return Err("invalid command or playback state"),
        }
        self.prepare()
    }
    // A worker supplies fresh MPV properties only for the matching generation.
    pub fn observe(&mut self, key: Key, values: Snapshot) {
        if self.active() == Some(key) && !self.disconnected {
            self.snapshot = Snapshot {
                key: Some(key),
                state: self.state(),
                buffering: self.snapshot.buffering,
                error: self.snapshot.error,
                ..values
            };
        }
    }
    pub fn event(&mut self, key: Key, event: Event) -> Result {
        if self.active() != Some(key) || self.disconnected {
            return Ok(());
        }
        match event {
            Event::Ready => {
                self.ready = true;
                if let Some(percent) = self.pending_seek.take() {
                    return self.command(Command::Seek(percent));
                }
                self.update_state();
                self.prepare()?;
            }
            Event::Buffering(on) => {
                self.snapshot.buffering = on;
                self.update_state();
            }
            Event::Disconnected | Event::Failed => {
                self.apply(Action::Stop)?;
                self.ready = false;
                self.prepared = None;
                self.snapshot.buffering = false;
                if event == Event::Disconnected {
                    self.disconnected = true;
                    self.update_state();
                } else {
                    self.snapshot.state = State::Error;
                    self.snapshot.error = Some("playback failed");
                    self.snapshot.key = None;
                }
            }
            Event::Eof => {
                let prepared = self.prepared.take();
                if !self.queue.advance(true) {
                    self.wants_play = false;
                    self.reset(None, 0.);
                } else if let Some(next) =
                    prepared.filter(|v| Some(v.entry) == self.queue.current())
                {
                    // MPV already owns this transition. Do not send another load.
                    self.reset(Some(next), 0.);
                } else {
                    self.load(0.)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
