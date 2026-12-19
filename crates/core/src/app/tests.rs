use super::*;

#[test]
fn live_position_and_sync_keep_the_active_generation() {
    let mut app = loaded();
    let key = app.active().unwrap();
    let stale = app.prepared.unwrap();
    app.position(key, 13.25);
    app.reconcile(&[3].into_iter().collect()).unwrap();
    assert_eq!(app.active(), Some(key));
    assert_eq!(app.prepared.unwrap().entry.track, 3);
    app.position(stale, 0.);
    app.position(key, f64::NAN);
    app.position(key, -1.);
    assert_eq!(app.snapshot().position, 13.25);
    app.event(key, Event::Disconnected).unwrap();
    app.position(key, 0.);
    assert_eq!(app.snapshot().position, 13.25);
}

#[test]
fn repeat_one_assigns_a_fresh_generation_for_each_occurrence() {
    let mut app = loaded();
    app.command(Command::Repeat(Repeat::One)).unwrap();
    for _ in 0..100 {
        let current = app.active().unwrap();
        let prepared = app.prepared.unwrap();
        assert_eq!(current.entry, prepared.entry);
        assert_ne!(current.generation, prepared.generation);
        app.event(current, Event::Eof).unwrap();
        app.event(prepared, Event::Ready).unwrap();
        app.event(current, Event::Disconnected).unwrap();
        assert_eq!(app.state(), State::Paused);
        assert_eq!(app.active(), Some(prepared));
    }
    assert_eq!(app.queue().history().count(), 0);
    app.command(Command::Next).unwrap();
    assert_eq!(app.queue().current().unwrap().track, 2);
}

#[test]
fn stale_quality_does_not_cross_tracks_or_queue_replacement() {
    let mut app = loaded();
    let old = app.active().unwrap();
    let sample = Snapshot {
        source: Format {
            rate: Some(96000),
            ..Format::default()
        },
        output: Format {
            rate: Some(48000),
            ..Format::default()
        },
        ..Snapshot::default()
    };
    app.observe(old, sample.clone());
    assert_eq!(app.snapshot().source.rate, Some(96000));
    assert_eq!(app.snapshot().output.rate, Some(48000));
    app.start(Queue::wave([1]), 0., true).unwrap();
    app.observe(old, sample);
    assert!(app.snapshot().source.rate.is_none());
    assert!(app.snapshot().output.rate.is_none());
    assert!(app.wants_play());
}

#[test]
fn explicit_stop_and_end_of_collection_do_not_restart() {
    let mut app = loaded();
    app.command(Command::Play).unwrap();
    app.command(Command::ReplaceUpcoming(None)).unwrap();
    let old = app.active().unwrap();
    app.event(old, Event::Eof).unwrap();
    assert_eq!(app.state(), State::Idle);
    assert!(!app.wants_play());
    app.command(Command::Play).unwrap();
    let current = app.active().unwrap();
    app.event(current, Event::Disconnected).unwrap();
    app.command(Command::Stop).unwrap();
    app.retry(current).unwrap();
    assert_eq!(app.state(), State::Idle);
    assert_eq!(app.engine.0.last(), Some(&Action::Stop));
}

#[test]
fn scrubbing_coalesces_until_restart_and_does_not_follow_skip() {
    let mut app = loaded();
    for i in 1..=100 {
        app.command(Command::Seek(i as f64)).unwrap();
    }
    let first = app.active().unwrap();
    app.event(first, Event::Ready).unwrap();
    assert_eq!(
        app.engine.0.last(),
        Some(&Action::Seek(app.active().unwrap(), 100.))
    );
    assert_eq!(
        app.engine
            .0
            .iter()
            .filter(|a| matches!(a, Action::Seek(..)))
            .count(),
        2
    );
    app.command(Command::Seek(10.)).unwrap();
    app.command(Command::Next).unwrap();
    app.event(app.active().unwrap(), Event::Ready).unwrap();
    assert_eq!(
        app.engine
            .0
            .iter()
            .filter(|a| matches!(a, Action::Seek(..)))
            .count(),
        2
    );
}
#[derive(Default)]
struct Fake(Vec<Action>);
impl AudioEngine for Fake {
    fn apply(&mut self, action: Action) -> Result {
        self.0.push(action);
        Ok(())
    }
}

fn loaded() -> Controller<Fake> {
    let mut app = Controller::new(Fake::default());
    app.start(Queue::collection([1, 2, 3], false), 12., false)
        .unwrap();
    let key = app.active().unwrap();
    app.event(key, Event::Ready).unwrap();
    app
}
#[test]
fn restored_on_pause_with_one_load_even_after_duplicate_eof() {
    let mut app = loaded();
    let a = app.active().unwrap();
    assert_eq!(app.state(), State::Paused);
    assert_eq!(app.engine.0[0], Action::Load(a, 12., true));
    let b = app.prepared.unwrap();
    app.event(a, Event::Eof).unwrap();
    app.event(a, Event::Eof).unwrap();
    app.event(a, Event::Failed).unwrap();
    assert_eq!(app.active(), Some(b));
    app.event(b, Event::Ready).unwrap();
    assert_eq!(app.prepared.unwrap().entry.track, 3);
    assert_eq!(
        app.engine
            .0
            .iter()
            .filter(|a| matches!(a, Action::Load(..)))
            .count(),
        1
    );
}

#[test]
fn prefetch_is_replaced_and_cancelled_by_identity() {
    let mut app = loaded();
    let old = app.prepared.unwrap();
    let id = app.queue().upcoming().nth(1).unwrap().id;
    app.command(Command::Reorder(id, 0)).unwrap();
    assert_eq!(app.prepared.unwrap().entry.track, 3);
    app.event(old, Event::Ready).unwrap();
    app.command(Command::Remove(id)).unwrap();
    app.command(Command::Remove(old.entry.id)).unwrap();
    assert_eq!(app.engine.0.last(), Some(&Action::Prepare(None)));
    assert_eq!(app.queue().current().unwrap().track, 1);
}

#[test]
fn late_events_after_seek_skip_and_shutdown_are_inert() {
    let mut app = loaded();
    let a = app.active().unwrap();
    app.command(Command::Seek(50.)).unwrap();
    let b = app.active().unwrap();
    assert_ne!(a, b);
    app.event(a, Event::Eof).unwrap();
    assert_eq!(app.active(), Some(b));
    app.command(Command::Next).unwrap();
    app.event(b, Event::Failed).unwrap();
    assert_eq!(app.state(), State::Loading);
    assert_eq!(app.active().unwrap().entry.track, 2);
    app.command(Command::Shutdown).unwrap();
    app.event(b, Event::Ready).unwrap();
    assert_eq!(app.state(), State::ShuttingDown);
    assert!(app.command(Command::Play).is_err());
}

#[test]
fn recovery_respects_pause_and_stale_timer() {
    let mut app = loaded();
    let key = app.active().unwrap();
    app.command(Command::Play).unwrap();
    app.event(key, Event::Buffering(true)).unwrap();
    assert_eq!(app.state(), State::Buffering);
    app.event(key, Event::Disconnected).unwrap();
    assert_eq!(app.state(), State::Recovering);
    app.command(Command::Pause).unwrap();
    app.retry(key).unwrap();
    assert_eq!(app.state(), State::Paused);
    app.command(Command::Play).unwrap();
    let new = app.active().unwrap();
    assert_ne!(new, key);
    assert_eq!(app.engine.0.last(), Some(&Action::Load(new, 12., false)));
    app.event(new, Event::Disconnected).unwrap();
    app.command(Command::Next).unwrap();
    app.retry(new).unwrap();
    assert_eq!(app.active().unwrap().entry.track, 2);
}

#[test]
fn playback_error_does_not_skip_or_loop() {
    let mut app = loaded();
    let a = app.active().unwrap();
    app.event(a, Event::Failed).unwrap();
    app.event(a, Event::Eof).unwrap();
    assert_eq!(app.state(), State::Error);
    assert_eq!(app.queue().current().unwrap().track, 1);
    app.command(Command::Next).unwrap();
    assert_eq!(app.active().unwrap().entry.track, 2);
}
