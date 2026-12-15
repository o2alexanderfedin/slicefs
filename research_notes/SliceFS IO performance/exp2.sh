#!/bin/bash
# exp2.sh: env switches XP_NOZ, XP_NOMALLOPT, XP_NOVERIFY (OnceLock), matrix x 2 corpora x ROUNDS rotated rounds.
set -u
ROUNDS=${ROUNDS:-5}; MIB=256
rm -rf /tmp/s && cp -r /src /tmp/s && cd /tmp/s
python3 - <<'PY'
p='crates/storage-engine/src/pack.rs'; s=open(p).read()
helper='''
fn xp(name: &'static str, c: &'static std::sync::OnceLock<bool>) -> bool { *c.get_or_init(|| std::env::var_os(name).is_some()) }
static XP_NOZ: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static XP_NOVERIFY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
'''
s=s.replace("pub fn compress(data: &[u8], level: i32) -> Option<Vec<u8>> {\n", helper+"pub fn compress(data: &[u8], level: i32) -> Option<Vec<u8>> {\n    if xp(\"XP_NOZ\", &XP_NOZ) { return None; }\n",1)
s=s.replace("    (data.len() == loc.raw as usize && hasher.id(&data) == *id).then_some(data)","    (data.len() == loc.raw as usize && (xp(\"XP_NOVERIFY\", &XP_NOVERIFY) || hasher.id(&data) == *id)).then_some(data)",1)
open(p,'w').write(s)
p='crates/slicefs/src/alloc_tune.rs'; s=open(p).read()
s=s.replace("        // SAFETY: mallopt takes two integers; glibc owns the state.\n","        if std::env::var_os(\"XP_NOMALLOPT\").is_some() { return None; }\n        // SAFETY: mallopt takes two integers; glibc owns the state.\n",1)
open(p,'w').write(s)
PY
[ "$(grep -c XP_ crates/storage-engine/src/pack.rs)" -ge 4 ] || { echo patch failed; exit 1; }
cargo build -q --release -p slicefs-cli 2>/dev/null || { echo build failed; exit 1; }
B=/target/release/slicefs; R=/work; M=/tmp/mnt
mkdir -p $R $M; rm -rf $R/*
head -c ${MIB}M /dev/urandom > $R/rand
(tar cf - /usr/lib /usr/share /usr/include 2>/dev/null; cat /usr/bin/* 2>/dev/null) | head -c ${MIB}M > $R/text
echo "text gzip ratio: $(head -c 32M $R/text | gzip -1 | wc -c) / 33554432"
drop() { sync; echo 3 > /proc/sys/vm/drop_caches 2>/dev/null; }
now() { date +%s.%N; }
cpu() { awk '{print $14+$15}' /proc/$1/stat; }   # ticks (100/s)
CFGS=(base noz nowal fof nomallopt noz_nowal all noverify)
for round in $(seq $ROUNDS); do
  # rotate the order by round
  ORD=("${CFGS[@]:$((round % ${#CFGS[@]}))}" "${CFGS[@]:0:$((round % ${#CFGS[@]}))}")
  for corpus in rand text; do
    drop; a=$(now); dd if=$R/$corpus of=$R/direct bs=1M conv=fsync status=none; b=$(now)
    drop; c=$(now); dd if=$R/direct of=/dev/null bs=1M status=none; d=$(now)
    awk -v r=$round -v k=$corpus -v a=$a -v b=$b -v c=$c -v d=$d -v m=$MIB 'BEGIN{printf "ROW r=%d corpus=%s cfg=direct w1M=%.1f r1M=%.1f\n", r,k,m/(b-a),m/(d-c)}'
    rm -f $R/direct
    for cfg in "${ORD[@]}"; do
      E=(); A=()
      case $cfg in
        noz) E=(XP_NOZ=1);; nowal) A=(--wal-strategy no-wal);; fof) A=(--wal-strategy flush-on-fsync);;
        nomallopt) E=(XP_NOMALLOPT=1);; noz_nowal) E=(XP_NOZ=1); A=(--wal-strategy no-wal);;
        all) E=(XP_NOZ=1 XP_NOMALLOPT=1); A=(--wal-strategy no-wal);; noverify) E=(XP_NOVERIFY=1);;
      esac
      rm -rf $R/store; $B store create $R/store >/dev/null 2>&1
      env "${E[@]}" $B mount --store $R/store "${A[@]}" $M </dev/null >/tmp/m.log 2>&1 & P=$!
      for i in $(seq 60); do mountpoint -q $M && break; sleep 0.5; done
      mountpoint -q $M || { echo "mount failed $cfg"; tail -3 /tmp/m.log; continue; }
      line="ROW r=$round corpus=$corpus cfg=$cfg"
      for bs in 128k 1M; do
        drop; c0=$(cpu $P); a=$(now); dd if=$R/$corpus of=$M/f$bs bs=$bs conv=fsync status=none; b=$(now); c1=$(cpu $P)
        line="$line $(awk -v a=$a -v b=$b -v m=$MIB -v c=$((c1-c0)) -v bs=$bs 'BEGIN{printf "w%s=%.1f cpu_ms_per_mib_w%s=%.1f", bs, m/(b-a), bs, c*10/m}')"
      done
      drop; c0=$(cpu $P); a=$(now); dd if=$M/f1M of=/dev/null bs=1M status=none; b=$(now); c1=$(cpu $P)
      line="$line $(awk -v a=$a -v b=$b -v m=$MIB -v c=$((c1-c0)) 'BEGIN{printf "r1M=%.1f cpu_ms_per_mib_r=%.1f", m/(b-a), c*10/m}')"
      line="$line hwm=$(awk '/^VmHWM/{print int($2/1024)}' /proc/$P/status) store_mib=$(du -sm $R/store | cut -f1)"
      echo "$line"
      timeout 60 $B unmount $M >/dev/null 2>&1 || fusermount -u $M
      for i in $(seq 60); do kill -0 $P 2>/dev/null || break; sleep 0.5; done
    done
  done
done
echo done
