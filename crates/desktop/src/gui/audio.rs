use super::tr;
use super::{View, display, update_time};
use crate::{
    Backend, Controller, Event, Media, Message, Notice, Output, Player, Result, State, open_mpv,
};
use jellyfin_music_core::{
    Original,
    app::{Command, Snapshot},
    jellyfin::{Report, Session},
    queue::{Queue, Repeat},
    storage::{Checkpoint, Database},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use tokio::runtime::Handle;

pub(crate) enum Request {
    Start(Queue),
    Control(Command),
    Toggle,
    Shuffle,
    Repeat,
    Mute,
    ShowQueue(bool),
    Range(usize),
    Edit(i32, usize, i32),
    Reconcile(std::collections::HashSet<u64>),
}
pub(super) struct Worker {
    tx: SyncSender<Message>,
    closed: Arc<AtomicBool>,
    join: thread::JoinHandle<()>,
}
impl Worker {
    pub fn spawn(session: Session, db: Database, restore: Option<Checkpoint>, view: View) -> Self {
        let runtime = Handle::current();
        let (tx, rx) = mpsc::sync_channel(32);
        let closed = Arc::<AtomicBool>::default();
        let worker = Owner {
            runtime,
            session,
            db,
            view,
            closed: closed.clone(),
            tx: tx.clone(),
        };
        let join = thread::spawn(move || {
            if worker.run(rx, restore).is_err() {
                worker.view.error(tr(
                    "Не удалось запустить воспроизведение",
                    "Could not start playback",
                ));
            }
        });
        Self { tx, closed, join }
    }
    pub fn send(&self, request: Request) -> bool {
        self.tx.try_send(Message::Gui(Box::new(request))).is_ok()
    }
    pub async fn shutdown(self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.tx.try_send(Message::Wake);
        let _ = tokio::task::spawn_blocking(move || self.join.join()).await;
    }
}

struct Owner {
    runtime: Handle,
    session: Session,
    db: Database,
    view: View,
    closed: Arc<AtomicBool>,
    tx: SyncSender<Message>,
}
type App<'a> = Controller<Backend<'a>>;
enum Background {
    Save(Checkpoint),
    Send(Arc<Original>, f64, Report),
}

fn handle(app: &mut App<'_>, request: Request, revision: i32) -> jellyfin_music_core::app::Result {
    let command = match request {
        Request::Start(queue) => return app.start(queue, 0., true),
        Request::Toggle => {
            if app.wants_play() {
                Command::Pause
            } else {
                Command::Play
            }
        }
        Request::Shuffle => Command::Shuffle(!app.queue().shuffled()),
        Request::Mute => Command::Mute(!app.snapshot().muted),
        Request::Repeat => Command::Repeat(match app.queue().repeat {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }),
        Request::Control(Command::Enqueue(key, _)) if app.queue().current().is_none() => {
            return app.start(Queue::collection([key], false), 0., false);
        }
        Request::Control(cmd) => cmd,
        Request::Reconcile(ids) => return app.reconcile(&ids),
        Request::ShowQueue(_) | Request::Range(_) => return Ok(()),
        Request::Edit(expected, from, to) => {
            if expected != revision {
                return Err("queue changed");
            }
            let entry = app
                .queue()
                .upcoming()
                .nth(from)
                .ok_or("entry no longer present")?;
            if to < 0 {
                Command::Remove(entry.id)
            } else {
                Command::Reorder(entry.id, to as usize)
            }
        }
    };
    app.command(command)
}

impl Owner {
    fn run(&self, rx: mpsc::Receiver<Message>, restored: Option<Checkpoint>) -> Result<()> {
        let media = Media {
            server: self.session.reader().map_err(|_| "session unavailable")?,
            catalog: Some((self.runtime.clone(), self.db.clone())),
            files: vec![],
            bytes: 0.into(),
            failures: Default::default(),
            resolved: Default::default(),
        };
        let player = Player::new(open_mpv(Output::Shared)?, media, self.tx.clone())?;
        let mpv = player.mpv();
        mpv.observe_property("paused-for-cache", libmpv2::Format::String, 0)?;
        let mut app = Controller::new(Backend::new(&player));
        if let Some(state) = restored {
            state.restore(&mut app)?;
        } else {
            app.command(Command::Volume(100.))?;
        }
        let (tx, mut jobs) = tokio::sync::mpsc::channel::<Background>(16);
        let db = self.db.clone();
        let session = self.session.clone();
        let view = self.view.clone();
        let pending = self.runtime.spawn(async move {
            while let Some(job) = jobs.recv().await {
                match job {
                    Background::Save(state) => {
                        if db.checkpoint(state).await.is_err() {
                            view.error(tr(
                                "Не удалось сохранить позицию",
                                "Could not save playback position",
                            ));
                        }
                    }
                    Background::Send(file, position, report) => {
                        if session.report(&file, position, report).await.is_err() {
                            view.error(tr(
                                "Не удалось отправить статус воспроизведения",
                                "Could not report playback status",
                            ));
                        }
                    }
                }
            }
        });
        // An unavailable server must not stall the MPV event loop on a full mailbox.
        let report = |event| {
            if tx.try_send(event).is_err() {
                self.view.error(tr(
                    "Не удалось отправить статус воспроизведения",
                    "Could not report playback status",
                ));
            }
        };
        let mut started = None;
        let mut active: Option<(u64, Arc<Original>)> = None;
        let mut retry: Option<(Instant, jellyfin_music_core::app::Key)> = None;
        let mut delay = 1;
        let mut last_report = Instant::now();
        let mut last_checkpoint = Instant::now();
        let mut last_pos = 0.;
        let mut tick = Instant::now();
        let mut last_view = None;
        let mut pending_queue = false;
        let mut queue_open = false;
        let mut first = 0;
        let mut revision = 0_i32;
        while !self.closed.load(Ordering::Acquire) {
            let wait = if let Some((at, _)) = retry {
                Some(at.saturating_duration_since(Instant::now()))
            } else if app.state() == State::Playing {
                Some(tick.saturating_duration_since(Instant::now()))
            } else {
                None
            };
            let msg = if let Some(timeout) = wait {
                match rx.recv_timeout(timeout) {
                    Ok(msg) => msg,
                    Err(RecvTimeoutError::Timeout) => Message::Wake,
                    Err(e) => return Err(e.into()),
                }
            } else {
                rx.recv()?
            };
            let mut dirty = false;
            let mut save = false;
            let mut progress = false;
            let mut failed = false;
            while let Some(event) = app.engine().poll()? {
                match event {
                    Notice::Start(id) => started = Some(id),
                    Notice::Restart => {
                        if let Some(binding) = started.and_then(|id| app.engine().lookup(id))
                            && app.active() == Some(binding.key)
                        {
                            app.observe(binding.key, app.engine().snapshot());
                            app.event(binding.key, Event::Ready)?;
                            dirty = true;
                            progress = true;
                        }
                    }
                    Notice::Property(_) => {
                        if let Some(binding) = started.and_then(|id| app.engine().lookup(id))
                            && app.active() == Some(binding.key)
                        {
                            let stalled = crate::prop(mpv, "paused-for-cache") == "yes";
                            if stalled && mpv.get_property::<f64>("time-pos").is_ok() {
                                app.observe(binding.key, app.engine().snapshot());
                            }
                            app.event(binding.key, Event::Buffering(stalled))?;
                            dirty = true;
                        }
                    }
                    Notice::End(id, reason) => {
                        if started == Some(id) {
                            started = None
                        }
                        let Some(binding) = app.engine().lookup(id) else {
                            continue;
                        };
                        if app.active() != Some(binding.key) {
                            continue;
                        }
                        let failure = player.media().failure(binding.stream);
                        if failure == Some(jellyfin_music_core::INTERRUPTED) {
                            app.event(binding.key, Event::Disconnected)?;
                            if app.wants_play() {
                                retry = Some((
                                    Instant::now() + Duration::from_secs(delay),
                                    binding.key,
                                ));
                                delay = (delay * 2).min(30);
                            }
                        } else if failure.is_some() || reason == libmpv2::mpv_end_file_reason::Error
                        {
                            app.event(binding.key, Event::Failed)?;
                            failed = true;
                            self.view.error(tr(
                                "Трек недоступен. Можно перейти к следующему.",
                                "Track unavailable. Try skipping to the next track.",
                            ));
                        } else if reason == libmpv2::mpv_end_file_reason::Eof {
                            last_pos = app.snapshot().duration.unwrap_or(last_pos);
                            app.event(binding.key, Event::Eof)?;
                            delay = 1;
                        }
                        pending_queue = true;
                        dirty = true;
                    }
                    Notice::Other => {}
                }
            }
            if let Message::Gui(request) = msg {
                if let Request::ShowQueue(open) = *request {
                    queue_open = open;
                    first = 0;
                } else if let Request::Range(start) = *request {
                    first = start;
                }
                pending_queue |= matches!(
                    *request,
                    Request::ShowQueue(true)
                        | Request::Range(_)
                        | Request::Edit(..)
                        | Request::Start(_)
                        | Request::Control(
                            Command::Next
                                | Command::Previous
                                | Command::Enqueue(..)
                                | Command::Reorder(..)
                                | Command::Remove(_)
                        )
                        | Request::Reconcile(_)
                        | Request::Shuffle
                );
                save = !matches!(
                    *request,
                    Request::ShowQueue(_)
                        | Request::Range(_)
                        | Request::Control(Command::Seek(_) | Command::Volume(_))
                );
                progress = matches!(
                    *request,
                    Request::Toggle
                        | Request::Mute
                        | Request::Control(Command::Play | Command::Pause)
                );
                if let Err(reason) = handle(&mut app, *request, revision)
                    && reason != "no adjacent entry"
                {
                    self.view
                        .error(tr("Не удалось выполнить команду", "Command failed"));
                }
                dirty = true;
            }
            if let Some((at, key)) = retry {
                if app.active() != Some(key) || app.state() != State::Recovering {
                    retry = None
                } else if at <= Instant::now() {
                    retry = None;
                    app.retry(key)?;
                    dirty = true;
                }
            }
            let binding = started
                .and_then(|id| app.engine().lookup(id))
                .filter(|b| app.active() == Some(b.key));
            let stream = binding.map(|b| b.stream);
            if active.as_ref().is_some_and(|(id, _)| Some(*id) != stream) {
                if let Some((_, file)) = active.take() {
                    report(Background::Send(file, last_pos, Report::Stopped { failed }));
                }
                last_pos = 0.;
            }
            if dirty
                && let Some(b) = binding
                && mpv.get_property::<f64>("time-pos").is_ok()
            {
                app.observe(b.key, app.engine().snapshot());
            }
            if app.state() == State::Playing && tick <= Instant::now() {
                tick = Instant::now() + Duration::from_millis(200);
                if let Some(b) = binding
                    && let Ok(pos) = mpv.get_property::<f64>("time-pos")
                {
                    app.position(b.key, pos);
                    update_time(&self.view, app.snapshot());
                }
            }
            let snap = app.snapshot();
            if binding.is_some() {
                last_pos = snap.position;
            }
            let source =
                stream.and_then(|id| player.media().resolved.lock().ok()?.get(&id).cloned());
            if let (None, State::Playing, Some(stream), Some(file)) =
                (&active, app.state(), stream, &source)
            {
                report(Background::Send(
                    file.clone(),
                    snap.position,
                    Report::Playing,
                ));
                active = Some((stream, file.clone()));
                last_report = Instant::now();
                save = true;
            } else if let Some((_, file)) = &active
                && (progress
                    || (app.state() == State::Playing
                        && last_report.elapsed() >= Duration::from_secs(10)))
            {
                let report = Report::Progress {
                    paused: !app.wants_play(),
                    muted: snap.muted,
                    volume: snap.volume.round() as u8,
                };
                let _ = tx.try_send(Background::Send(file.clone(), snap.position, report));
                last_report = Instant::now();
            }
            if dirty {
                let track = app.queue().current().map(|e| e.track);
                if track != last_view {
                    last_view = track;
                    self.view.track(track);
                    pending_queue = true;
                }
                display(
                    &self.view,
                    snap,
                    app.queue(),
                    source.as_deref(),
                    app.wants_play(),
                );
            }
            if pending_queue && queue_open {
                pending_queue = false;
                revision = revision.wrapping_add(1);
                let mut queue = app.queue().upcoming();
                let count = queue.len();
                first = first.min(count.saturating_sub(1));
                let keys = queue
                    .by_ref()
                    .skip(first)
                    .take(100)
                    .map(|e| e.track)
                    .collect();
                self.view.upcoming(keys, first, count, revision);
            }
            if app.queue().current().is_some()
                && (save
                    || (app.state() == State::Playing
                        && last_checkpoint.elapsed() >= Duration::from_secs(30)))
            {
                let _ = tx.try_send(Background::Save(checkpoint(&app)));
                last_checkpoint = Instant::now();
            }
        }
        if app.queue().current().is_some()
            && let Some(key) = app.active()
            && let Ok(pos) = mpv.get_property::<f64>("time-pos")
        {
            app.position(key, pos);
        }
        let final_state = app.queue().current().map(|_| checkpoint(&app));
        if let Some((_, file)) = active {
            report(Background::Send(
                file,
                last_pos,
                Report::Stopped { failed: false },
            ));
        }
        app.command(Command::Shutdown)?;
        drop(tx);
        self.runtime.block_on(async {
            let mut pending = pending;
            if tokio::time::timeout(Duration::from_secs(4), &mut pending)
                .await
                .is_err()
            {
                pending.abort();
                let _ = pending.await;
            }
            // No older checkpoint can overtake this one, even if a report timed out.
            if let Some(state) = final_state
                && self.db.checkpoint(state).await.is_err()
            {
                self.view.error(tr(
                    "Не удалось сохранить позицию",
                    "Could not save playback position",
                ));
            }
        });
        Ok(())
    }
}
fn checkpoint(app: &App<'_>) -> Checkpoint {
    let Snapshot {
        position,
        volume,
        muted,
        ..
    } = *app.snapshot();
    Checkpoint {
        queue: app.queue().clone(),
        position,
        volume,
        muted,
    }
}
