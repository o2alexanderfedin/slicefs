"""Temporary Linux runner diagnostics. Apply only to disposable source trees."""
from pathlib import Path
import sys

root = Path(sys.argv[1])/"crates"
p = root/"metadata/src/wal/journal.rs"
s = p.read_text()
names = ["REQUESTS","WAIT_NS","HOLD_NS","BATCHES","RECORDS","COMBINED","MAX_QUEUE","MAX_BYTES","SYNCS"]
defs = "".join(f"static {name}: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);\n" for name in names)
s += "\n"+defs
def patch(old, new):
    global s
    assert s.count(old)==1,old
    s=s.replace(old,new)
patch("p.records.push(record);","""p.records.push(record);
            MAX_BYTES.fetch_max(p.bytes as u64, Ordering::Relaxed);
            MAX_QUEUE.fetch_max(p.records.len() as u64, Ordering::Relaxed);""")
patch("for record in &batch {","""if !batch.is_empty() {
            BATCHES.fetch_add(1, Ordering::Relaxed);
            RECORDS.fetch_add(batch.len() as u64, Ordering::Relaxed);
            COMBINED.fetch_add(u64::from(batch.len()>1), Ordering::Relaxed);
        }
        for record in &batch {""")
patch("let mut w = self.writer.lock();\n        // Under","""let start = std::time::Instant::now();
        let mut w = self.writer.lock();
        let locked = std::time::Instant::now();
        REQUESTS.fetch_add(1, Ordering::Relaxed);
        WAIT_NS.fetch_add(locked.duration_since(start).as_nanos() as u64, Ordering::Relaxed);
        // Under""")
patch("self.drain_held(&mut w)\n    }\n\n    /// Writes the held","""let result = self.drain_held(&mut w);
        drop(w);
        HOLD_NS.fetch_add(locked.elapsed().as_nanos() as u64, Ordering::Relaxed);
        result
    }

    /// Writes the held""")
patch("if let Err(e) = self.log.sync() {","""SYNCS.fetch_add(1, Ordering::Relaxed);
        if let Err(e) = self.log.sync() {""")
s += 'impl Drop for JournalLog { fn drop(&mut self) { eprintln!("QUEUE {:?}", [' + ','.join(n+'.load(Ordering::Relaxed)' for n in names) + ']); } }\n'
p.write_text(s)
p=root/"storage/src/journal.rs"
s=p.read_text()
patch("let gen_now = s.gen;", """let gen_now = s.gen;
        eprintln!("DISKSYNC {:?}", [took.as_micros() as u64, s.cohort as u64, s.gathers]);""")
p.write_text(s)
