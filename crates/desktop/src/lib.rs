mod engine;
pub mod gui;
mod native;
mod stream;

use std::{
    env, fs,
    io::{self, BufRead},
    sync::{
        atomic::Ordering,
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use engine::{Backend, Notice};
use libmpv2::{Format, Mpv};
use nami_core::Server;
use nami_core::{
    app::{Command as Control, Controller, Event, State},
    queue::{Queue, Repeat},
};
use sha2::{Digest, Sha256};
use stream::{Media, Player};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Clone, Copy, PartialEq)]
enum Output {
    Shared,
    Exclusive,
    DecodeOnly,
}

fn open_mpv(output: Output) -> Result<Mpv> {
    native::load()?;
    // SAFETY: native::load pinned the delay-loaded module. No context is needed.
    let abi = unsafe { libmpv2_sys::mpv_client_api_version() };
    if abi != (2 << 16 | 6) {
        return Err("unexpected libmpv client ABI".into());
    }
    let mpv = Mpv::with_initializer(|init| {
        for (key, value) in [
            ("config", "no"),
            ("terminal", "no"),
            ("msg-level", "all=no,ao/wasapi=v"),
            ("access-references", "no"),
            ("autoload-files", "no"),
            ("vid", "no"),
            ("audio-display", "no"),
            ("vo", "null"),
            ("force-window", "no"),
            (
                "ao",
                if output == Output::DecodeOnly {
                    "null"
                } else {
                    "wasapi"
                },
            ),
            ("audio-fallback-to-null", "no"),
            (
                "audio-exclusive",
                if output == Output::Exclusive {
                    "yes"
                } else {
                    "no"
                },
            ),
            ("gapless-audio", "weak"),
            ("prefetch-playlist", "yes"),
            ("replaygain", "no"),
            ("pause", "yes"),
            ("cache", "yes"),
            ("cache-on-disk", "no"),
            ("cache-secs", "12"),
            ("demuxer-readahead-secs", "12"),
            ("demuxer-max-bytes", "16MiB"),
            ("demuxer-max-back-bytes", "4MiB"),
        ] {
            init.set_option(key, value)
                .inspect_err(|_| eprintln!("unsupported mpv option: {key}"))?;
        }
        Ok(())
    })?;
    // SAFETY: Live, initialized context and a static C string. Request only
    // messages selected above. Never print raw logs, paths or device names.
    if output != Output::DecodeOnly
        && unsafe {
            libmpv2_sys::mpv_request_log_messages(mpv.ctx.as_ptr(), c"terminal-default".as_ptr())
        } < 0
    {
        return Err("cannot monitor WASAPI format negotiation".into());
    }
    Ok(mpv)
}

fn media() -> Result<Media> {
    let url = env::var("JF_URL").map_err(|_| "missing JF_URL")?;
    let token = env::var("JF_TOKEN").map_err(|_| "missing JF_TOKEN")?;
    let items = env::var("JF_ITEMS").map_err(|_| "missing JF_ITEMS")?;
    let root = env::var_os("JF_CA_PEM")
        .map(fs::read)
        .transpose()
        .map_err(|_| "cannot read test root")?;
    let server = Server::new(&url, &token, root.as_deref())?;
    let mut files = Vec::new();
    for (i, entry) in items.split(',').enumerate() {
        if i >= 8 {
            return Err("at most 8 probe items".into());
        }
        let (id, source) = entry
            .split_once(':')
            .map_or((entry, None), |(id, s)| (id, Some(s)));
        let file = server.original(id, source)?;
        let a = file.audio();
        let codec = a
            .codec
            .as_deref()
            .filter(|c| {
                matches!(
                    *c,
                    "flac" | "alac" | "mp3" | "aac" | "pcm_s16le" | "pcm_s24le"
                )
            })
            .unwrap_or("unknown");
        println!(
            "slot={} source={} bits={} Hz={} channels={} bps={} bytes={}",
            i + 1,
            codec,
            number(a.bit_depth),
            number(a.sample_rate),
            number(a.channels),
            number(a.bit_rate),
            file.size()
        );
        files.push(std::sync::Arc::new(file));
    }
    Ok(Media {
        server,
        files,
        catalog: None,
        resolved: Default::default(),
        bytes: 0.into(),
        failures: Default::default(),
    })
}

fn number(n: Option<impl ToString>) -> String {
    n.map_or_else(|| "unknown".to_owned(), |v| v.to_string())
}

fn check_stream(media: Media) -> Result<()> {
    let mut buf = [0; 4096];
    for (i, file) in media.files.iter().enumerate() {
        for percent in [10, 50, 90] {
            let offset = (file.size() as u128 * percent / 100) as u64;
            let n = media.server.read_range(file, offset, &mut buf)?;
            println!(
                "slot={} HTTP=206 offset={offset} length={n} sha256={:x}",
                i + 1,
                Sha256::digest(&buf[..n])
            );
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq)]
enum Command {
    Core(Control),
    Move(usize, usize),
    Load(usize),
    Prefetch(usize),
    Clear,
    Play,
    Pause,
    Seek(f64),
    Next,
    Prev,
    Volume(f64),
    Mute,
    Unmute,
    Status,
    Stop,
    Quit,
}

enum Message {
    Input(String),
    Gui(Box<gui::Request>),
    Wake,
}

fn parse(input: &str, count: usize) -> Result<Command> {
    let mut words = input.split_whitespace();
    let cmd = words.next();
    let arg = words.next();
    if cmd == Some("move") {
        let position = |word: Option<&str>| {
            word.and_then(|v| v.parse::<usize>().ok())
                .and_then(|v| v.checked_sub(1))
                .ok_or("invalid position")
        };
        let from = position(arg)?;
        let to = position(words.next())?;
        if words.next().is_some() {
            return Err("unexpected arguments".into());
        }
        return Ok(Command::Move(from, to));
    }
    if words.next().is_some() {
        return Err("unexpected arguments".into());
    }
    use Command::*;
    Ok(match (cmd, arg) {
        (Some(c @ ("load" | "prefetch" | "enqueue")), Some(n)) => {
            let slot = n
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=count).contains(n))
                .ok_or("invalid slot")?
                - 1;
            if c == "enqueue" {
                Core(Control::Enqueue(slot as u64, false))
            } else if c == "load" {
                Load(slot)
            } else {
                Prefetch(slot)
            }
        }
        (Some(c @ ("seek" | "volume")), Some(n)) => {
            let value = n
                .parse::<f64>()
                .ok()
                .filter(|n| (0.0..=100.0).contains(n))
                .ok_or("expected 0..100")?;
            if c == "seek" {
                Seek(value)
            } else {
                Volume(value)
            }
        }
        (Some("repeat"), Some("one")) => Core(Control::Repeat(Repeat::One)),
        (Some("repeat"), Some("all")) => Core(Control::Repeat(Repeat::All)),
        (Some("repeat"), Some("off")) => Core(Control::Repeat(Repeat::Off)),
        (Some("shuffle"), Some(mode @ ("on" | "off"))) => Core(Control::Shuffle(mode == "on")),
        (Some("clear"), None) => Clear,
        (Some("play"), None) => Play,
        (Some("pause"), None) => Pause,
        (Some("next"), None) => Next,
        (Some("prev"), None) => Prev,
        (Some("mute"), None) => Mute,
        (Some("unmute"), None) => Unmute,
        (Some("status"), None) => Status,
        (Some("stop"), None) => Stop,
        (Some("quit"), None) => Quit,
        _ => return Err("unknown command or missing argument".into()),
    })
}

fn prop(mpv: &Mpv, key: &str) -> String {
    mpv.get_property::<String>(key)
        .unwrap_or_else(|_| "unknown".into())
}

fn status(player: &Player) {
    let mpv = player.mpv();
    let slot = stream::index(&prop(mpv, "path"), player.media().files.len()).map(|n| n + 1);
    print!(
        "slot={} received={}",
        number(slot),
        player.media().bytes.load(Ordering::Relaxed)
    );
    for name in [
        "pause",
        "time-pos",
        "duration",
        "idle-active",
        "paused-for-cache",
        "demuxer-cache-duration",
        "volume",
        "mute",
        "replaygain",
        "current-tracks/audio/codec",
        "file-format",
        "audio-bitrate",
        "audio-params/samplerate",
        "audio-params/format",
        "audio-params/channels",
        "current-ao",
        "audio-device",
        "audio-out-params/samplerate",
        "audio-out-params/format",
        "audio-out-params/channels",
    ] {
        print!(" {name}={}", prop(mpv, name));
    }
    println!();
}

fn read_input(tx: SyncSender<Message>) {
    for line in io::stdin().lock().lines().map_while(|line| line.ok()) {
        let quit = line.trim() == "quit";
        if tx.send(Message::Input(line)).is_err() || quit {
            return;
        }
    }
    let _ = tx.send(Message::Input("quit".into()));
}

fn dispatch(app: &mut Controller<Backend<'_>>, cmd: Command) -> Result<()> {
    let control = match cmd {
        Command::Load(i) => {
            return Ok(app.start(Queue::collection([i as u64], false), 0., app.wants_play())?);
        }
        Command::Prefetch(i) => Control::ReplaceUpcoming(Some(i as u64)),
        Command::Clear => Control::ReplaceUpcoming(None),
        Command::Play => Control::Play,
        Command::Pause => Control::Pause,
        Command::Seek(n) => Control::Seek(n),
        Command::Next => Control::Next,
        Command::Prev => Control::Previous,
        Command::Volume(n) => Control::Volume(n),
        Command::Mute => Control::Mute(true),
        Command::Unmute => Control::Mute(false),
        Command::Stop => Control::Stop,
        Command::Quit => Control::Shutdown,
        Command::Status => return Ok(()),
        Command::Core(command) => command,
        Command::Move(from, to) => {
            let item = app.queue().upcoming().nth(from).ok_or("no upcoming item")?;
            Control::Reorder(item.id, to)
        }
    };
    Ok(app.command(control)?)
}

fn playback(output: Output) -> Result<()> {
    // Resolve probe inputs before creating the audio owner. Range I/O runs on
    // stream callbacks, never on this serial command/event worker.
    let media = media()?;
    if output == Output::DecodeOnly && media.files.len() != 1 {
        return Err("--check-decode requires a single item".into());
    }
    let (tx, rx) = mpsc::sync_channel(16);
    let player = Player::new(open_mpv(output)?, media, tx.clone())?;
    let mpv = player.mpv();
    let decode = output == Output::DecodeOnly;
    let mut app = Controller::new(Backend::new(&player));
    if decode {
        println!("decode only, null output, no device test");
    } else {
        println!("requested WASAPI exclusive={}", output == Output::Exclusive);
        app.command(Control::Volume(5.))?;
        thread::spawn(move || read_input(tx));
    }
    let observed = ["pause", "paused-for-cache", "idle-active"];
    for (i, name) in observed.iter().enumerate() {
        mpv.observe_property(name, Format::String, i as u64)?;
    }
    let resume = if decode {
        0.
    } else {
        env::var("JF_RESUME_SECONDS")
            .ok()
            .map(|n| n.parse::<f64>())
            .transpose()?
            .unwrap_or(0.)
    };
    app.start(Queue::collection([0], false), resume, false)?;
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut seeks = [10., 50., 90.].into_iter();
    let mut expected = 0.;
    let mut started = None;
    let mut retry = None;
    let mut backoff = 1;
    loop {
        let message = if decode {
            rx.recv_timeout(
                deadline
                    .checked_duration_since(Instant::now())
                    .ok_or("decode timeout")?,
            )?
        } else if let Some((at, key)) = retry {
            if app.state() != State::Recovering || app.active() != Some(key) {
                retry = None;
                continue;
            }
            let at: Instant = at;
            match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    retry = None;
                    app.retry(key)?;
                    continue;
                }
                other => other?,
            }
        } else {
            rx.recv()?
        };
        while let Some(notice) = app.engine().poll()? {
            match notice {
                Notice::Start(id) => {
                    started = Some(id);
                    println!("start-file");
                }
                Notice::Restart => {
                    let Some(binding) = started.and_then(|id| app.engine().lookup(id)) else {
                        continue;
                    };
                    if app.active() != Some(binding.key) {
                        continue;
                    }
                    let snapshot = app.engine().snapshot();
                    app.observe(binding.key, snapshot);
                    app.event(binding.key, Event::Ready)?;
                    print!("restart ");
                    status(&player);
                    if decode {
                        if player.media().failure(binding.stream).is_some() {
                            return Err("original stream failed".into());
                        }
                        let time = mpv.get_property::<f64>("time-pos")?;
                        let duration = mpv.get_property::<f64>("duration")?;
                        if (time - expected * duration / 100.).abs() > 0.25 {
                            return Err("unexpected seek position".into());
                        }
                        if let Some(percent) = seeks.next() {
                            expected = percent;
                            app.command(Control::Seek(percent))?;
                        } else {
                            return Ok(());
                        }
                    }
                }
                Notice::Property(index) => {
                    let name = observed[index];
                    let value = prop(mpv, name);
                    println!("{name}={value}");
                    if name == "paused-for-cache"
                        && let Some(binding) = started.and_then(|id| app.engine().lookup(id))
                        && app.active() == Some(binding.key)
                    {
                        if value == "yes" && mpv.get_property::<f64>("time-pos").is_ok() {
                            let snapshot = app.engine().snapshot();
                            app.observe(binding.key, snapshot);
                        }
                        app.event(binding.key, Event::Buffering(value == "yes"))?;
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
                    if decode {
                        return Err("unexpected end during seek check".into());
                    }
                    if failure == Some(nami_core::INTERRUPTED) {
                        app.event(binding.key, Event::Disconnected)?;
                        retry = Some((Instant::now() + Duration::from_secs(backoff), binding.key));
                        backoff = (backoff * 2).min(30);
                        println!("recovering position={}", app.snapshot().position);
                    } else if failure.is_some() || reason == libmpv2::mpv_end_file_reason::Error {
                        app.event(binding.key, Event::Failed)?;
                        let reason = failure.unwrap_or("MPV playback failed");
                        if player.media().server.expired() {
                            return Err(reason.into());
                        }
                        eprintln!("playback failed: {reason}");
                    } else if reason == libmpv2::mpv_end_file_reason::Eof {
                        backoff = 1;
                        app.event(binding.key, Event::Eof)?;
                        println!("end-file eof");
                    }
                }
                Notice::Other => {}
            }
        }
        if let Message::Input(line) = message {
            match parse(&line, player.media().files.len()) {
                Ok(Command::Quit) => {
                    status(&player);
                    app.command(Control::Shutdown)?;
                    return Ok(());
                }
                Ok(Command::Status) => {
                    if let Some(binding) = started.and_then(|id| app.engine().lookup(id))
                        && mpv.get_property::<f64>("time-pos").is_ok()
                    {
                        let snapshot = app.engine().snapshot();
                        app.observe(binding.key, snapshot);
                    }
                    status(&player);
                    let snap = app.snapshot();
                    println!(
                        "controller={:?} position={} input={} output={}",
                        snap.state,
                        snap.position,
                        number(snap.source.rate),
                        number(snap.output.rate)
                    );
                }
                Ok(cmd) => {
                    if let Err(error) = dispatch(&mut app, cmd) {
                        eprintln!("command rejected: {error}");
                    }
                }
                Err(error) => eprintln!("invalid command: {error}"),
            }
        }
    }
}
pub fn probe() -> Result<()> {
    crate::native::restrict_search()?;
    let mut args = env::args().skip(1);
    let mode = args.next();
    if args.next().is_some() {
        return Err("only a probe mode is accepted".into());
    }
    match mode.as_deref() {
        Some("--probe") => {
            let mpv = open_mpv(Output::Shared)?;
            println!(
                "{} API=2.6 paused={} volume={} ao={} device={}",
                prop(&mpv, "mpv-version"),
                prop(&mpv, "pause"),
                prop(&mpv, "volume"),
                prop(&mpv, "ao"),
                prop(&mpv, "audio-device")
            );
            Ok(())
        }
        Some("--check-stream") => check_stream(media()?),
        Some("--check-decode") => playback(Output::DecodeOnly),
        None | Some("--shared") => playback(Output::Shared),
        Some("--exclusive") => playback(Output::Exclusive),
        _ => Err("choose --probe, --check-stream, --check-decode, --shared or --exclusive".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_bounded_and_never_forward_freeform_mpv_commands() {
        for cmd in [
            "seek NaN",
            "seek -1",
            "seek 101",
            "volume 120",
            "volume inf",
            "volume 4 x",
            "load 0",
            "prefetch 3",
            "loadfile https://example.invalid",
            "run",
        ] {
            assert!(parse(cmd, 2).is_err(), "{cmd}");
        }
        assert_eq!(parse("seek 90", 2).unwrap(), Command::Seek(90.0));
        assert_eq!(parse("prefetch 2", 2).unwrap(), Command::Prefetch(1));
        assert_eq!(parse("load 1", 2).unwrap(), Command::Load(0));
    }

    #[test]
    fn rejects_unknown_protocol_targets() {
        assert_eq!(stream::index("jfprobe://0/1", 1), Some(0));
        for target in [
            "https://example.invalid",
            "jfprobe://1/2",
            "jfprobe://0/other",
            "jfprobe://-1",
        ] {
            assert_eq!(stream::index(target, 1), None);
        }
    }

    #[test]
    fn probe_is_paused_without_effects_or_fixed_format() {
        let mpv = open_mpv(Output::Shared).unwrap();
        // The pinned build has no Lua, JavaScript or C plugin loader. mpv only
        // registers this option when at least one of those engines is present.
        assert!(matches!(
            mpv.get_property::<String>("load-scripts"),
            Err(libmpv2::Error::Raw(
                libmpv2_sys::mpv_error_MPV_ERROR_PROPERTY_NOT_FOUND
            ))
        ));
        for (key, value) in [
            ("pause", "yes"),
            ("vid", "no"),
            ("vo", "null"),
            ("force-window", "no"),
            ("gapless-audio", "weak"),
            ("cache-on-disk", "no"),
            ("replaygain", "no"),
            ("prefetch-playlist", "yes"),
            ("audio-exclusive", "no"),
            ("audio-samplerate", "0"),
            ("af", ""),
        ] {
            assert_eq!(mpv.get_property::<String>(key).unwrap(), value, "{key}");
        }
    }
}
