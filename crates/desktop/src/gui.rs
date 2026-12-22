//! Native Slint window. The UI holds presentation data and forwards intents.
mod audio;
mod library;
mod platform;
mod preferences;
#[cfg(test)]
mod tests;
pub(crate) use audio::Request;
use audio::Worker;
use nami_core::{
    Original,
    app::{Command, Snapshot, State},
    artwork::Artwork,
    jellyfin::{Client, Error, Item, Result, Session},
    lyrics,
    queue::Queue,
    settings::{Paths, Settings},
    storage::Database,
    sync::{Status, Synchronizer},
};
use slint::{
    Color, ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel,
};
use std::{sync::Arc, time::Duration};
use tokio::{sync::mpsc, task::JoinHandle};
slint::include_modules!();

fn tr(ru: &'static str, en: &'static str) -> &'static str {
    if platform::russian() { ru } else { en }
}

enum Intent {
    Login(String, String, String),
    Logout,
    Refresh,
    Wave,
    Library(library::Action),
    Setting(String, String),
    Action(Request),
    Current(Option<u64>),
    Upcoming(Vec<u64>, usize, usize, i32),
    Page(i32),
    Like,
    Sync(Status),
}

#[derive(Clone)]
struct View {
    media: std::sync::Weak<std::sync::OnceLock<platform::Media>>,
    ui: slint::Weak<AppWindow>,
    tx: mpsc::Sender<Intent>,
}
impl View {
    fn show(&self, f: impl FnOnce(AppWindow) + Send + 'static) {
        let _ = self.ui.upgrade_in_event_loop(f);
    }
    fn error(&self, text: &'static str) {
        self.show(move |ui| ui.set_error(text.into()));
    }
    fn send(&self, msg: Intent) {
        if self.tx.try_send(msg).is_err() {
            self.error(tr(
                "Команда не выполнена. Попробуйте ещё раз.",
                "Command failed. Please try again.",
            ))
        }
    }
    fn track(&self, key: Option<u64>) {
        self.send(Intent::Current(key));
    }
    fn upcoming(&self, keys: Vec<u64>, first: usize, count: usize, revision: i32) {
        self.send(Intent::Upcoming(keys, first, count, revision));
    }
}

fn clock(seconds: f64) -> String {
    let seconds = (seconds.max(0.) * 1000.).round() as u64 / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
static MEASURED_POSITION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn update_time(view: &View, snap: &Snapshot) {
    let playing = snap.state == State::Playing;
    let position = snap.position;
    #[cfg(test)]
    MEASURED_POSITION.store(position.to_bits(), std::sync::atomic::Ordering::Relaxed);
    let seconds = snap.position as f32;
    let total = snap.duration.unwrap_or_default() as f32;
    let progress = snap
        .duration
        .filter(|n| *n > 0.)
        .map_or(0., |n| (snap.position / n).clamp(0., 1.)) as f32;
    view.show(move |ui| {
        // Updating the progress binding schedules redraws even on a hidden swap chain.
        // On restore the next audio tick catches up. Pauses still publish the final position.
        if playing && ui.window().is_minimized() {
            return;
        }
        let p = ui.global::<Playback>();
        p.set_elapsed(clock(position).into());
        p.set_progress(progress);
        p.set_total(total);
        p.set_seconds(seconds);
        if ui.get_page() == 2 {
            current_line(&ui, seconds);
        }
    });
}

fn at_or_after(position: f32, stamp: f32) -> bool {
    // LRC is stored in integer milliseconds. MPV may return a position
    // a fraction of a sample before an exact seek target on pause.
    stamp >= 0. && (stamp * 1000.).round() <= (position * 1000.).round()
}
fn current_line(ui: &AppWindow, seconds: f32) {
    let lines = ui.get_lyrics();
    let (mut lo, mut hi) = (0, lines.row_count());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if lines
            .row_data(mid)
            .is_some_and(|row| at_or_after(seconds, row.seconds))
        {
            lo = mid + 1
        } else {
            hi = mid;
        }
    }
    ui.set_active_line(lo as i32 - 1);
}

fn display(view: &View, snap: &Snapshot, queue: &Queue, file: Option<&Original>, playing: bool) {
    let (wave, shuffle, repeat) = (queue.is_wave(), queue.shuffled(), queue.repeat as i32);
    let audio = file.map(Original::audio);
    let codec = audio
        .and_then(|v| v.codec.as_deref())
        .or(snap.codec.as_deref())
        .unwrap_or("—")
        .to_uppercase();
    let rate = |v: Option<u32>| {
        v.map_or(tr("неизвестно", "unknown").to_string(), |n| {
            format!("{n} {}", tr("Гц", "Hz"))
        })
    };
    let container = file.and_then(Original::container).unwrap_or("—");
    let source_channels = audio.and_then(|v| v.channels).map_or_else(
        || snap.source.channels.clone().unwrap_or_else(|| "—".into()),
        |n| format!("{n} {}", tr("кан.", "ch")),
    );
    let input = rate(audio.and_then(|v| v.sample_rate));
    let decoded = rate(snap.source.rate);
    let decoder = snap.codec.as_deref().unwrap_or("—");
    let bits = audio
        .and_then(|v| v.bit_depth)
        .map_or("—".to_string(), |n| format!("{n} {}", tr("бит", "bit")));
    let bitrate = audio.and_then(|v| v.bit_rate).map_or("—".to_string(), |n| {
        format!("{} {}", n / 1000, tr("кбит/с", "kbps"))
    });
    let output = rate(snap.output.rate);
    let format = snap.output.sample.as_deref().unwrap_or("—");
    let channels = snap.output.channels.as_deref().unwrap_or("—");
    let driver = snap.driver.as_deref().unwrap_or("—");
    let method = if snap.direct_play == Some(true) && file.is_some() {
        "Direct Play"
    } else if snap.state == State::Error {
        tr("ошибка", "error")
    } else {
        tr("неизвестно", "unknown")
    };
    let output_label = tr("Вывод", "Output");
    let gain = tr("ReplayGain выключен", "ReplayGain off");
    let details = format!(
        "Jellyfin · {codec} ({container}) · {method}\n{input} · {bits} · {bitrate} · {source_channels}\nMPV · {decoder} · {decoded}\n\n{output_label} · {driver}\n{output} · {format} · {channels}\n{gain}"
    );
    let duration = snap.duration.map_or_else(|| "—".into(), clock);
    let (volume, muted, loaded) = (snap.volume as f32, snap.muted, queue.current().is_some());
    let state = snap.state;
    update_time(view, snap);
    let media = view.media.clone();
    view.show(move |ui| {
        let p = ui.global::<Playback>();
        if let Some(owner) = media.upgrade()
            && let Some(media) = owner.get()
        {
            let _ = media.state(loaded, state);
        }
        p.set_loaded(loaded);
        p.set_playing(playing && !matches!(state, State::Idle | State::Error));
        p.set_wave(wave);
        p.set_shuffled(shuffle);
        p.set_repeat_mode(repeat);
        p.set_volume(volume);
        p.set_muted(muted);
        p.set_duration(duration.into());
        p.set_codec(codec.into());
        p.set_details(details.into());
        if state == State::Recovering {
            ui.set_error(tr("Восстановление соединения…", "Reconnecting…").into());
        } else if ui.get_error() == tr("Восстановление соединения…", "Reconnecting…")
        {
            ui.set_error("".into());
        }
    });
}

fn error_text(error: Error) -> &'static str {
    match error {
        Error::Address => tr(
            "Укажите HTTPS-адрес сервера Jellyfin",
            "Enter the HTTPS address of your Jellyfin server",
        ),
        Error::Transport | Error::Unavailable => tr(
            "Нет соединения. Проверьте адрес, сеть и сертификат TLS.",
            "Connection failed. Check the address, network and TLS certificate.",
        ),
        Error::Credentials => tr(
            "Проверьте имя пользователя и пароль",
            "Check your username and password",
        ),
        Error::Expired => tr(
            "Сессия истекла. Войдите снова.",
            "Session expired. Please sign in again.",
        ),
        Error::Vault => tr(
            "Хранилище учётных данных Windows недоступно",
            "Windows Credential Manager is unavailable",
        ),
        Error::Denied => tr("Нет доступа к этому объекту", "Access denied"),
        Error::Missing => tr("Трек недоступен", "Track unavailable"),
        Error::Storage => tr(
            "Не удалось обратиться к локальным данным",
            "Cannot access local data",
        ),
        Error::Protocol => tr(
            "Неожиданный ответ Jellyfin",
            "Unexpected response from Jellyfin",
        ),
        Error::Cancelled => tr("Операция отменена", "Operation canceled"),
    }
}

fn model<T: Clone + 'static>(rows: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(rows))
}
fn artist(item: &Item) -> String {
    item.artist_items
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

async fn rows(db: &Database, keys: Vec<u64>) -> Result<Vec<(u64, String, String, String)>> {
    let items = db.items(keys).await?;
    Ok(items
        .into_iter()
        .map(|(key, item)| {
            let time = clock(item.run_time_ticks.unwrap_or_default() as f64 / 1e7);
            (key, artist(&item), item.name, time)
        })
        .collect())
}
fn track_rows(rows: Vec<(u64, String, String, String)>) -> ModelRc<TrackRow> {
    model(
        rows.into_iter()
            .map(|(key, artist, title, time)| TrackRow {
                key: key.to_string().into(),
                title: title.into(),
                artist: artist.into(),
                time: time.into(),
            })
            .collect(),
    )
}

struct Connected {
    session: Session,
    db: Database,
    sync: Synchronizer,
    watcher: JoinHandle<()>,
    worker: Worker,
    current: Option<u64>,
    art: Arc<Artwork>,
    cover: Option<JoinHandle<()>>,
    page: i32,
    browser: library::Browser,
    lyric_job: Option<JoinHandle<()>>,
}
impl Connected {
    async fn start(
        paths: &Paths,
        settings: &Settings,
        session: Session,
        view: &View,
    ) -> Result<Self> {
        let db = Database::open(paths.data.clone(), session.account()).await?;
        let restored = db.restore().await?;
        let art = Arc::new(Artwork::new(paths, db.clone(), session.clone())?);
        let sync = Synchronizer::start(
            db.clone(),
            session.clone(),
            settings
                .enabled_libraries
                .as_ref()
                .map(|s| s.iter().cloned().collect()),
        )?;
        preferences::apply(view, settings, &sync);
        let worker = Worker::spawn(session.clone(), db.clone(), restored, view.clone());
        let mut status = sync.status();
        let tx = view.tx.clone();
        let watcher = tokio::spawn(async move {
            loop {
                let state = *status.borrow_and_update();
                if tx.send(Intent::Sync(state)).await.is_err() || status.changed().await.is_err() {
                    break;
                }
            }
        });
        view.show(|ui| {
            ui.set_synced(false);
            ui.set_signed_in(true);
            ui.set_busy(false);
            ui.set_error("".into());
            ui.set_page(0);
            ui.set_nav(false);
        });
        Ok(Self {
            session,
            db,
            sync,
            watcher,
            worker,
            current: None,
            art,
            cover: None,
            page: 0,
            browser: Default::default(),
            lyric_job: None,
        })
    }
    async fn logout(self, view: &View, paths: &Paths, settings: &mut Settings) {
        let result = self.stop(true).await;
        let media = view.media.clone();
        let deletion = paths.forget(settings);
        view.show(move |ui| {
            ui.set_signed_in(false);
            if let Some(owner) = media.upgrade()
                && let Some(media) = owner.get()
            {
                let _ = media.clear();
            }
            ui.set_user("".into());
            ui.set_synced(false);
            ui.global::<Prefs>().set_libraries(ModelRc::default());
            ui.global::<Library>().set_choices(ModelRc::default());
            ui.set_busy(false);
            ui.global::<Library>().set_rows(ModelRc::default());
            ui.global::<Library>().set_term("".into());
            ui.global::<Library>().set_heading(LibraryRow::default());
            ui.set_lyrics(ModelRc::default());
            ui.set_upcoming(ModelRc::default());
            let p = ui.global::<Playback>();
            p.set_loaded(false);
            p.set_playing(false);
            p.set_liked(false);
            p.set_track_key("".into());
            p.set_title("".into());
            p.set_artist("".into());
            p.set_ambient(Color::default());
            p.set_codec("".into());
            p.set_details("".into());
            p.set_seconds(0.);
            p.set_progress(0.);
            ui.global::<Library>().set_count(0);
            ui.global::<Library>().set_problem("".into());
            ui.global::<Prefs>().set_status("".into());
            ui.global::<Upcoming>().set_count(0);
            ui.set_page(0);
            ui.set_nav(false);
            p.set_cover(Image::default());
            p.set_queue_open(false);
            ui.set_error(
                result
                    .and(deletion)
                    .err()
                    .map(error_text)
                    .unwrap_or_default()
                    .into(),
            );
        });
    }
    async fn stop(self, logout: bool) -> Result<()> {
        self.watcher.abort();
        drop(self.browser);
        if let Some(task) = self.lyric_job {
            task.abort();
        }
        drop(self.sync);
        if let Some(task) = self.cover {
            task.abort()
        }
        self.worker.shutdown().await;
        let closed = self.db.close().await;
        if logout {
            self.session.logout().await?
        }
        closed
    }
    async fn metadata(&mut self, view: &View, key: Option<u64>) -> Result<()> {
        self.current = key;
        if let Some(old) = self.cover.take() {
            old.abort();
        }
        let Some(key) = key else { return Ok(()) };
        let item = self.db.track(key).await?.ok_or(Error::Missing)?;
        let name = artist(&item);
        let title = item.name.clone();
        let liked = item.favorite();
        let album = item.album.clone().unwrap_or_default();
        let media = view.media.clone();
        view.show(move |ui| {
            let p = ui.global::<Playback>();
            if let Some(owner) = media.upgrade()
                && let Some(media) = owner.get()
            {
                let _ = media.track(&title, &name, &album);
            }
            p.set_track_key(key.to_string().into());
            p.set_artist(name.into());
            p.set_title(title.into());
            p.set_liked(liked);
            p.set_cover(Image::default());
            p.set_ambient(Color::default());
            ui.set_error("".into());
        });
        let image = item
            .image_tags
            .get("Primary")
            .map(|tag| (&item.id, tag))
            .or_else(|| {
                item.album_id
                    .as_ref()
                    .zip(item.album_primary_image_tag.as_ref())
            });
        if let Some((id, tag)) = image {
            let (id, tag) = (id.clone(), tag.clone());
            let art = self.art.clone();
            let ui = view.ui.clone();
            let media = view.media.clone();
            self.cover = Some(tokio::spawn(async move {
                let Ok(pixels) = art.get(&id, &tag, 408).await else {
                    return;
                };
                let mut rgb = [0u32; 3];
                let mut count = 0;
                for pixel in pixels.pixels().step_by(37) {
                    for i in 0..3 {
                        rgb[i] += pixel[i] as u32;
                    }
                    count += 1;
                }
                let [r, g, b] = rgb.map(|v| (v / count.max(1)) as u8);
                let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                    pixels.as_raw(),
                    pixels.width(),
                    pixels.height(),
                );
                let thumbnail = tokio::task::spawn_blocking(move || platform::thumbnail(&pixels))
                    .await
                    .ok()
                    .flatten();
                let _ = ui.upgrade_in_event_loop(move |ui| {
                    let p = ui.global::<Playback>();
                    if p.get_track_key().as_str() != key.to_string() {
                        return;
                    }
                    if let (Some(owner), Some(image)) = (media.upgrade(), thumbnail)
                        && let Some(media) = owner.get()
                    {
                        let _ = media.cover(image);
                    }
                    p.set_cover(Image::from_rgba8(buffer));
                    p.set_ambient(Color::from_argb_u8(33, r, g, b));
                });
            }));
        }
        if self.page == 2 {
            self.lyric_page(view);
        }
        Ok(())
    }
    fn lyric_page(&mut self, view: &View) {
        if let Some(task) = self.lyric_job.take() {
            task.abort();
        }
        view.show(|ui| {
            ui.set_lyrics(ModelRc::default());
            ui.set_active_line(-1);
        });
        let Some(key) = self.current else { return };
        let db = self.db.clone();
        let session = self.session.clone();
        let view = view.clone();
        self.lyric_job = Some(tokio::spawn(async move {
            let result = lyrics::load(&db, &session, key).await;
            view.show(move |ui| {
                if ui.get_page() != 2 || ui.global::<Playback>().get_track_key() != key.to_string()
                {
                    return;
                }
                let rows = match result {
                    Ok(Some(sheet)) => sheet
                        .lines
                        .into_iter()
                        .map(|line| LyricLine {
                            text: line.text.into(),
                            seconds: line.ms.map_or(-1., |v| v as f32 / 1000.),
                        })
                        .collect(),
                    other => vec![LyricLine {
                        text: other
                            .err()
                            .map(error_text)
                            .unwrap_or(tr("Текст не найден", "No lyrics found"))
                            .into(),
                        seconds: -1.,
                    }],
                };
                ui.set_lyrics(model(rows));
                current_line(&ui, ui.global::<Playback>().get_seconds());
            });
        }));
    }
    async fn dispatch(&mut self, view: &View, event: Intent) -> Result<()> {
        let request = match event {
            Intent::Action(req) => req,
            Intent::Wave => {
                let ids = self.db.wave_ids().await?;
                if ids.is_empty() {
                    view.error(tr(
                        "В выбранных библиотеках нет треков",
                        "No tracks in the selected libraries",
                    ));
                    return Ok(());
                }
                Request::Start(Queue::wave(ids))
            }
            Intent::Current(key) => return self.metadata(view, key).await,
            Intent::Upcoming(keys, first, count, revision) => {
                let rows = rows(&self.db, keys).await?;
                view.show(move |ui| {
                    let queue = ui.global::<Upcoming>();
                    queue.set_count(count as i32);
                    queue.set_offset(first as i32);
                    queue.set_revision(revision);
                    ui.set_upcoming(track_rows(rows))
                });
                return Ok(());
            }
            Intent::Like => {
                let key = self.current.ok_or(Error::Missing)?;
                let item = self.db.track(key).await?.ok_or(Error::Missing)?;
                let liked = !item.favorite();
                self.session.favorite(&item.id, liked).await?;
                view.show(move |ui| ui.global::<Playback>().set_liked(liked));
                self.sync.refresh();
                return Ok(());
            }

            Intent::Sync(Status::Finished(_, result)) => {
                result?;
                view.show(|ui| ui.set_synced(true));
                self.reload(view);
                if let Some(key) = self.current
                    && let Some(track) = self.db.track(key).await?
                {
                    view.show(move |ui| ui.global::<Playback>().set_liked(track.favorite()));
                }
                Request::Reconcile(self.db.wave_ids().await?.into_iter().collect())
            }
            Intent::Refresh => {
                self.sync.refresh();
                return Ok(());
            }
            _ => return Ok(()),
        };
        self.request(request)
    }
}

// Window close bypasses the bounded intent queue, including while a network
// request is in flight. Finish local credential and checkpoint writes.
async fn until_close<T>(
    closing: &mut tokio::sync::oneshot::Receiver<()>,
    work: impl Future<Output = T>,
) -> Option<T> {
    let mut work = std::pin::pin!(work);
    std::future::poll_fn(|cx| {
        if std::pin::Pin::new(&mut *closing).poll(cx).is_ready() {
            return std::task::Poll::Ready(None);
        }
        work.as_mut().poll(cx).map(Some)
    })
    .await
}

async fn coordinator(
    mut closing: tokio::sync::oneshot::Receiver<()>,
    placement: Arc<std::sync::OnceLock<Option<platform::Geometry>>>,
    view: View,
    mut rx: mpsc::Receiver<Intent>,
    paths: Paths,
    mut settings: Settings,
    root: Option<Vec<u8>>,
) {
    let mut connected = None;
    if let Some(account) = settings.account.clone() {
        let base = account.base().to_string();
        view.show(move |ui| {
            ui.set_server(base.into());
            ui.set_busy(true);
        });
        let restored = async {
            let client = Client::new(account.base(), &settings.device, root.as_deref())?;
            let session = client.restore(account).await?;
            Connected::start(&paths, &settings, session, &view).await
        }
        .await;
        match restored {
            Ok(c) => connected = Some(c),
            Err(error) => view.show(move |ui| {
                ui.set_busy(false);
                ui.set_error(error_text(error).into());
            }),
        }
    }
    while let Some(Some(event)) = until_close(&mut closing, rx.recv()).await {
        match event {
            Intent::Login(base, user, password) if connected.is_none() => {
                let login = async {
                    let client = Client::new(base.trim(), &settings.device, root.as_deref())?;
                    let session = until_close(&mut closing, client.login(user.trim(), &password))
                        .await
                        .ok_or(Error::Cancelled)??;
                    session.save().await?;
                    settings.account = Some(session.account().clone());
                    paths.save(&settings)?;
                    Connected::start(&paths, &settings, session, &view).await
                }
                .await;
                match login {
                    Ok(c) => connected = Some(c),
                    Err(Error::Cancelled) => break,
                    Err(error) => view.show(move |ui| {
                        ui.set_busy(false);
                        ui.set_error(error_text(error).into());
                    }),
                }
            }
            Intent::Logout => {
                if let Some(c) = connected.take() {
                    c.logout(&view, &paths, &mut settings).await;
                }
            }
            event => {
                let Some(c) = connected.as_mut() else {
                    continue;
                };
                let work = async {
                    match event {
                        Intent::Page(index) => {
                            c.navigate(&view, library::Route::new(index), &settings, true)
                                .await
                        }
                        Intent::Library(action) => {
                            c.library(&view, action, &paths, &mut settings).await
                        }
                        Intent::Setting(name, value) => {
                            preferences::change(&view, &name, value, &paths, &mut settings, &c.sync)
                        }
                        Intent::Sync(state) => {
                            preferences::status(&view, state);
                            if matches!(state, Status::Finished(_, Ok(()))) {
                                preferences::apply(&view, &settings, &c.sync);
                            }
                            c.dispatch(&view, Intent::Sync(state)).await
                        }
                        other => c.dispatch(&view, other).await,
                    }
                };
                let Some(result) = until_close(&mut closing, work).await else {
                    break;
                };
                if let Err(error) = result {
                    if error == Error::Expired
                        && let Some(c) = connected.take()
                    {
                        c.logout(&view, &paths, &mut settings).await;
                    }
                    if error != Error::Cancelled {
                        view.error(error_text(error));
                    }
                }
            }
        }
    }
    if let Some(c) = connected {
        let _ = c.stop(false).await;
    }
    let geometry = placement.get().copied().flatten();
    if geometry.is_some() && geometry != settings.geometry {
        settings.geometry = geometry;
        if paths.save(&settings).is_err() {
            eprintln!("Could not save window placement");
        }
    }
}

fn wire(ui: &AppWindow, view: &View) {
    let v = view.clone();
    ui.on_login(move |base, user, password| {
        v.show(|ui| {
            ui.set_error("".into());
            ui.set_busy(true);
        });
        v.send(Intent::Login(base.into(), user.into(), password.into()));
    });
    let v = view.clone();
    ui.on_logout(move || v.send(Intent::Logout));
    let v = view.clone();
    ui.on_browse(move |page| v.send(Intent::Page(page)));
    let v = view.clone();
    ui.global::<Upcoming>()
        .on_request(move |first| v.send(Intent::Action(Request::Range(first.max(0) as usize))));
    let v = view.clone();
    ui.global::<Upcoming>().on_edit(move |version, from, to| {
        v.send(Intent::Action(Request::Edit(
            version,
            from.max(0) as usize,
            to,
        )))
    });
    library::wire(ui, view);
    preferences::wire(ui, view);
    let v = view.clone();
    ui.on_queue_visibility(move |open| v.send(Intent::Action(Request::ShowQueue(open))));
    let p = ui.global::<Playback>();
    let v = view.clone();
    p.on_toggle_queue(move || {
        if let Some(ui) = v.ui.upgrade() {
            ui.invoke_toggle_queue();
        }
    });
    let v = view.clone();
    p.on_show_quality(move || {
        if let Some(ui) = v.ui.upgrade() {
            ui.invoke_show_quality();
        }
    });
    let v = view.clone();
    p.on_show_lyrics(move || {
        if let Some(ui) = v.ui.upgrade() {
            ui.invoke_show_lyrics();
        }
    });
    let v = view.clone();
    p.on_command(move |name, value| {
        let request = match name.as_str() {
            "wave" => return v.send(Intent::Wave),
            "like" => return v.send(Intent::Like),
            "refresh" => return v.send(Intent::Refresh),
            "toggle" => Request::Toggle,
            "prev" => Request::Control(Command::Previous),
            "next" => Request::Control(Command::Next),
            "volume" => Request::Control(Command::Volume(value as f64)),
            "seek" => Request::Control(Command::Seek(value as f64)),
            "mute" => Request::Mute,
            "repeat" => Request::Repeat,
            "shuffle" => Request::Shuffle,
            _ => return,
        };
        v.send(Intent::Action(request));
    });
}

fn create_window() -> crate::Result<AppWindow> {
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("skia-software".into())
        .select()?;
    Ok(AppWindow::new()?)
}

pub fn run() -> crate::Result<()> {
    crate::native::restrict_search()?;
    let paths = Paths::local().map_err(|_| "LocalAppData unavailable")?;
    let settings = paths.load().map_err(|_| "Cannot read settings")?;
    let ui = create_window()?;
    launch(ui, paths, settings, None)
}
fn launch(
    ui: AppWindow,
    paths: Paths,
    settings: Settings,
    root: Option<Vec<u8>>,
) -> crate::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let (tx, rx) = mpsc::channel(64);
    let style = ui.global::<Style>();
    style.set_theme(settings.theme as i32);
    style.set_accent_index(settings.accent as i32);
    style.set_motion(platform::motion());
    style.set_russian(platform::russian());
    let _apartment = platform::Apartment::ui()?;
    ui.show()?;
    let closing = Arc::new(std::sync::OnceLock::new());
    let position = closing.clone();
    let media = Arc::new(std::sync::OnceLock::new());
    let owner = media.clone();
    let window = ui.as_weak();
    let sender = tx.clone();
    let saved = settings.geometry;
    let (ready, wait) = tokio::sync::oneshot::channel();
    // Winit creates the HWND during the first turn of the event loop.
    slint::invoke_from_event_loop(move || {
        let Some(ui) = window.upgrade() else { return };
        if let Ok(hwnd) = platform::hwnd(&ui) {
            if let Some(saved) = saved {
                let _ = platform::restore(hwnd, saved);
            }
            ui.window().on_close_requested(move || {
                let _ = position.set(platform::geometry(hwnd));
                slint::CloseRequestResponse::HideWindow
            });
            match platform::Media::attach(hwnd, sender) {
                Ok(media) => {
                    let _ = owner.set(media);
                }
                Err(error) => {
                    eprintln!("SMTC unavailable ({:?})", error.code());
                }
            }
        } else {
            eprintln!("Native window unavailable");
        }
        let _ = ready.send(());
    })?;
    let view = View {
        media: Arc::downgrade(&media),
        ui: ui.as_weak(),
        tx: tx.clone(),
    };
    wire(&ui, &view);
    let (stop, quit) = tokio::sync::oneshot::channel();
    let job = runtime.spawn(async move {
        if wait.await.is_ok() {
            coordinator(quit, closing, view, rx, paths, settings, root).await
        }
    });
    let result = ui.run();
    drop(media);
    let _ = stop.send(());
    runtime.block_on(job)?;
    runtime.shutdown_timeout(Duration::from_secs(2));
    result?;
    Ok(())
}
