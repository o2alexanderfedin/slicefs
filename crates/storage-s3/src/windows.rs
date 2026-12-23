//! Read-once tails of sequential immutable pack GETs. A second read of the
//! same bytes (including a verification retry) always reaches the backend.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use storage_engine::tasks::{self, Charge};

const MIN: usize = 256 << 10;
const MAX: usize = 2 << 20;
const STREAMS: usize = 16;

struct Cursor<C = Charge> {
    next: u64,
    run: usize,
    tail: Option<Tail<C>>,
}

impl<C> Default for Cursor<C> {
    fn default() -> Self {
        Self { next: 0, run: 0, tail: None }
    }
}

struct Tail<C> {
    data: Vec<u8>,
    pos: usize,
    _charge: C,
}

type Streams = VecDeque<(storage::PackName, Arc<Mutex<Cursor>>)>;

#[derive(Default)]
pub(super) struct Windows(Mutex<Streams>);

impl Windows {
    pub(super) fn read(&self, name: storage::PackName, off: u64, dst: &mut [u8],
        get: impl FnMut(u64, &mut [u8]) -> storage::Result<usize>) -> storage::Result<usize> {
        let stream = {
            let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
            let cursor = all.iter().position(|(k, _)| *k == name)
                .and_then(|i| all.remove(i)).map(|(_, c)| c).unwrap_or_default();
            if all.len() >= STREAMS {
                all.pop_front();
            }
            all.push_back((name, cursor.clone()));
            cursor
        };
        // Independent demand never queues behind a slow network operation.
        let Ok(mut cursor) = stream.try_lock() else {
            let mut direct = get;
            return direct(off, dst);
        };
        cursor.read(off, dst, get, tasks::reserve)
    }
}

impl<B> Cursor<B> {
    fn read<C>(&mut self, off: u64, dst: &mut [u8], mut get: impl FnMut(u64, &mut [u8]) -> Result<usize, C>,
        reserve: impl FnOnce(usize) -> Option<B>) -> Result<usize, C> {
        let size = dst.len();
        if self.next != off || size == 0 || size >= MAX {
            self.run = 0;
            self.tail = None;
        }
        if let Some(t) = &mut self.tail {
            if t.data.len() - t.pos >= size {
                dst.copy_from_slice(&t.data[t.pos..t.pos + size]);
                t.pos += size;
                self.next = off.saturating_add(size as u64);
                if t.pos == t.data.len() {
                    self.tail = None;
                }
                tasks::note_window_hit();
                return Ok(size);
            }
            // Never splice a partial cached prefix onto a failed demand GET.
            self.tail = None;
        }
        let width = (MIN << self.run.saturating_sub(2).min(3)).max(size);
        let grant = (self.run >= 2 && size >= 4096 && width > size).then(|| reserve(width)).flatten();
        if let Some(charge) = grant {
            tasks::note_window_get();
            let mut data = vec![0; width];
            let n = get(off, &mut data)?;
            data.truncate(n);
            let served = n.min(size);
            dst[..served].copy_from_slice(&data[..served]);
            if n > served {
                self.tail = Some(Tail { data, pos: served, _charge: charge });
            }
            self.advance(off, served, size);
            return Ok(served);
        }
        let n = get(off, dst)?;
        self.advance(off, n, size);
        Ok(n)
    }

    fn advance(&mut self, off: u64, n: usize, wanted: usize) {
        self.next = off.saturating_add(n as u64);
        self.run = if n == wanted && n >= 4096 { (self.run + 1).min(5) } else { 0 };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressure_and_seeks_use_exact_demand() {
        let mut c = Cursor::<()>::default();
        let mut buf = [0; 4096];
        for off in [0, 4096, 8192, 123, 123] {
            let n = c.read(off, &mut buf, |start, out| {
                assert_eq!((start, out.len()), (off, 4096));
                Ok::<_, ()>(out.len())
            }, |_| None).unwrap();
            assert_eq!(n, 4096);
        }
    }

    #[test]
    fn sequential_tail_saves_gets_but_never_replays_a_bad_transfer() {
        let mut c = Cursor::<()>::default();
        let mut calls = Vec::new();
        let mut buf = vec![0; 128 << 10];
        let mut get = |start: u64, out: &mut [u8]| {
            calls.push((start, out.len()));
            for (i, byte) in out.iter_mut().enumerate() {
                *byte = ((start + i as u64) >> 17) as u8;
            }
            Ok::<_, ()>(out.len())
        };
        for i in [0u64, 1, 2, 3, 4, 5, 6, 7, 7] {
            let n = c.read(i << 17, &mut buf, &mut get, |_| Some(())).unwrap();
            assert_eq!(n, buf.len());
            assert!(buf.iter().all(|&b| b == i as u8));
        }
        assert_eq!(calls, [(0, 131072), (131072, 131072), (262144, MIN),
            (524288, 2 * MIN), (7 << 17, 131072)]);
    }

    #[test]
    fn failed_and_short_fills_do_not_expose_unfilled_bytes() {
        let mut c = Cursor::<()> { run: 3, ..Default::default() };
        let mut buf = [0xff; 4096];
        assert_eq!(c.read(0, &mut buf, |_, _| Err(7), |_| Some(())), Err(7));
        assert!(c.tail.is_none());
        let n = c.read(0, &mut buf, |_, out| {
            out[..3].fill(1);
            Ok::<_, ()>(3)
        }, |_| Some(())).unwrap();
        assert_eq!(n, 3);
        assert_eq!(&buf[..4], &[1, 1, 1, 0xff]);
        assert!(c.tail.is_none());
    }
}
