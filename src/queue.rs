use crate::deezer::Track;
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc, Weak,
    atomic::{AtomicU64, Ordering},
};

#[derive(Debug, PartialEq, Eq)]
pub enum PrevStep {
    Rewind,
    Play(u64, Box<Track>),
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

#[derive(Default)]
pub struct FlowRefill {
    pub waiting: bool,
    pub pending: bool,
    pub failures: u8,
}

impl FlowRefill {
    pub fn advance(
        &mut self,
        queue: &mut PlaybackQueue,
        finished: Option<u64>,
        flow: bool,
    ) -> Option<(u64, Track)> {
        if !self.waiting && !finished.is_some_and(|id| queue.is_current_play(id)) {
            return None;
        }
        let next = queue.automatic_next();
        self.waiting = flow && next.is_none();
        next
    }

    pub fn request(&mut self) -> bool {
        if self.pending || self.failures >= 2 {
            return false;
        }
        self.pending = true;
        true
    }

    pub fn received(&mut self, added: bool) {
        self.pending = false;
        self.failures = if added { 0 } else { self.failures + 1 };
    }
}

/// Share the library until the first edit, then reuse the queue's allocation.
pub struct PlaybackQueue {
    tracks: Arc<Vec<Track>>,
    position: Option<usize>,
    // Playback positions map to source indices, even when two tracks have the same ID.
    order: Option<Vec<usize>>,
    pub repeat: Repeat,
    auth_epoch: Arc<AtomicU64>,
    next_play_id: u64,
    play_gen: u64,
}

impl PlaybackQueue {
    pub fn new() -> Self {
        Self {
            tracks: Arc::default(),
            position: None,
            order: None,
            repeat: Repeat::Off,
            auth_epoch: Arc::new(AtomicU64::new(1)),
            next_play_id: 0,
            play_gen: 0,
        }
    }

    fn alloc_play_id(&mut self) -> u64 {
        self.next_play_id += 1;
        self.next_play_id
    }

    fn activate_new_play_id(&mut self) -> u64 {
        let id = self.alloc_play_id();
        self.play_gen = id;
        id
    }

    pub fn auth_epoch(&self) -> u64 {
        self.auth_epoch.load(Ordering::SeqCst)
    }

    pub fn auth_epoch_handle(&self) -> Arc<AtomicU64> {
        self.auth_epoch.clone()
    }

    pub fn is_current_play(&self, play_gen: u64) -> bool {
        self.play_gen == play_gen
    }

    pub fn reset_for_auth_change(&mut self) -> u64 {
        let new_epoch = self.auth_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.activate_new_play_id();
        self.tracks = Arc::default();
        self.position = None;
        self.order = None;
        self.repeat = Repeat::Off;
        new_epoch
    }

    pub fn select_from(&mut self, list: &Arc<Vec<Track>>, idx: usize) -> Option<(u64, Track)> {
        list.get(idx)?;
        self.tracks = Arc::clone(list);
        self.position = Some(idx);
        if self.order.take().is_some() {
            self.toggle_shuffle();
        }
        self.select_position(self.position?)
    }

    pub fn position(&self) -> Option<usize> {
        self.position
    }

    pub fn order(&self) -> Option<&[usize]> {
        self.order.as_deref()
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn source_index(&self, position: usize) -> Option<usize> {
        match &self.order {
            Some(order) => order.get(position).copied(),
            None => (position < self.tracks.len()).then_some(position),
        }
    }

    pub fn select_position(&mut self, position: usize) -> Option<(u64, Track)> {
        let track = self.tracks[self.source_index(position)?].clone();
        self.position = Some(position);
        Some((self.activate_new_play_id(), track))
    }

    pub fn toggle_shuffle(&mut self) {
        if let Some(order) = self.order.take() {
            self.position = self.position.map(|p| order[p]);
        } else {
            let mut order: Vec<_> = (0..self.tracks.len()).collect();
            if let Some(current) = self.position {
                order.swap(0, current);
                fastrand::shuffle(&mut order[1..]);
                self.position = Some(0);
            }
            self.order = Some(order);
        }
    }

    pub fn restore_order(&mut self, order: Vec<usize>) {
        if order.len() != self.len() {
            return;
        }
        let mut seen = vec![false; order.len()];
        for &idx in &order {
            if idx >= seen.len() || seen[idx] {
                return;
            }
            seen[idx] = true;
        }
        self.position = self
            .position
            .and_then(|idx| order.iter().position(|&i| i == idx));
        self.order = Some(order);
    }

    fn next_position(&self, automatic: bool) -> Option<usize> {
        let current = self.position?;
        if automatic && self.repeat == Repeat::One {
            Some(current)
        } else if current + 1 < self.tracks.len() {
            Some(current + 1)
        } else {
            (self.repeat == Repeat::All).then_some(0)
        }
    }

    pub fn peek_next(&self) -> Option<&Track> {
        self.tracks
            .get(self.source_index(self.next_position(true)?)?)
    }

    pub fn retry_current(&mut self, play_id: u64) -> Option<(u64, Track)> {
        if !self.is_current_play(play_id) {
            return None;
        }
        self.select_position(self.position?)
    }

    pub fn tracks(&self) -> &Arc<Vec<Track>> {
        &self.tracks
    }

    pub fn current_source_index(&self) -> Option<usize> {
        self.source_index(self.position?)
    }

    pub fn matches_entry(&self, list: &Weak<Vec<Track>>, position: usize, source: usize) -> bool {
        self.source_index(position) == Some(source)
            && std::ptr::eq(list.as_ptr(), Arc::as_ptr(&self.tracks))
    }

    /// An empty queue needs a new selection; otherwise the current track keeps playing.
    pub fn insert_next(&mut self, track: Track) -> Option<(u64, Track)> {
        if self.repeat == Repeat::One {
            self.repeat = Repeat::Off;
        }
        let Some(position) = self.position else {
            return self.select_from(&Arc::new(vec![track]), 0);
        };
        let index = self.current_source_index().unwrap() + 1;
        if let Some(order) = &mut self.order {
            for entry in order.iter_mut() {
                if *entry >= index {
                    *entry += 1;
                }
            }
            order.insert(position + 1, index);
        }
        Arc::make_mut(&mut self.tracks).insert(index, track);
        None
    }

    /// Append to both the source list and the shuffled order, selecting only in an empty queue.
    pub fn append(&mut self, track: Track) -> Option<(u64, Track)> {
        let index = self.len();
        Arc::make_mut(&mut self.tracks).push(track);
        if let Some(order) = &mut self.order {
            order.push(index);
        }
        if self.position.is_none() {
            return self.select_position(0);
        }
        None
    }

    pub fn swap(&mut self, a: usize, b: usize) {
        if a >= self.len() || b >= self.len() || a == b {
            return;
        }
        if let Some(order) = &mut self.order {
            order.swap(a, b);
        } else {
            Arc::make_mut(&mut self.tracks).swap(a, b);
        }
        if self.position == Some(a) {
            self.position = Some(b);
        } else if self.position == Some(b) {
            self.position = Some(a);
        }
    }

    /// Only replacing the current entry starts a new playback generation.
    pub fn remove(&mut self, position: usize) -> Option<(u64, Track)> {
        let current = self.position?;
        let index = self.source_index(position)?;
        if let Some(order) = &mut self.order {
            order.remove(position);
            for entry in order {
                if *entry > index {
                    *entry -= 1;
                }
            }
        }
        Arc::make_mut(&mut self.tracks).remove(index);
        if current != position {
            self.position = Some(current - usize::from(position < current));
            return None;
        }
        if self.tracks.is_empty() {
            self.position = None;
            self.activate_new_play_id();
            return None;
        }
        let next = if current == self.len() && self.repeat == Repeat::All {
            0
        } else {
            current.min(self.len() - 1)
        };
        self.select_position(next)
    }

    pub fn append_flow(&mut self, mut incoming: Vec<Track>) -> bool {
        let mut seen: std::collections::HashSet<_> =
            self.tracks.iter().map(|t| t.id.clone()).collect();
        incoming.retain(|t| seen.insert(t.id.clone()));
        if incoming.is_empty() {
            return false;
        }
        // Keep a bounded history for long Flow sessions.
        let skip = self.position.unwrap_or(0).saturating_sub(100);
        let tracks = Arc::make_mut(&mut self.tracks);
        if skip > 0
            && let Some(order) = &mut self.order
        {
            let mut removed: Vec<_> = order.drain(..skip).collect();
            removed.sort_unstable();
            for idx in order.iter_mut() {
                *idx -= removed.partition_point(|i| *i < *idx);
            }
            let mut removed = removed.into_iter().peekable();
            let mut index = 0;
            tracks.retain(|_| {
                let keep = removed.next_if_eq(&index).is_none();
                index += 1;
                keep
            });
        } else {
            tracks.drain(..skip);
        }
        tracks.extend(incoming);
        if let Some(order) = &mut self.order {
            let start = order.len();
            order.extend(start..tracks.len());
            fastrand::shuffle(&mut order[start..]);
        }
        self.position = self.position.map(|i| i - skip);
        true
    }

    /// Reserves a unique `next_play_id` for gapless preloading without altering the
    /// active `play_gen` yet, returning `(for_play_id, next_play_id, next_track)`.
    pub fn prepare_preload_next(&mut self) -> Option<(u64, u64, Track)> {
        let next_track = self.peek_next()?.clone();
        let for_play_id = self.play_gen;
        let next_play_id = self.alloc_play_id();
        Some((for_play_id, next_play_id, next_track))
    }

    pub fn is_pending_preload(&self, from: u64, to: u64, track: &Track) -> bool {
        self.play_gen == from && self.next_play_id == to && self.peek_next() == Some(track)
    }

    pub fn commit_gapless_advance(
        &mut self,
        from_play_id: u64,
        to_play_id: u64,
        track: &Track,
    ) -> bool {
        if !self.is_pending_preload(from_play_id, to_play_id, track) {
            return false;
        }
        self.position = self.next_position(true);
        self.play_gen = to_play_id;
        true
    }

    pub fn next_track(&mut self) -> Option<(u64, Track)> {
        self.select_position(self.next_position(false)?)
    }

    fn automatic_next(&mut self) -> Option<(u64, Track)> {
        self.select_position(self.next_position(true)?)
    }

    pub fn prev_track(&mut self, position_secs: f32) -> PrevStep {
        let Some(idx) = self.position else {
            return PrevStep::None;
        };
        if position_secs > 4.0 {
            return PrevStep::Rewind;
        }
        if idx == 0 && self.repeat != Repeat::All {
            return PrevStep::Rewind;
        }
        let prev = idx.checked_sub(1).unwrap_or(self.tracks.len() - 1);
        self.select_position(prev)
            .map_or(PrevStep::None, |(id, track)| {
                PrevStep::Play(id, Box::new(track))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track(id: &str) -> Track {
        Track {
            id: id.into(),
            title: format!("Track {id}").into(),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_secs: 180,
            ..Default::default()
        }
    }

    fn sample_list(ids: &[&str]) -> Arc<Vec<Track>> {
        Arc::new(ids.iter().map(|id| sample_track(id)).collect())
    }

    #[test]
    fn shuffle_preserves_the_selected_occurrence_and_visits_each_entry_once() {
        let tracks = sample_list(&["A", "A", "C", "D"]);
        let mut q = PlaybackQueue::new();
        let (play_id, _) = q.select_from(&tracks, 1).unwrap();
        q.toggle_shuffle();
        assert_eq!(q.current_source_index(), Some(1));
        assert!(q.is_current_play(play_id));
        assert!(Arc::ptr_eq(q.tracks(), &tracks));
        let mut visited = vec![1];
        while q.next_track().is_some() {
            visited.push(q.current_source_index().unwrap());
        }
        let last = q.current_source_index();
        visited.sort_unstable();
        assert_eq!(visited, [0, 1, 2, 3]);
        q.toggle_shuffle();
        assert_eq!(q.current_source_index(), last);
        assert_eq!(q.position(), last);
    }

    #[test]
    fn repeat_preload_and_eof_agree_but_manual_skip_leaves_repeat_one() {
        let mut q = PlaybackQueue::new();
        let (first, _) = q.select_from(&sample_list(&["A", "B"]), 0).unwrap();
        q.repeat = Repeat::One;
        let (_, second, track) = q.prepare_preload_next().unwrap();
        assert_eq!(track.id, "A");
        assert!(q.commit_gapless_advance(first, second, &track));
        assert_eq!(q.automatic_next().unwrap().1.id, "A");
        assert_eq!(q.next_track().unwrap().1.id, "B");
        q.repeat = Repeat::All;
        assert_eq!(q.peek_next().unwrap().id, "A");
        assert_eq!(q.automatic_next().unwrap().1.id, "A");
        assert!(matches!(q.prev_track(0.), PrevStep::Play(_, track) if track.id == "B"));
        q.repeat = Repeat::Off;
        assert!(q.prepare_preload_next().is_none());
    }

    #[test]
    fn play_next_starts_an_empty_queue_and_leaves_repeat_one() {
        let mut q = PlaybackQueue::new();
        q.repeat = Repeat::One;
        q.toggle_shuffle();
        let (id, first) = q.insert_next(sample_track("A")).unwrap();
        assert_eq!(first.id, "A");
        assert_eq!(q.repeat, Repeat::Off);
        q.repeat = Repeat::One;
        assert!(q.insert_next(sample_track("B")).is_none());
        assert!(q.is_current_play(id));
        assert_eq!(q.peek_next().unwrap().id, "B");
        assert_eq!(q.order(), Some([0, 1].as_slice()));
    }

    #[test]
    fn append_preserves_order_duplicates_and_pending_playback() {
        for shuffled in [false, true] {
            let tracks = sample_list(&["A", "B", "C"]);
            let mut q = PlaybackQueue::new();
            let (id, _) = q.select_from(&tracks, 1).unwrap();
            if shuffled {
                q.restore_order(vec![2, 1, 0]);
            }
            let (_, next, track) = q.prepare_preload_next().unwrap();
            assert!(q.append(sample_track("B")).is_none());
            assert_eq!(tracks.len(), 3);
            assert_eq!(q.position(), Some(1));
            assert_eq!(q.source_index(3), Some(3));
            assert!(q.commit_gapless_advance(id, next, &track));
            assert_eq!(q.next_track().unwrap().1.id, "B");
            assert_eq!(q.current_source_index(), Some(3));
        }
    }

    #[test]
    fn append_selects_only_the_first_track_and_keeps_repeat_one() {
        let mut q = PlaybackQueue::new();
        q.toggle_shuffle();
        q.repeat = Repeat::One;
        let (id, first) = q.append(sample_track("A")).unwrap();
        assert!(q.append(sample_track("B")).is_none());
        assert_eq!(q.order(), Some([0, 1].as_slice()));
        assert!(q.is_current_play(id));
        assert_eq!(q.peek_next(), Some(&first));
    }

    #[test]
    fn edits_preserve_current_play_until_its_own_occurrence_is_removed() {
        for shuffled in [false, true] {
            let tracks = sample_list(&["A", "A", "B"]);
            let mut q = PlaybackQueue::new();
            let (id, _) = q.select_from(&tracks, 1).unwrap();
            if shuffled {
                q.restore_order(vec![2, 1, 0]);
            }
            let (_, stale, stale_track) = q.prepare_preload_next().unwrap();
            q.insert_next(sample_track("C"));
            assert!(!q.commit_gapless_advance(id, stale, &stale_track));
            q.remove(0);
            assert_eq!(q.position(), Some(0));
            assert_eq!(q.peek_next().unwrap().id, "C");
            q.swap(1, 2);
            q.swap(1, 0);
            assert_eq!(q.position(), Some(1));
            assert!(q.is_current_play(id));
            let (next, track) = q.remove(1).unwrap();
            assert_eq!(track.id, "C");
            assert_ne!(next, id);
            assert_eq!(tracks.len(), 3);
            q.remove(0);
            assert!(q.remove(0).is_none());
            assert!(!q.is_current_play(next));
            assert!(q.position().is_none());
        }
    }

    #[test]
    fn stale_menu_cannot_edit_the_new_entry_or_force_a_deep_copy() {
        let mut queue = PlaybackQueue::new();
        queue
            .select_from(&sample_list(&["A", "B", "C"]), 1)
            .unwrap();
        let list = Arc::downgrade(queue.tracks());
        let id_ptr = queue.tracks()[1].id.as_ptr();
        assert!(queue.matches_entry(&list, 1, 1));
        queue.swap(0, 1);
        assert!(!queue.matches_entry(&list, 1, 1));
        queue.insert_next(sample_track("D"));
        assert_eq!(queue.tracks()[0].id.as_ptr(), id_ptr);
        queue.remove(1);
        assert_eq!(queue.tracks()[0].id.as_ptr(), id_ptr);
        let list = Arc::downgrade(queue.tracks());
        queue.restore_order(vec![1, 2, 0]);
        assert!(!queue.matches_entry(&list, 0, 0));
    }

    #[test]
    fn replacing_the_next_track_with_another_version_invalidates_its_preload() {
        let mut q = PlaybackQueue::new();
        let (id, _) = q.select_from(&sample_list(&["A", "B"]), 0).unwrap();
        let (_, stale, track) = q.prepare_preload_next().unwrap();
        let mut replacement = track.clone();
        replacement.album = "New album".into();
        q.insert_next(replacement);
        assert!(!q.is_pending_preload(id, stale, &track));
        assert!(!q.commit_gapless_advance(id, stale, &track));
        q.remove(1);
        let (_, pending, _) = q.prepare_preload_next().unwrap();
        assert!(!q.is_pending_preload(id, stale, &track));
        assert!(q.commit_gapless_advance(id, pending, &track));
        q.repeat = Repeat::All;
        assert_eq!(q.remove(1).unwrap().1.id, "A");
    }

    #[test]
    fn flow_trims_played_entries_in_playback_order() {
        let tracks = Arc::new((0..125).map(|id| sample_track(&id.to_string())).collect());
        let mut q = PlaybackQueue::new();
        let order: Vec<_> = (0..125).map(|i| i * 7 % 125).collect();
        let (id, _) = q.select_from(&tracks, order[123]).unwrap();
        q.restore_order(order.clone());
        assert!(q.append_flow(vec![sample_track("new")]));
        assert_eq!(q.len(), 103);
        assert_eq!(q.position(), Some(100));
        for (i, &source) in order[23..].iter().enumerate() {
            assert_eq!(q.tracks()[q.source_index(i).unwrap()], tracks[source]);
        }
        assert_eq!(q.retry_current(id).unwrap().1, tracks[order[123]]);
        assert_eq!(q.next_track().unwrap().1, tracks[order[124]]);
        assert_eq!(q.next_track().unwrap().1.id, "new");
        q.toggle_shuffle();
        assert_eq!(q.position(), Some(102));
        assert_eq!(tracks.len(), 125);
    }

    #[test]
    fn flow_advances_once_before_or_after_refill_and_respects_pause() {
        for (late, pause) in [(false, false), (true, false), (true, true)] {
            let mut queue = PlaybackQueue::new();
            let (id, _) = queue.select_from(&sample_list(&["A"]), 0).unwrap();
            let mut refill = FlowRefill::default();
            assert!(refill.request());
            assert!(!refill.request());
            if late {
                assert!(refill.advance(&mut queue, Some(id), true).is_none());
                assert!(refill.waiting);
                if pause {
                    refill.waiting = false;
                }
            }
            refill.received(queue.append_flow(vec![sample_track("B")]));
            let next = refill.advance(&mut queue, (!late).then_some(id), true);
            assert_eq!(next.map(|(_, t)| t.id), (!pause).then(|| "B".into()));
            assert!(!refill.waiting);
            assert!(refill.advance(&mut queue, None, true).is_none());
        }
    }

    #[test]
    fn flow_retries_once_on_empty_or_duplicate_response() {
        let mut queue = PlaybackQueue::new();
        let (id, _) = queue.select_from(&sample_list(&["A"]), 0).unwrap();
        let mut refill = FlowRefill::default();
        assert!(refill.request());
        refill.received(queue.append_flow(vec![sample_track("A")]));
        assert!(refill.request());
        refill.received(false);
        assert!(!refill.request());
        queue.reset_for_auth_change();
        assert!(refill.advance(&mut queue, Some(id), true).is_none());
        assert!(!refill.waiting);
    }

    #[test]
    fn flow_refill_preserves_play_id_and_skips_duplicate_recommendations() {
        let mut queue = PlaybackQueue::new();
        let tracks = sample_list(&["A", "B"]);
        let (play, _) = queue.select_from(&tracks, 1).unwrap();
        assert!(queue.append_flow(vec![
            sample_track("B"),
            sample_track("C"),
            sample_track("C")
        ]));
        assert_eq!(queue.len(), 3);
        assert_eq!(queue.current_source_index(), Some(1));
        assert!(queue.is_current_play(play));
        assert!(!queue.append_flow(vec![sample_track("A")]));
        assert_eq!(queue.next_track().unwrap().1.id, "C");
        assert_eq!(tracks.len(), 2);
    }

    #[test]
    fn test_rapid_switch_invalidates_previous_play_gen() {
        let mut q = PlaybackQueue::new();
        let list = sample_list(&["A", "B"]);

        let (gen_a, track_a) = q.select_from(&list, 0).unwrap();
        assert_eq!(track_a.id, "A");
        assert!(q.is_current_play(gen_a));

        let (gen_b, track_b) = q.select_from(&list, 1).unwrap();
        assert_eq!(track_b.id, "B");
        assert!(!q.is_current_play(gen_a));
        assert!(q.is_current_play(gen_b));
    }

    #[test]
    fn test_logout_invalidates_all_generations() {
        let mut q = PlaybackQueue::new();
        let list = sample_list(&["1", "2"]);
        let ep = q.auth_epoch();
        let (play, _) = q.select_from(&list, 0).unwrap();

        let new_ep = q.reset_for_auth_change();
        assert_ne!(new_ep, ep);
        assert!(!q.is_current_play(play));
        assert!(q.next_track().is_none());
    }

    #[test]
    fn test_prev_track_rewind_vs_previous() {
        let mut q = PlaybackQueue::new();
        let list = sample_list(&["1", "2"]);
        q.select_from(&list, 1).unwrap();

        assert_eq!(q.prev_track(10.0), PrevStep::Rewind);
        match q.prev_track(1.5) {
            PrevStep::Play(_, t) => assert_eq!(t.id, "1"),
            other => panic!("expected Play, got {other:?}"),
        }
    }

    #[test]
    fn test_prepare_preload_and_consecutive_gapless_play_id_isolation() {
        let mut q = PlaybackQueue::new();
        let list = sample_list(&["1", "2", "3"]);
        let (id1, _) = q.select_from(&list, 0).unwrap();

        // Reserve preload for track 2 without mutating active play_gen yet
        let (for1, id2, t2) = q.prepare_preload_next().unwrap();
        assert_eq!(for1, id1);
        assert_eq!(t2.id, "2");
        assert_ne!(id2, id1);
        assert!(q.is_current_play(id1));
        assert!(!q.commit_gapless_advance(id1, id2, &sample_track("wrong")));

        // Commit T1 -> T2 and verify T2 -> T3 preload picks up id2
        assert!(q.commit_gapless_advance(id1, id2, &t2));
        assert!(q.is_current_play(id2));
        let (for2, id3, t3) = q.prepare_preload_next().unwrap();
        assert_eq!(for2, id2);
        assert_eq!(t3.id, "3");

        // User manually switches to track 1 before T2 -> T3 commits -> no play_id collision
        let (manual_id, _) = q.select_from(&list, 0).unwrap();
        assert_ne!(manual_id, id3);
        assert!(!q.commit_gapless_advance(id2, id3, &t3));
        assert!(q.is_current_play(manual_id));

        q.select_from(&list, 2).unwrap();
        assert!(q.peek_next().is_none());
        assert!(q.prepare_preload_next().is_none());
    }
}
