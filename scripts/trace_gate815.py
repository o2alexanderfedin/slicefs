from pathlib import Path
p=Path("crates/slicefs/src/fuse_callbacks.rs")
s=p.read_text()
i=s.index('fn file_fence(')
a=s.index('let _head = fs.hold_head();',i)
b=s.index('let _all = fs.gate_exclusive();',a)
c=b+len('let _all = fs.gate_exclusive();')
p.write_text(s[:a]+"""
                struct GateTrace(std::time::Instant, u128, u128);
                impl Drop for GateTrace {
                    fn drop(&mut self) {
                        eprintln!("815gate {} {} {}", self.1, self.2, self.0.elapsed().as_nanos());
                    }
                }
                let queued = std::time::Instant::now();
                """+s[a:b].replace("let _head = fs.hold_head();","let _head = fs.hold_head(); let before_head = queued.elapsed().as_nanos();")+"""
                let head_wait = before_head;
                let waiting = std::time::Instant::now();
                """+s[b:c]+"""
                let _trace = GateTrace(std::time::Instant::now(), head_wait, waiting.elapsed().as_nanos());
                """+s[c:])
