use serde::{Deserialize, Serialize};

use crate::model::{QueueEntry, QueueSnapshot, RepeatMode, Track};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct QueueRecord {
	id: u64,
	seq: u64,
	track: Track,
}

impl QueueRecord {
	fn entry(&self) -> QueueEntry {
		QueueEntry {
			id: self.id,
			track: self.track.clone(),
		}
	}
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PersistedQueue {
	pub items: Vec<PersistedQueueItem>,
	pub current_id: Option<u64>,
	pub shuffle: bool,
	pub repeat: RepeatMode,
	pub next_id: u64,
	pub next_seq: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PersistedQueueItem {
	pub id: u64,
	pub seq: u64,
	pub track: Track,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoveOutcome {
	pub removed: bool,
	pub current_removed: bool,
	pub current_changed: bool,
	pub new_current: Option<u64>,
}

/// The queue is the playback order. `seq` remembers insertion order so turning
/// shuffle off restores the pre-shuffle ordering.
#[derive(Clone, Debug, Default)]
pub struct Queue {
	items: Vec<QueueRecord>,
	current: Option<usize>,
	shuffle: bool,
	repeat: RepeatMode,
	next_id: u64,
	next_seq: u64,
}

impl Queue {
	pub fn from_persisted(persisted: PersistedQueue) -> Self {
		let items: Vec<QueueRecord> = (
			persisted
			. items
			. into_iter()
			. map(|item| QueueRecord { id: item.id, seq: item.seq, track: item.track })
			. collect()
		);
		let current = (
			persisted
			. current_id
			. and_then(|id| items.iter().position(|item| item.id == id))
		);
		let max_id = items.iter().map(|item| item.id).max().unwrap_or(0);
		let max_seq = items.iter().map(|item| item.seq).max().unwrap_or(0);
		Self {
			items,
			current,
			shuffle: persisted.shuffle,
			repeat: persisted.repeat,
			next_id: persisted.next_id.max(max_id + 1),
			next_seq: persisted.next_seq.max(max_seq + 1),
		}
	}

	pub fn to_persisted(&self) -> PersistedQueue {
		PersistedQueue {
			items: (
				self
				. items
				. iter()
				. map(|item| PersistedQueueItem {
					id: item.id,
					seq: item.seq,
					track: item.track.clone(),
				})
				. collect()
			),
			current_id: self.current().map(|item| item.id),
			shuffle: self.shuffle,
			repeat: self.repeat,
			next_id: self.next_id,
			next_seq: self.next_seq,
		}
	}

	pub fn snapshot(&self) -> QueueSnapshot {
		QueueSnapshot {
			items: self.items.iter().map(QueueRecord::entry).collect(),
			current_index: self.current,
			shuffle: self.shuffle,
			repeat: self.repeat,
		}
	}

	pub fn is_empty(&self) -> bool {
		self.items.is_empty()
	}

	#[cfg(test)]
	pub fn current_index(&self) -> Option<usize> {
		self.current
	}

	pub fn current(&self) -> Option<QueueEntry> {
		self.current.and_then(|index| self.items.get(index)).map(QueueRecord::entry)
	}

	#[cfg(test)]
	pub fn current_id(&self) -> Option<u64> {
		self.current().map(|entry| entry.id)
	}

	pub fn item(&self, id: u64) -> Option<QueueEntry> {
		self.items.iter().find(|item| item.id == id).map(QueueRecord::entry)
	}

	pub fn shuffle_enabled(&self) -> bool {
		self.shuffle
	}

	pub fn repeat_mode(&self) -> RepeatMode {
		self.repeat
	}

	fn allocate(&mut self, track: Track) -> QueueRecord {
		let id = self.next_id;
		self.next_id += 1;
		let seq = self.next_seq;
		self.next_seq += 1;
		QueueRecord { id, seq, track }
	}

	fn unique_tracks(tracks: &[Track]) -> Vec<Track> {
		let mut unique: Vec<Track> = Vec::new();
		for track in tracks {
			if !unique.iter().any(|existing| existing.id == track.id) {
				unique.push(track.clone());
			}
		}
		unique
	}

	/// Inserts tracks directly after the current track and makes the first
	/// inserted track current. With an empty queue this starts at index zero.
	pub fn play_now(&mut self, tracks: &[Track]) -> Option<u64> {
		let unique = Self::unique_tracks(tracks);
		if unique.is_empty() {
			return None;
		}
		let new_records: Vec<QueueRecord> = (
			unique
			. into_iter()
			. map(|track| self.allocate(track))
			. collect()
		);
		let first_new_id = new_records[0].id;
		match self.current {
			Some(index) => {
				let insert_at = index + 1;
				self.items.splice(insert_at..insert_at, new_records);
				self.current = Some(insert_at);
			}
			None => {
				self.items.splice(0..0, new_records);
				self.current = Some(0);
			}
		}
		Some(first_new_id)
	}

	/// Inserts tracks directly after the current track without changing what is
	/// playing. With no current track the tracks are placed at the front.
	pub fn play_next(&mut self, tracks: &[Track]) -> Vec<u64> {
		let unique = Self::unique_tracks(tracks);
		if unique.is_empty() {
			return Vec::new();
		}
		let new_records: Vec<QueueRecord> = (
			unique
			. into_iter()
			. map(|track| self.allocate(track))
			. collect()
		);
		let ids: Vec<u64> = new_records.iter().map(|record| record.id).collect();
		match self.current {
			Some(index) => {
				let insert_at = index + 1;
				self.items.splice(insert_at..insert_at, new_records);
			}
			None => {
				self.items.splice(0..0, new_records);
				self.current = Some(0);
			}
		}
		ids
	}

	/// Appends tracks to the end of the queue. With an empty queue the first
	/// appended track becomes the current selection, but playback does not start.
	pub fn add_to_queue(&mut self, tracks: &[Track]) -> Vec<u64> {
		let unique = Self::unique_tracks(tracks);
		if unique.is_empty() {
			return Vec::new();
		}
		let new_records: Vec<QueueRecord> = (
			unique
			. into_iter()
			. map(|track| self.allocate(track))
			. collect()
		);
		let ids: Vec<u64> = new_records.iter().map(|record| record.id).collect();
		self.items.extend(new_records);
		if self.current.is_none() {
			self.current = Some(0);
		}
		ids
	}

	pub fn jump_to(&mut self, id: u64) -> Option<usize> {
		let index = self.items.iter().position(|item| item.id == id)?;
		self.current = Some(index);
		Some(index)
	}

	pub fn remove(&mut self, id: u64) -> RemoveOutcome {
		let Some(index) = self.items.iter().position(|item| item.id == id) else {
			return RemoveOutcome {
				removed: false,
				current_removed: false,
				current_changed: false,
				new_current: None,
			};
		};
		let old_current = self.current;
		let old_current_id = self.current().map(|entry| entry.id);
		let current_removed = old_current == Some(index);
		self.items.remove(index);
		if let Some(current) = old_current {
			if index == current {
				// Advance to what was the next track. If this was the last item,
				// leave no current selection so playback stops.
				self.current = if index < self.items.len() { Some(index) } else { None };
			} else if index < current {
				self.current = Some(current - 1);
			}
		}
		let new_current = self.current().map(|entry| entry.id);
		RemoveOutcome {
			removed: true,
			current_removed,
			current_changed: new_current != old_current_id,
			new_current,
		}
	}

	/// Moves an item to a final zero-based index while keeping the same current
	/// track selected.
	pub fn move_item(&mut self, id: u64, to_index: usize) -> bool {
		let Some(from) = self.items.iter().position(|item| item.id == id) else {
			return false;
		};
		if self.items.is_empty() {
			return false;
		}
		let to = to_index.min(self.items.len() - 1);
		if from == to {
			return false;
		}
		let current_id = self.current().map(|entry| entry.id);
		let record = self.items.remove(from);
		self.items.insert(to, record);
		if let Some(current_id) = current_id {
			self.current = self.items.iter().position(|item| item.id == current_id);
		}
		if !self.shuffle {
			self.renumber_sequence();
		}
		true
	}

	fn renumber_sequence(&mut self) {
		for (index, item) in self.items.iter_mut().enumerate() {
			item.seq = index as u64;
		}
		self.next_seq = self.items.len() as u64;
	}

	pub fn clear(&mut self) {
		self.items.clear();
		self.current = None;
	}

	/// Keeps only the current track, making it the first item. Returns whether
	/// any other items were removed. Without a current track the queue is
	/// emptied.
	pub fn retain_current(&mut self) -> bool {
		let Some(current_id) = (
			self
			. current
			. and_then(|index| self.items.get(index))
			. map(|item| item.id)
		) else {
			let had_items = !self.items.is_empty();
			self.items.clear();
			self.current = None;
			return had_items;
		};
		let had_other_items = self.items.iter().any(|item| item.id != current_id);
		if had_other_items {
			self.items.retain(|item| item.id == current_id);
		}
		self.current = Some(0);
		had_other_items
	}

	/// Updates the current index when the audio thread reports that a queued
	/// item became audible. Returns the new index when the item exists.
	pub fn on_started(&mut self, queue_id: u64) -> Option<usize> {
		let index = self.items.iter().position(|item| item.id == queue_id)?;
		self.current = Some(index);
		Some(index)
	}

	pub fn next_id(&self) -> Option<u64> {
		self.current.and_then(|index| self.items.get(index + 1)).map(|item| item.id)
	}

	pub fn previous_id(&self) -> Option<u64> {
		self
		. current
		. and_then(|index| index.checked_sub(1))
		. and_then(|index| self.items.get(index))
		. map(|item| item.id)
	}

	pub fn first_id(&self) -> Option<u64> {
		self.items.first().map(|item| item.id)
	}

	/// Sets shuffle and shuffles only the upcoming portion of the queue. When
	/// disabled, insertion order is restored.
	pub fn set_shuffle(&mut self, enabled: bool, seed: u64) {
		if enabled == self.shuffle {
			return;
		}
		if enabled {
			let current_id = self.current().map(|entry| entry.id);
			let start = self.current.map(|index| index + 1).unwrap_or(0);
			shuffle_slice(&mut self.items[start..], seed);
			if let Some(current_id) = current_id {
				self.current = self.items.iter().position(|item| item.id == current_id);
			}
			self.shuffle = true;
		} else {
			let current_id = self.current().map(|entry| entry.id);
			self.items.sort_by_key(|item| item.seq);
			if let Some(current_id) = current_id {
				self.current = self.items.iter().position(|item| item.id == current_id);
			}
			self.shuffle = false;
		}
	}

	pub fn cycle_repeat(&mut self) -> RepeatMode {
		self.repeat = self.repeat.next();
		self.repeat
	}

	/// Items that follow the current track, already expanded for repeat. The
	/// boolean says whether the list repeats forever once exhausted.
	pub fn upcoming_plan(&self) -> (Vec<QueueEntry>, bool) {
		let Some(current) = self.current else {
			return (Vec::new(), false);
		};
		match self.repeat {
			RepeatMode::Off | RepeatMode::PauseAfterCurrent => (
				self.items[current + 1..].iter().map(QueueRecord::entry).collect(),
				false,
			),
			RepeatMode::One => (vec![self.items[current].entry()], true),
			RepeatMode::All => {
				let mut entries: Vec<QueueEntry> = (
					self.items[current + 1..]
					. iter()
					. map(QueueRecord::entry)
					. collect()
				);
				entries.extend(self.items[..=current].iter().map(QueueRecord::entry));
				(entries, true)
			}
		}
	}

	/// Items the audio runtime may start automatically after the current track.
	/// Pause-after-current keeps the next item queued for prefetching but does
	/// not hand it to the audio runtime, so playback stops at the boundary.
	pub fn audio_upcoming_plan(&self) -> (Vec<QueueEntry>, bool) {
		if self.repeat == RepeatMode::PauseAfterCurrent {
			return (Vec::new(), false);
		}
		self.upcoming_plan()
	}
}

pub fn shuffle_seed() -> u64 {
	let nanos = (
		std::time::SystemTime::now()
		. duration_since(std::time::UNIX_EPOCH)
		. map(|duration| duration.as_nanos() as u64)
		. unwrap_or(0x9e37_79b9_7f4a_7c15)
	);
	nanos ^ 0xa076_1d64_78bd_642f
}

fn shuffle_slice<T>(slice: &mut [T], seed: u64) {
	let mut state = if seed == 0 { 0x9e37_79b9_7f4a_7c15 } else { seed };
	for index in (1..slice.len()).rev() {
		state ^= state << 13;
		state ^= state >> 7;
		state ^= state << 17;
		let other = (state % (index as u64 + 1)) as usize;
		slice.swap(index, other);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::model::Track;

	fn tracks(count: usize) -> Vec<Track> {
		(0..count)
		. map(|index| Track::local(std::path::Path::new(&format!("C:/music/{index}.wav"))))
		. collect()
	}

	fn labels(queue: &Queue) -> Vec<String> {
		queue.snapshot().items.into_iter().map(|entry| entry.track.name).collect()
	}

	#[test]
	fn play_now_on_empty_starts_first_track() {
		let mut queue = Queue::default();
		let tracks = tracks(3);
		let id = queue.play_now(&tracks[0..1]);
		assert_eq!(id, Some(queue.current_id().unwrap()));
		assert_eq!(labels(&queue), vec!["0.wav"]);
		assert_eq!(queue.current_index(), Some(0));
	}

	#[test]
	fn play_now_inserts_after_current_and_switches() {
		let mut queue = Queue::default();
		let tracks = tracks(4);
		queue.add_to_queue(&[tracks[0].clone(), tracks[1].clone(), tracks[3].clone()]);
		let id = queue.play_now(&[tracks[2].clone()]).unwrap();
		assert_eq!(labels(&queue), vec!["0.wav", "2.wav", "1.wav", "3.wav"]);
		assert_eq!(queue.current_id(), Some(id));
		assert_eq!(queue.current().unwrap().track.name, "2.wav");
	}

	#[test]
	fn play_now_with_multiple_tracks_switches_to_first_inserted() {
		let mut queue = Queue::default();
		let tracks = tracks(4);
		queue.play_now(&[tracks[0].clone()]);
		let first = queue.play_now(&[tracks[2].clone(), tracks[3].clone()]).unwrap();
		assert_eq!(labels(&queue), vec!["0.wav", "2.wav", "3.wav"]);
		assert_eq!(queue.current_id(), Some(first));
	}

	#[test]
	fn play_next_inserts_after_current_without_switching() {
		let mut queue = Queue::default();
		let tracks = tracks(4);
		queue.play_now(&[tracks[0].clone()]);
		queue.add_to_queue(&[tracks[3].clone()]);
		let current = queue.current_id();
		queue.play_next(&[tracks[1].clone(), tracks[2].clone()]);
		assert_eq!(labels(&queue), vec!["0.wav", "1.wav", "2.wav", "3.wav"]);
		assert_eq!(queue.current_id(), current);
	}

	#[test]
	fn add_to_queue_appends_without_switching() {
		let mut queue = Queue::default();
		let tracks = tracks(3);
		queue.play_now(&[tracks[2].clone()]);
		let current = queue.current_id();
		queue.add_to_queue(&[tracks[0].clone(), tracks[1].clone()]);
		assert_eq!(labels(&queue), vec!["2.wav", "0.wav", "1.wav"]);
		assert_eq!(queue.current_id(), current);
	}

	#[test]
	fn add_to_queue_on_empty_selects_first_but_does_not_auto_pick_another() {
		let mut queue = Queue::default();
		let tracks = tracks(2);
		queue.add_to_queue(&tracks);
		assert_eq!(queue.current_index(), Some(0));
	}

	#[test]
	fn removing_current_advances_to_next() {
		let mut queue = Queue::default();
		let tracks = tracks(3);
		queue.add_to_queue(&tracks);
		queue.jump_to(queue.snapshot().items[1].id);
		let removed = queue.snapshot().items[1].id;
		let outcome = queue.remove(removed);
		assert!(outcome.current_removed);
		assert_eq!(outcome.new_current, Some(queue.snapshot().items[1].id));
		assert_eq!(queue.current().unwrap().track.name, "2.wav");
	}

	#[test]
	fn removing_last_current_leaves_no_current_selection() {
		let mut queue = Queue::default();
		let tracks = tracks(3);
		queue.add_to_queue(&tracks);
		queue.jump_to(queue.snapshot().items[2].id);
		let removed = queue.snapshot().items[2].id;
		let outcome = queue.remove(removed);
		assert!(outcome.current_removed);
		assert_eq!(outcome.new_current, None);
		assert_eq!(queue.current_index(), None);
	}

	#[test]
	fn removing_before_current_keeps_same_track_current() {
		let mut queue = Queue::default();
		let tracks = tracks(3);
		queue.add_to_queue(&tracks);
		queue.jump_to(queue.snapshot().items[2].id);
		let current = queue.current_id();
		let first = queue.snapshot().items[0].id;
		let outcome = queue.remove(first);
		assert!(!outcome.current_removed);
		assert_eq!(queue.current_id(), current);
		assert_eq!(queue.current_index(), Some(1));
	}

	#[test]
	fn move_keeps_current_track_selected() {
		let mut queue = Queue::default();
		let tracks = tracks(4);
		queue.add_to_queue(&tracks);
		let items = queue.snapshot().items;
		queue.jump_to(items[2].id);
		let current = queue.current_id();
		assert!(queue.move_item(items[3].id, 0));
		assert_eq!(labels(&queue), vec!["3.wav", "0.wav", "1.wav", "2.wav"]);
		assert_eq!(queue.current_id(), current);
		assert_eq!(queue.current_index(), Some(3));
	}

	#[test]
	fn retain_current_keeps_only_the_current_track() {
		let mut queue = Queue::default();
		let tracks = tracks(4);
		queue.add_to_queue(&tracks);
		let items = queue.snapshot().items;
		queue.jump_to(items[2].id);
		let current = queue.current_id();
		assert!(queue.retain_current());
		assert_eq!(labels(&queue), vec!["2.wav"]);
		assert_eq!(queue.current_id(), current);
		assert_eq!(queue.current_index(), Some(0));
		assert!(!queue.retain_current());
		assert_eq!(labels(&queue), vec!["2.wav"]);
		queue.clear();
		assert!(!queue.retain_current());
		assert!(queue.snapshot().items.is_empty());
	}

	#[test]
	fn plans_follow_repeat_modes() {
		let mut queue = Queue::default();
		let tracks = tracks(3);
		queue.add_to_queue(&tracks);
		queue.jump_to(queue.snapshot().items[1].id);
		let (upcoming, cycle) = queue.upcoming_plan();
		assert_eq!(
			upcoming.iter().map(|entry| entry.track.name.as_str()).collect::<Vec<_>>(),
			vec!["2.wav"],
		);
		assert!(!cycle);

		queue.cycle_repeat();
		assert_eq!(queue.repeat_mode(), RepeatMode::All);
		let (upcoming, cycle) = queue.upcoming_plan();
		assert_eq!(
			upcoming.iter().map(|entry| entry.track.name.as_str()).collect::<Vec<_>>(),
			vec!["2.wav", "0.wav", "1.wav"]
		);
		assert!(cycle);

		queue.cycle_repeat();
		assert_eq!(queue.repeat_mode(), RepeatMode::One);
		let (upcoming, cycle) = queue.upcoming_plan();
		assert_eq!(upcoming.len(), 1);
		assert_eq!(upcoming[0].track.name, "1.wav");
		assert!(cycle);

		queue.cycle_repeat();
		assert_eq!(queue.repeat_mode(), RepeatMode::PauseAfterCurrent);
		let (upcoming, cycle) = queue.upcoming_plan();
		assert_eq!(
			upcoming.iter().map(|entry| entry.track.name.as_str()).collect::<Vec<_>>(),
			vec!["2.wav"],
		);
		assert!(!cycle);
		let (upcoming, cycle) = queue.audio_upcoming_plan();
		assert!(upcoming.is_empty());
		assert!(!cycle);

		queue.cycle_repeat();
		assert_eq!(queue.repeat_mode(), RepeatMode::Off);
	}

	#[test]
	fn shuffle_only_reorders_upcoming_and_restores_order() {
		let mut queue = Queue::default();
		let tracks = tracks(8);
		queue.add_to_queue(&tracks);
		queue.jump_to(queue.snapshot().items[2].id);
		let current = queue.current_id();
		let before = labels(&queue);
		queue.set_shuffle(true, 12345);
		assert_eq!(labels(&queue)[..3], before[..3]);
		assert_eq!(queue.current_id(), current);
		let mut shuffled = labels(&queue);
		assert_ne!(shuffled, before);
		shuffled.sort();
		assert_eq!(
			shuffled,
			vec!["0.wav", "1.wav", "2.wav", "3.wav", "4.wav", "5.wav", "6.wav", "7.wav"],
		);
		queue.set_shuffle(false, 0);
		assert_eq!(labels(&queue), before);
		assert_eq!(queue.current_id(), current);
		assert_eq!(queue.current_index(), Some(2));
	}

	#[test]
	fn persisted_queue_round_trips() {
		let mut queue = Queue::default();
		let tracks = tracks(3);
		queue.add_to_queue(&tracks);
		queue.jump_to(queue.snapshot().items[1].id);
		queue.cycle_repeat();
		queue.cycle_repeat();
		queue.cycle_repeat();
		assert_eq!(queue.repeat_mode(), RepeatMode::PauseAfterCurrent);
		let restored = Queue::from_persisted(queue.to_persisted());
		assert_eq!(restored.snapshot(), queue.snapshot());
		assert_eq!(restored.current_id(), queue.current_id());
		let new_id = restored.to_persisted().next_id;
		assert_eq!(new_id, 3);
	}
}
