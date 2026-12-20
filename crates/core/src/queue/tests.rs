use super::*;

fn tracks(q: &Queue) -> Vec<TrackId> {
    q.upcoming().map(|e| e.track).collect()
}

#[test]
fn duplicates_reorder_remove_and_back_use_entry_identity() {
    let mut q = Queue::collection([1, 2, 2, 3], false);
    let first = q.current().unwrap();
    let duplicate = q.upcoming().nth(1).unwrap().id;
    assert!(q.reorder(duplicate, 0));
    assert_ne!(q.upcoming().nth(1).unwrap().id, duplicate);
    assert!(!q.remove(first.id));
    q.advance(false);
    assert_eq!(q.current().unwrap().id, duplicate);
    assert!(q.back());
    assert_eq!(q.current(), Some(first));
    assert!(q.remove(duplicate));
    assert_eq!(tracks(&q), [2, 3]);
    assert!(!q.remove(duplicate));
}

#[test]
fn wave_is_a_permutation_across_passes_and_supports_history() {
    let mut q = Queue::wave([1, 1, 2, 3, 4]);
    for _ in 0..50 {
        let mut pass = Vec::new();
        for _ in 0..4 {
            let item = q.current().unwrap();
            pass.push(item.track);
            let next = q.next_entry(true).unwrap();
            assert_ne!(item.track, next.track);
            q.advance(true);
            assert!(q.back());
            assert_eq!(q.current(), Some(item));
            q.advance(false);
            assert_eq!(q.current(), Some(next));
        }
        pass.sort();
        assert_eq!(pass, [1, 2, 3, 4]);
    }
    let inserted = q.enqueue(9, true);
    q.advance(false);
    assert_eq!(q.current().unwrap().id, inserted);
    assert!(Queue::wave([]).next_entry(true).is_none());
    assert_eq!(Queue::wave([1]).next_entry(true).unwrap().track, 1);
}

#[test]
fn repeat_one_is_explicit_and_manual_next_overrides_it() {
    let mut q = Queue::collection([2, 3], false);
    q.repeat = Repeat::One;
    assert_eq!(q.current(), q.next_entry(true));
    q.advance(true);
    assert_eq!(q.current().unwrap().track, 2);
    q.advance(false);
    assert_eq!(q.current().unwrap().track, 3);
    q.repeat = Repeat::All;
    assert_eq!(q.next_entry(true).unwrap().track, 2);
    q.advance(true);
    assert_eq!(tracks(&q), [3]);
    q.repeat = Repeat::Off;
    q.advance(true);
    assert_eq!(q.next_entry(true), None);
}

#[test]
fn shuffle_preserves_membership_and_unshuffle_restores_pending_order() {
    let mut q = Queue::collection(0..10000, false);
    let pending = tracks(&q);
    q.shuffle(true);
    let mut mixed = tracks(&q);
    mixed.sort();
    assert_eq!(pending, mixed);
    q.shuffle(false);
    assert_eq!(tracks(&q), pending);
    assert_eq!(q.current().unwrap().track, 0);
}

#[test]
fn wave_bounds_history_and_never_appends_an_extra_pass() {
    let mut q = Queue::wave(1..=37);
    for _ in 0..10_000 {
        assert!(q.advance(true));
        assert!(q.upcoming().len() < 37);
        assert!(q.history.len() <= 512);
    }
    assert_eq!(q.history.len(), 512);
    for _ in 0..512 {
        assert!(q.back());
    }
    assert!(!q.back());
}
