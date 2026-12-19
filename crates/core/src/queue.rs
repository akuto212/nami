//! Item keys are resolved within an account. Occurrences have distinct identities.
use std::{
    collections::{HashSet, VecDeque, hash_map::RandomState},
    hash::BuildHasher,
};

pub type TrackId = u64;
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct EntryId(u64);

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub struct Entry {
    pub id: EntryId,
    pub track: TrackId,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Default, Debug, Eq, PartialEq)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Default)]
pub struct Queue {
    current: Option<Entry>,
    history: VecDeque<Entry>,
    pending: VecDeque<Entry>,
    wave: Option<Vec<TrackId>>,
    serial: u64,
    pub repeat: Repeat,
    original_order: Option<Vec<EntryId>>,
}

fn mix<T>(items: &mut [T]) {
    // RandomState supplies independent keys per shuffle. Map each keyed hash
    // into the remaining prefix using the high half of the product.
    let keys = RandomState::new();
    for end in (1..items.len()).rev() {
        let idx = ((u128::from(keys.hash_one(end)) * (end + 1) as u128) >> 64) as usize;
        items.swap(idx, end);
    }
}

impl Queue {
    pub fn reconcile(&mut self, available: &HashSet<TrackId>, keep_current: bool) {
        self.history.retain(|e| available.contains(&e.track));
        self.pending.retain(|e| available.contains(&e.track));
        if let Some(pool) = self.wave.as_mut() {
            pool.retain(|id| available.contains(id));
            let existing: HashSet<_> = pool.iter().copied().collect();
            for track in available.difference(&existing) {
                pool.push(*track);
            }
        }
        if !keep_current && self.current.is_some_and(|e| !available.contains(&e.track)) {
            self.current = None;
        }
    }

    pub fn collection(tracks: impl IntoIterator<Item = TrackId>, shuffled: bool) -> Self {
        let mut q = Self::default();
        for track in tracks {
            q.enqueue(track, false);
        }
        q.shuffle(shuffled);
        q.current = q.pending.pop_front();
        q
    }
    pub fn wave(tracks: impl IntoIterator<Item = TrackId>) -> Self {
        let mut seen = HashSet::new();
        let wave = tracks.into_iter().filter(|v| seen.insert(*v)).collect();
        let mut q = Self {
            wave: Some(wave),
            ..Self::default()
        };
        q.refill();
        q.current = q.pending.pop_front();
        q
    }
    pub fn is_wave(&self) -> bool {
        self.wave.is_some()
    }
    pub fn shuffled(&self) -> bool {
        self.original_order.is_some() || self.is_wave()
    }
    pub fn current(&self) -> Option<Entry> {
        self.current
    }
    pub fn upcoming(&self) -> impl ExactSizeIterator<Item = Entry> + '_ {
        self.pending.iter().copied()
    }
    pub fn history(&self) -> impl DoubleEndedIterator<Item = Entry> + '_ {
        self.history.iter().copied()
    }

    fn refill(&mut self) {
        if !self.pending.is_empty() {
            return;
        }
        let Some(pool) = self.wave.as_mut() else {
            return;
        };
        mix(pool);
        if pool.len() > 1 && self.current.is_some_and(|e| e.track == pool[0]) {
            pool.swap(0, 1)
        }
        for &track in pool.iter() {
            self.serial += 1;
            self.pending.push_back(Entry {
                id: EntryId(self.serial),
                track,
            });
        }
    }
    pub fn enqueue(&mut self, track: TrackId, first: bool) -> EntryId {
        self.serial += 1;
        let entry = Entry {
            id: EntryId(self.serial),
            track,
        };
        if first {
            self.pending.push_front(entry)
        } else {
            self.pending.push_back(entry)
        }
        entry.id
    }
    pub(crate) fn clear_pending(&mut self) {
        self.pending.clear();
    }
    pub fn remove(&mut self, id: EntryId) -> bool {
        let Some(i) = self.pending.iter().position(|e| e.id == id) else {
            return false;
        };
        self.pending.remove(i);
        true
    }
    pub fn reorder(&mut self, id: EntryId, to: usize) -> bool {
        if to >= self.pending.len() {
            return false;
        }
        let Some(i) = self.pending.iter().position(|e| e.id == id) else {
            return false;
        };
        let entry = self.pending.remove(i).unwrap();
        self.pending.insert(to, entry);
        true
    }
    pub fn shuffle(&mut self, on: bool) {
        if self.is_wave() || on == self.shuffled() {
            return;
        }
        if on {
            self.original_order = Some(self.pending.iter().map(|e| e.id).collect());
            mix(self.pending.make_contiguous());
        } else if let Some(order) = self.original_order.take() {
            let positions: std::collections::HashMap<_, _> = order
                .into_iter()
                .enumerate()
                .map(|(i, id)| (id, i))
                .collect();
            self.pending
                .make_contiguous()
                .sort_by_key(|e| positions.get(&e.id).copied().unwrap_or(usize::MAX));
        }
    }
    pub fn next_entry(&mut self, automatic: bool) -> Option<Entry> {
        if automatic && self.repeat == Repeat::One {
            return self.current;
        }
        self.refill();
        self.pending.front().copied().or_else(|| {
            if self.repeat == Repeat::All {
                self.history.front().copied().or(self.current)
            } else {
                None
            }
        })
    }
    pub fn advance(&mut self, automatic: bool) -> bool {
        if self.next_entry(automatic).is_none() {
            return false;
        }
        if automatic && self.repeat == Repeat::One {
            return true;
        }
        if let Some(entry) = self.current {
            self.history.push_back(entry);
            if self.is_wave() && self.history.len() > 512 {
                self.history.pop_front();
            }
        }
        if self.pending.is_empty() {
            std::mem::swap(&mut self.history, &mut self.pending)
        }
        self.current = self.pending.pop_front();
        true
    }
    pub fn back(&mut self) -> bool {
        let Some(entry) = self.history.pop_back() else {
            return false;
        };
        if let Some(old) = self.current.replace(entry) {
            self.pending.push_front(old)
        }
        true
    }
}

#[cfg(test)]
mod tests;
