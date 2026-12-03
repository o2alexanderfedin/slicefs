#!/bin/bash
# The host state before or after one baseline run (Phase 37, BASE-01).
# usage: hoststate.sh [DIR]      DIR: the directory whose free disk space to report
# Runs on the macOS host (bash 3.2, BSD tools). It prints one key=value per line:
#   host_load1=     the 1 minute load of the host
#   vm_load1=       the 1 minute load of the Docker VM
#   foreign=        the number of containers that run before the probe starts
#   foreign_names=  their names, with commas between them
#   top=            the 5 host processes with the highest CPU use, as pcpu:name
#   disk_free_kib=  free KiB of the file system of DIR
# The probe container is named slicefs-baseline-probe. A stale one is removed by name.
set -u
DIR=${1:-.}
IMG=slicefs-fusetest

# Read the containers first: the probe container must not count as foreign.
list=$(docker ps --format '{{.Names}}' 2>/dev/null </dev/null || true)
foreign=$(printf '%s\n' "$list" | grep -c . || true)
names=$(printf '%s\n' "$list" | grep . | tr '\n' ',' | sed 's/,$//' || true)

docker rm -f slicefs-baseline-probe >/dev/null 2>&1 </dev/null || true
vm=$(docker run --rm --name slicefs-baseline-probe "$IMG" cat /proc/loadavg 2>/dev/null </dev/null | awk '{print $1}')
[ -n "$vm" ] || vm=-1

host=$(sysctl -n vm.loadavg 2>/dev/null | tr -d '{}' | awk '{print $1}')
[ -n "$host" ] || host=-1

# ucomm is the command name; a name can hold spaces, so they become underscores.
top=$(ps -Ao pcpu,ucomm -r 2>/dev/null </dev/null | awk 'NR>1 && NR<=6 {
  p=$1; $1=""; sub(/^ +/, ""); gsub(/ /, "_"); n=split($0, a, "/"); printf "%s%s:%s", (NR>2?",":""), p, a[n] }')

free=$(df -k "$DIR" 2>/dev/null | awk 'NR==2{print $4}')
[ -n "$free" ] || free=-1

echo "host_load1=$host"
echo "vm_load1=$vm"
echo "foreign=$foreign"
echo "foreign_names=$names"
echo "top=$top"
echo "disk_free_kib=$free"
