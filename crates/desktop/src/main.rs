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

use jellyfin_music_core::Server;
use libmpv2::{Format, Mpv, events::Event, mpv_end_file_reason};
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
    if abi != (2 << 16 | 7) {
        return Err("unexpected libmpv client ABI".into());
    }
    let mpv = Mpv::with_initializer(|init| {
        for (key, value) in [
            ("config", "no"),
            ("load-scripts", "no"),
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
        files.push(file);
    }
    Ok(Media {
        server,
        files,
        bytes: 0.into(),
        failed_slots: 0.into(),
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
    Wake,
}

fn parse(input: &str, count: usize) -> Result<Command> {
    let mut words = input.split_whitespace();
    let cmd = words.next();
    let arg = words.next();
    if words.next().is_some() {
        return Err("unexpected arguments".into());
    }
    use Command::*;
    Ok(match (cmd, arg) {
        (Some(c @ ("load" | "prefetch")), Some(n)) => {
            let slot = n
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=count).contains(n))
                .ok_or("invalid slot")?
                - 1;
            if c == "load" {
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

fn execute(player: &Player, cmd: Command) -> Result<()> {
    let mpv = player.mpv();
    match cmd {
        Command::Load(i) => mpv.command("loadfile", &[&format!("jfprobe://{i}"), "replace"])?,
        Command::Prefetch(i) => {
            mpv.command("playlist-clear", &[])?;
            mpv.command("loadfile", &[&format!("jfprobe://{i}"), "append"])?;
        }
        Command::Clear => mpv.command("playlist-clear", &[])?,
        Command::Play => mpv.set_property("pause", "no")?,
        Command::Pause => mpv.set_property("pause", "yes")?,
        Command::Seek(n) => mpv.command("seek", &[&n.to_string(), "absolute-percent+exact"])?,
        Command::Next => mpv.command("playlist-next", &["weak"])?,
        Command::Prev => mpv.command("playlist-prev", &["weak"])?,
        Command::Volume(v) => mpv.set_property("volume", v)?,
        Command::Mute => mpv.set_property("mute", "yes")?,
        Command::Unmute => mpv.set_property("mute", "no")?,
        Command::Stop => mpv.command("stop", &[])?,
        Command::Status | Command::Quit => status(player),
    }
    Ok(())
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

fn playback(output: Output) -> Result<()> {
    let media = media()?;
    if output == Output::DecodeOnly && media.files.len() != 1 {
        return Err("--check-decode requires a single item".into());
    }
    let (tx, rx) = mpsc::sync_channel(16);
    let player = Player::new(open_mpv(output)?, media, tx.clone())?;
    let mpv = player.mpv();
    let decode = output == Output::DecodeOnly;
    if decode {
        println!("decode only, null output, no device test");
    } else {
        println!("requested WASAPI exclusive={}", output == Output::Exclusive);
        // The probe can play real recordings. Start quietly, independent of OS volume.
        execute(&player, Command::Volume(5.0))?;
        thread::spawn(move || read_input(tx));
    }
    for (i, name) in ["pause", "paused-for-cache", "idle-active"]
        .iter()
        .enumerate()
    {
        mpv.observe_property(name, Format::String, i as u64)?;
    }
    // The Gate 0 harness owns the checkpoint. Scope this start position to
    // the first load only, never to prefetch or subsequent tracks.
    if !decode && let Ok(value) = env::var("JF_RESUME_SECONDS") {
        let seconds = value
            .parse::<f64>()
            .ok()
            .filter(|s| s.is_finite() && *s >= 0.0)
            .ok_or("invalid restore position")?;
        mpv.command(
            "loadfile",
            &[
                "jfprobe://0",
                "replace",
                "-1",
                &format!("start={seconds:.6}"),
            ],
        )?;
    } else {
        execute(&player, Command::Load(0))?;
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut seeks = [10.0, 50.0, 90.0].into_iter();
    let mut expected = 0.0;
    let mut active = None;
    loop {
        let message = if decode {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or("decode timeout")?;
            rx.recv_timeout(remaining)?
        } else {
            rx.recv()?
        };
        while let Some(event) = mpv.wait_event(0.0) {
            match event.map_err(|error| match error {
                libmpv2::Error::Raw(libmpv2::mpv_error::AoInitFailed) => {
                    "audio device rejected the requested WASAPI configuration".to_owned()
                }
                other => format!("mpv event failed: {other}"),
            })? {
                Event::StartFile => println!("start-file"),
                Event::FileLoaded => {
                    active = stream::index(&prop(mpv, "path"), player.media().files.len());
                    println!("file-loaded");
                }
                Event::Seek => println!("seek"),
                Event::AudioReconfig => println!("audio-reconfig"),
                Event::LogMessage {
                    prefix: "ao/wasapi",
                    text,
                    ..
                } if text.starts_with("Accepted as ") => {
                    if text.trim_end().ends_with("(shared)") {
                        println!("wasapi-accepted=shared");
                    } else if text.trim_end().ends_with("(exclusive)") {
                        println!("wasapi-accepted=exclusive");
                    }
                }
                Event::PlaybackRestart => {
                    print!("restart ");
                    status(&player);
                    if decode {
                        if player.media().failed(0) {
                            return Err("original stream failed".into());
                        }
                        let time = mpv.get_property::<f64>("time-pos")?;
                        let duration = mpv.get_property::<f64>("duration")?;
                        if (time - expected * duration / 100.0).abs() > 0.25 {
                            return Err("unexpected seek position".into());
                        }
                        if let Some(percent) = seeks.next() {
                            expected = percent;
                            execute(&player, Command::Seek(percent))?;
                        } else {
                            return Ok(());
                        }
                    }
                }
                Event::PropertyChange { name, .. } => println!("{name}={}", prop(mpv, name)),
                Event::EndFile(reason) => {
                    // The demuxer can turn a failed read into EOF. Only the
                    // active item counts here, not a discarded prefetch.
                    if reason == mpv_end_file_reason::Eof
                        && active.is_some_and(|slot| player.media().failed(slot))
                    {
                        return Err("original stream interrupted before EOF".into());
                    }
                    active = None;
                    println!(
                        "end-file {}",
                        match reason {
                            mpv_end_file_reason::Eof => "eof",
                            mpv_end_file_reason::Stop => "stop/replace",
                            mpv_end_file_reason::Quit => "quit",
                            _ => return Err("mpv playback failed".into()),
                        }
                    );
                    if decode {
                        return Err("unexpected end during seek check".into());
                    }
                }
                Event::QueueOverflow => return Err("mpv event queue overflow".into()),
                Event::Shutdown => return Err("unexpected mpv shutdown".into()),
                _ => {}
            }
        }
        if let Message::Input(line) = message {
            match parse(&line, player.media().files.len()) {
                Ok(Command::Quit) => {
                    status(&player);
                    return Ok(());
                }
                Ok(cmd) => {
                    if let Err(error) = execute(&player, cmd) {
                        eprintln!("command rejected: {error}");
                    }
                }
                Err(error) => eprintln!("invalid command: {error}"),
            }
        }
    }
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let mode = args.next();
    if args.next().is_some() {
        return Err("only a probe mode is accepted".into());
    }
    match mode.as_deref() {
        Some("--probe") => {
            let mpv = open_mpv(Output::Shared)?;
            println!(
                "{} API=2.7 paused={} volume={} ao={} device={}",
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
        assert_eq!(stream::index("jfprobe://0", 1), Some(0));
        for target in [
            "https://example.invalid",
            "jfprobe://1",
            "jfprobe://0/other",
            "jfprobe://-1",
        ] {
            assert_eq!(stream::index(target, 1), None);
        }
    }

    #[test]
    fn probe_is_paused_without_effects_or_fixed_format() {
        let mpv = open_mpv(Output::Shared).unwrap();
        for (key, value) in [
            ("pause", "yes"),
            ("vid", "no"),
            ("vo", "null"),
            ("force-window", "no"),
            ("load-scripts", "no"),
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
