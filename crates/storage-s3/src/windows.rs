//! Read-once tails of sequential immutable pack GETs. A second read of the
//! same bytes (including a verification retry) always reaches the backend.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use storage_engine::tasks::{self, Charge};

const MIN: usize = 256 << 10;
const MAX: usize = 2 << 20;
const STREAMS: usize = 16;

#[derive(Default)]
struct Cursor {
    next: u64,
    run: usize,
    tail: Option<Tail>,
}

struct Tail {
    data: Vec<u8>,
    pos: usize,
    _charge: Charge,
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

impl Cursor {
    fn read<C>(&mut self, off: u64, dst: &mut [u8], mut get: impl FnMut(u64, &mut [u8]) -> Result<usize, C>,
        reserve: impl FnOnce(usize) -> Option<Charge>) -> Result<usize, C> {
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
                return Ok(size);
            }
            // Never splice a partial cached prefix onto a failed demand GET.
            self.tail = None;
        }
        let width = (MIN << self.run.saturating_sub(2).min(3)).max(size);
        let grant = (self.run >= 2 && size >= 4096 && width > size).then(|| reserve(width)).flatten();
        if let Some(charge) = grant {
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
        let mut c = Cursor::default();
        let mut buf = [0; 4096];
        for off in [0, 4096, 8192, 123, 123] {
            let n = c.read(off, &mut buf, |start, out| {
                assert_eq!((start, out.len()), (off, 4096));
                Ok::<_, ()>(out.len())
            }, |_| None).unwrap();
            assert_eq!(n, 4096);
        }
    }
}
