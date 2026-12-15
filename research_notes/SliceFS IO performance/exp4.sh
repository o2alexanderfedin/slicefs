#!/bin/bash
# exp3.sh: no new/dup vs block-size confound. Switches XP_NOZ, XP_NOMALLOPT, XP_CTX (thread-local zstd contexts).
set -u
ROUNDS=${ROUNDS:-3}; MIB=256
rm -rf /tmp/s && cp -r /src /tmp/s && cd /tmp/s
python3 - <<'PY'
p='crates/storage-engine/src/pack.rs'; s=open(p).read()
helper='''
fn xp(name: &'static str, c: &'static std::sync::OnceLock<bool>) -> bool { *c.get_or_init(|| std::env::var_os(name).is_some()) }
static XP_NOZ: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static XP_CTX: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
thread_local! {
    static XCC: std::cell::RefCell<Option<(i32, zstd::bulk::Compressor<'static>)>> = const { std::cell::RefCell::new(None) };
    static XDC: std::cell::RefCell<Option<zstd::bulk::Decompressor<'static>>> = const { std::cell::RefCell::new(None) };
}
fn xp_compress(data: &[u8], level: i32) -> Option<Vec<u8>> {
    XCC.with(|c| {
        let mut c = c.borrow_mut();
        if c.as_ref().map(|(l, _)| *l) != Some(level) { *c = Some((level, zstd::bulk::Compressor::new(level).ok()?)); }
        c.as_mut()?.1.compress(data).ok()
    })
}
fn xp_decompress(data: &[u8], cap: usize) -> Option<Vec<u8>> {
    XDC.with(|d| {
        let mut d = d.borrow_mut();
        if d.is_none() { *d = Some(zstd::bulk::Decompressor::new().ok()?); }
        d.as_mut()?.decompress(data, cap).ok()
    })
}
'''
a="pub fn compress(data: &[u8], level: i32) -> Option<Vec<u8>> {\n"
assert a in s
s=s.replace(a, helper+a+"    if xp(\"XP_NOZ\", &XP_NOZ) { return None; }\n",1)
b="        let z = zstd::bulk::compress(data, level).ok()?;"
assert b in s
s=s.replace(b,"        let z = if xp(\"XP_CTX\", &XP_CTX) { xp_compress(data, level)? } else { zstd::bulk::compress(data, level).ok()? };",1)
c="        1 => zstd::bulk::decompress(stored, loc.raw as usize).ok()?,"
assert c in s
s=s.replace(c,"        1 => if xp(\"XP_CTX\", &XP_CTX) { xp_decompress(stored, loc.raw as usize)? } else { zstd::bulk::decompress(stored, loc.raw as usize).ok()? },",1)
open(p,'w').write(s)
p='crates/slicefs/src/fuse_callbacks.rs'; s=open(p).read()
w='        reply: ReplyWrite,\n    ) {\n        let w = WriteReq {'
assert w in s
s=s.replace(w,'        reply: ReplyWrite,\n    ) {\n        if std::env::var_os("XP_NULLWRITE").is_some() { reply.written(data.len() as u32); return; }\n        let w = WriteReq {',1)
open(p,'w').write(s)
p='crates/slicefs/src/alloc_tune.rs'; s=open(p).read()
d="        // SAFETY: mallopt takes two integers; glibc owns the state.\n"
assert d in s
s=s.replace(d,"        if std::env::var_os(\"XP_NOMALLOPT\").is_some() { return None; }\n"+d,1)
open(p,'w').write(s)
PY
[ $? = 0 ] || { echo patch failed; exit 1; }
cargo build -q --release -p slicefs-cli 2>&1 | grep -E '^error' -A8 | head -40
[ -x /target/release/slicefs ] && [ /target/release/slicefs -nt crates/storage-engine/src/pack.rs ] || { echo build failed; exit 1; }
B=/target/release/slicefs; R=/work; M=/tmp/mnt
mkdir -p $R $M; rm -rf $R/*
head -c ${MIB}M /dev/urandom > $R/randA; head -c ${MIB}M /dev/urandom > $R/randB
(tar cf - /usr/lib /usr/share /usr/include 2>/dev/null; cat /usr/bin/* 2>/dev/null) | head -c $((2*MIB))M > $R/textall
head -c ${MIB}M $R/textall > $R/textA; tail -c ${MIB}M $R/textall > $R/textB; rm $R/textall
drop() { sync; echo 3 > /proc/sys/vm/drop_caches 2>/dev/null; }
now() { date +%s.%N; }
cpu() { awk '{print $14+$15}' /proc/$1/stat; }
rate() { awk -v a=$1 -v b=$2 -v m=$MIB 'BEGIN{printf "%.1f", m/(b-a)}'; }
CFGS=(ctx ctx_z1 ctx_z1_nomallopt nullwrite)
for round in $(seq $ROUNDS); do
  ORD=("${CFGS[@]:$((round % ${#CFGS[@]}))}" "${CFGS[@]:0:$((round % ${#CFGS[@]}))}")
  for corpus in rand text; do
    line="ROW r=$round corpus=$corpus cfg=direct"
    for bs in 128k 1M; do
      src=$R/${corpus}A; [ $bs = 1M ] && src=$R/${corpus}B
      drop; a=$(now); dd if=$src of=$R/direct bs=$bs conv=fsync status=none; b=$(now); line="$line new$bs=$(rate $a $b)"; rm -f $R/direct
    done
    drop; dd if=$R/${corpus}A of=$R/direct bs=1M conv=fsync status=none; drop; a=$(now); dd if=$R/direct of=/dev/null bs=1M status=none; b=$(now); line="$line read1M=$(rate $a $b)"; rm -f $R/direct
    echo "$line"
    for cfg in "${ORD[@]}"; do
      E=(); A=()
      case $cfg in
        ctx) E=(XP_CTX=1);; ctx_z1) E=(XP_CTX=1); A=(--compression zstd:1);;
        ctx_z1_nomallopt) E=(XP_CTX=1 XP_NOMALLOPT=1); A=(--compression zstd:1);; nullwrite) E=(XP_NULLWRITE=1);;
      esac
      rm -rf $R/store; $B store create $R/store >/dev/null 2>&1
      env "${E[@]}" $B mount --store $R/store "${A[@]}" $M </dev/null >/tmp/m.log 2>&1 & P=$!
      for i in $(seq 60); do mountpoint -q $M && break; sleep 0.5; done
      mountpoint -q $M || { echo "mount failed $cfg"; tail -3 /tmp/m.log; continue; }
      line="ROW r=$round corpus=$corpus cfg=$cfg"
      step() { # step <name> <src> <dst> <bs>
        drop; local c0 c1 a b; c0=$(cpu $P); a=$(now); dd if=$2 of=$3 bs=$4 conv=fsync status=none; b=$(now); c1=$(cpu $P)
        line="$line $1=$(rate $a $b) cpu_$1=$(awk -v c=$((c1-c0)) -v m=$MIB 'BEGIN{printf "%.1f", c*10/m}')"
      }
      step new128k $R/${corpus}A $M/a 128k
      step new1M $R/${corpus}B $M/b 1M
      [ $cfg = nullwrite ] || step dup128k $R/${corpus}B $M/c 128k
      [ $cfg = nullwrite ] || step dup1M $R/${corpus}A $M/d 1M
      [ $cfg = nullwrite ] || { drop; c0=$(cpu $P); a=$(now); dd if=$M/a of=/dev/null bs=1M status=none; b=$(now); c1=$(cpu $P)
      line="$line read1M=$(rate $a $b) cpu_read1M=$(awk -v c=$((c1-c0)) -v m=$MIB 'BEGIN{printf "%.1f", c*10/m}')"
      cmp -s $M/a $R/${corpus}A || line="$line CONTENT_MISMATCH"; }
      line="$line hwm=$(awk '/^VmHWM/{print int($2/1024)}' /proc/$P/status)"
      echo "$line"
      timeout 60 $B unmount $M >/dev/null 2>&1 || fusermount -u $M
      for i in $(seq 60); do kill -0 $P 2>/dev/null || break; sleep 0.5; done
    done
  done
done
echo done
