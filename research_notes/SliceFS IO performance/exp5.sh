#!/bin/bash
# exp5.sh: read floors. XP_NULLREAD (reply zeros, no work), XP_KEEPCACHE (FOPEN_KEEP_CACHE on rw mounts), XP_CTX.
set -u
ROUNDS=${ROUNDS:-3}; MIB=256
rm -rf /tmp/s && cp -r /src /tmp/s && cd /tmp/s
python3 - <<'PY'
p='crates/slicefs/src/fuse_callbacks.rs'; s=open(p).read()
a='        let (ino, fh, flags) = (ino.0, _fh.0, _flags.0);\n        let fs = Arc::clone(&self.fs);\n        self.run(0, move || {\n            fuse_trace!("[{}][FUSE] read: ENTRY'
assert a in s
s=s.replace(a,'        if std::env::var_os("XP_NULLREAD").is_some() { reply.data(&vec![0u8; size as usize]); return; }\n'+a,1)
open(p,'w').write(s)
p='crates/slicefs/src/filesystem.rs'; s=open(p).read()
b='        } else if self.fixed {\n            fuser::FopenFlags::FOPEN_KEEP_CACHE'
assert b in s
s=s.replace(b,'        } else if self.fixed || std::env::var_os("XP_KEEPCACHE").is_some() {\n            fuser::FopenFlags::FOPEN_KEEP_CACHE',1)
open(p,'w').write(s)
p='crates/storage-engine/src/pack.rs'; s=open(p).read()
helper='''
thread_local! { static XDC: std::cell::RefCell<Option<zstd::bulk::Decompressor<'static>>> = const { std::cell::RefCell::new(None) }; }
static XP_CTX: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
fn xp_decompress(data: &[u8], cap: usize) -> Option<Vec<u8>> {
    XDC.with(|d| { let mut d = d.borrow_mut(); if d.is_none() { *d = Some(zstd::bulk::Decompressor::new().ok()?); } d.as_mut()?.decompress(data, cap).ok() })
}
'''
c="        1 => zstd::bulk::decompress(stored, loc.raw as usize).ok()?,"
assert c in s
s=s.replace("pub fn compress(", helper+"pub fn compress(",1)
s=s.replace(c,"        1 => if *XP_CTX.get_or_init(|| std::env::var_os(\"XP_CTX\").is_some()) { xp_decompress(stored, loc.raw as usize)? } else { zstd::bulk::decompress(stored, loc.raw as usize).ok()? },",1)
open(p,'w').write(s)
PY
[ $? = 0 ] || { echo patch failed; exit 1; }
cargo build -q --release -p slicefs-cli 2>&1 | grep -E '^error' -A8 | head -30
[ /target/release/slicefs -nt crates/storage-engine/src/pack.rs ] || { echo build failed; exit 1; }
B=/target/release/slicefs; R=/work; M=/tmp/mnt
mkdir -p $R $M; rm -rf $R/*
head -c ${MIB}M /dev/urandom > $R/rand
(tar cf - /usr/lib /usr/share /usr/include 2>/dev/null; cat /usr/bin/* 2>/dev/null) | head -c ${MIB}M > $R/text
drop() { sync; echo 3 > /proc/sys/vm/drop_caches 2>/dev/null; }
now() { date +%s.%N; }
cpu() { awk '{print $14+$15}' /proc/$1/stat; }
rate() { awk -v a=$1 -v b=$2 -v m=$MIB 'BEGIN{printf "%.1f", m/(b-a)}'; }
CFGS=(base ctx keepcache nullread)
for round in $(seq $ROUNDS); do
  ORD=("${CFGS[@]:$((round % 4))}" "${CFGS[@]:0:$((round % 4))}")
  for corpus in rand text; do
    cp $R/$corpus $R/direct; drop
    line="ROW r=$round corpus=$corpus cfg=direct"
    for bs in 128k 1M; do drop; a=$(now); dd if=$R/direct of=/dev/null bs=$bs status=none; b=$(now); line="$line cold$bs=$(rate $a $b)"; done
    a=$(now); dd if=$R/direct of=/dev/null bs=1M status=none; b=$(now); line="$line warm1M=$(rate $a $b)"
    echo "$line"; rm -f $R/direct
    for cfg in "${ORD[@]}"; do
      E=(); case $cfg in ctx) E=(XP_CTX=1);; keepcache) E=(XP_KEEPCACHE=1 XP_CTX=1);; nullread) E=(XP_NULLREAD=1);; esac
      rm -rf $R/store; $B store create $R/store >/dev/null 2>&1
      env "${E[@]}" $B mount --store $R/store $M </dev/null >/tmp/m.log 2>&1 & P=$!
      for i in $(seq 60); do mountpoint -q $M && break; sleep 0.5; done
      mountpoint -q $M || { echo "mount failed $cfg"; tail -3 /tmp/m.log; continue; }
      dd if=$R/$corpus of=$M/f bs=1M conv=fsync status=none
      line="ROW r=$round corpus=$corpus cfg=$cfg"
      for bs in 128k 1M; do drop; c0=$(cpu $P); a=$(now); dd if=$M/f of=/dev/null bs=$bs status=none; b=$(now); c1=$(cpu $P)
        line="$line cold$bs=$(rate $a $b) cpu_cold$bs=$(awk -v c=$((c1-c0)) -v m=$MIB 'BEGIN{printf "%.1f", c*10/m}')"; done
      # warm: page cache not dropped, a new open
      c0=$(cpu $P); a=$(now); dd if=$M/f of=/dev/null bs=1M status=none; b=$(now); c1=$(cpu $P)
      line="$line warm1M=$(rate $a $b) cpu_warm=$(awk -v c=$((c1-c0)) -v m=$MIB 'BEGIN{printf "%.1f", c*10/m}')"
      [ $cfg = nullread ] || { cmp -s $M/f $R/$corpus || line="$line CONTENT_MISMATCH"; }
      line="$line hwm=$(awk '/^VmHWM/{print int($2/1024)}' /proc/$P/status)"
      echo "$line"
      timeout 60 $B unmount $M >/dev/null 2>&1 || fusermount -u $M
      for i in $(seq 60); do kill -0 $P 2>/dev/null || break; sleep 0.5; done
    done
  done
done
echo done
