//! Reads the prepared audio ahead of the laser, so a slow disk doesn't starve the drive.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

pub const AUDIO_SECTOR_BYTES: usize = 2352;
/// About 95 s of audio at 1x, 2 s at 48x.
const BUFFER_BYTES: usize = 16 * 1024 * 1024;
/// A local file that hasn't produced one chunk by now won't.
const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Consecutive sectors of one range.
#[derive(Debug)]
pub struct Chunk {
    pub data: Vec<u8>,
}

impl Chunk {
    pub fn sectors(&self) -> u32 {
        (self.data.len() / AUDIO_SECTOR_BYTES) as u32
    }
}

#[derive(Default)]
struct State {
    chunks: VecDeque<Chunk>,
    /// Set when the reader is done; an error comes after the chunks read before it.
    finished: Option<Result<(), String>>,
    abandoned: bool,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    capacity: usize,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct ReadAhead {
    shared: Arc<Shared>,
    reader: Option<JoinHandle<()>>,
}

impl ReadAhead {
    /// Read `ranges` of sectors from `file` in order, in chunks of at most `chunk_sectors` that
    /// never span two ranges.
    pub fn start(file: File, ranges: Vec<Range<u32>>, chunk_sectors: u32) -> Self {
        let chunk_bytes = chunk_sectors as usize * AUDIO_SECTOR_BYTES;
        let shared = Arc::new(Shared {
            state: Mutex::default(),
            changed: Condvar::new(),
            capacity: (BUFFER_BYTES / chunk_bytes).max(2),
        });
        let reader = std::thread::spawn({
            let shared = shared.clone();
            move || {
                let result = read_all(file, &ranges, chunk_sectors, &shared);
                shared.lock().finished = Some(result);
                shared.changed.notify_all();
            }
        });
        Self {
            shared,
            reader: Some(reader),
        }
    }

    /// Wait until the buffer is full or everything has been read.
    pub fn fill(&self) -> Result<(), String> {
        let capacity = self.shared.capacity;
        let state = self.wait(|state| state.chunks.len() >= capacity)?;
        match &state.finished {
            Some(Err(err)) => Err(err.clone()),
            _ => Ok(()),
        }
    }

    /// The next chunk, or `None` at the end.
    pub fn next(&self) -> Result<Option<Chunk>, String> {
        let mut state = self.wait(|state| !state.chunks.is_empty())?;
        let chunk = state.chunks.pop_front();
        self.shared.changed.notify_all();
        match (&chunk, &state.finished) {
            (None, Some(Err(err))) => Err(err.clone()),
            _ => Ok(chunk),
        }
    }

    /// How full the buffer is. A reader with nothing left to read counts as full.
    pub fn percent(&self) -> u8 {
        let state = self.shared.lock();
        if state.finished.is_some() {
            return 100;
        }
        (state.chunks.len() * 100 / self.shared.capacity) as u8
    }

    fn wait(&self, enough: impl Fn(&State) -> bool) -> Result<MutexGuard<'_, State>, String> {
        let (state, timeout) = self
            .shared
            .changed
            .wait_timeout_while(self.shared.lock(), READ_TIMEOUT, |state| {
                !enough(state) && state.finished.is_none()
            })
            .unwrap_or_else(PoisonError::into_inner);
        if timeout.timed_out() {
            return Err("reading the prepared audio took too long".to_string());
        }
        Ok(state)
    }
}

impl Drop for ReadAhead {
    fn drop(&mut self) {
        self.shared.lock().abandoned = true;
        self.shared.changed.notify_all();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn read_all(
    mut file: File,
    ranges: &[Range<u32>],
    chunk_sectors: u32,
    shared: &Shared,
) -> Result<(), String> {
    for range in ranges {
        file.seek(SeekFrom::Start(
            u64::from(range.start) * AUDIO_SECTOR_BYTES as u64,
        ))
        .map_err(|err| err.to_string())?;
        let mut at = range.start;
        while at < range.end {
            let sectors = chunk_sectors.min(range.end - at);
            let mut data = vec![0u8; sectors as usize * AUDIO_SECTOR_BYTES];
            file.read_exact(&mut data).map_err(|err| err.to_string())?;
            at += sectors;

            let mut state = shared
                .changed
                .wait_while(shared.lock(), |state| {
                    state.chunks.len() >= shared.capacity && !state.abandoned
                })
                .unwrap_or_else(PoisonError::into_inner);
            if state.abandoned {
                return Ok(());
            }
            state.chunks.push_back(Chunk { data });
            shared.changed.notify_all();
        }
    }
    Ok(())
}
