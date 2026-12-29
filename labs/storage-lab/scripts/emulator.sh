#!/usr/bin/env bash
# S3 emulator lane (LAB-06). The servers run in Docker, on 127.0.0.1 only, with
# throwaway credentials. Both images have amd64 and arm64 builds.
#
#   emulator.sh start <server>   start a server and print its settings
#   emulator.sh stop  <server>   stop it and delete its data
#   emulator.sh smoke [server]   short check of each client call
#   emulator.sh race  [server]   the create-if-absent race (long)
#
# <server> is versitygw (main) or rustfs (second). smoke and race without a
# server run on both, one after the other. They stop and delete each server at
# the end, also after a failure. They do not use a server that already runs.
set -euo pipefail

lab="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
access=lab-access-key
secret=lab-secret-key

# VersityGW 1.11.0 and RustFS 1.0.7, by the digest of the multi-platform index.
versitygw_image=versity/versitygw@sha256:8319a530d08d537426e2f855bae5280709795dc73a3f0c347973ef915d6343c5
rustfs_image=rustfs/rustfs@sha256:69bd3c4d8d79b74723bfd68c9fbd9085155d4d4b44a5a136d87502f3075cc68c

usage() {
    sed -n '2,12p' "${BASH_SOURCE[0]}" >&2
    exit 2
}

select_server() {
    case "$1" in
        versitygw) port=17070 ;;
        rustfs) port=19000 ;;
        *) usage ;;
    esac
    name="slicefs-lab-$1"
    export S3_LANE_ENDPOINT="http://127.0.0.1:$port"
    export S3_LANE_ACCESS_KEY="$access" S3_LANE_SECRET_KEY="$secret"
}

create() {
    case "$1" in
        versitygw)
            docker create --name "$name" -p "127.0.0.1:$port:7070" -v /data \
                -e ROOT_ACCESS_KEY="$access" -e ROOT_SECRET_KEY="$secret" \
                "$versitygw_image" --port :7070 posix /data
            ;;
        rustfs)
            docker create --name "$name" -p "127.0.0.1:$port:9000" -v /data \
                -e RUSTFS_ACCESS_KEY="$access" -e RUSTFS_SECRET_KEY="$secret" \
                -e RUSTFS_CONSOLE_ENABLE=false \
                "$rustfs_image" /data
            ;;
    esac
}

# Waits for an HTTP reply of any status, about 30 seconds at most.
wait_ready() {
    local i
    for ((i = 0; i < 60; i++)); do
        if curl -s -o /dev/null --noproxy '*' --max-time 2 "$S3_LANE_ENDPOINT/"; then
            return 0
        fi
        sleep 0.5
    done
    echo "$name does not answer on $S3_LANE_ENDPOINT. Its log:" >&2
    docker logs --tail 30 "$name" >&2
    return 1
}

# If `create` fails, the name is taken: that container is not ours, so it stays.
# After `create` the container is ours, so every failure removes it.
start() {
    create "$1" >/dev/null
    trap stop EXIT
    trap 'exit 130' INT TERM HUP
    docker start "$name" >/dev/null
    wait_ready
}

# Removes one container by its exact name, with its data volume.
stop() {
    docker rm -f -v "$name" >/dev/null
}

# Runs one live S3 test on one server. The caller gives it a subshell, so each
# server has its own EXIT trap.
run_test() {
    select_server "$1"
    cd "$lab"
    # Build first, so no server waits for the compiler.
    cargo test --locked -p s3-lane --features live-s3-tests --test emulator --no-run
    start "$1"
    cargo test --locked -p s3-lane --features live-s3-tests --test emulator -- --exact --nocapture "$2"
}

[ $# -ge 1 ] && [ $# -le 2 ] || usage
command=$1

case "$command" in
    start)
        [ $# -eq 2 ] || usage
        select_server "$2"
        start "$2"
        trap - EXIT
        echo "export S3_LANE_ENDPOINT=$S3_LANE_ENDPOINT"
        echo "export S3_LANE_ACCESS_KEY=$access S3_LANE_SECRET_KEY=$secret"
        ;;
    stop)
        [ $# -eq 2 ] || usage
        select_server "$2"
        stop
        ;;
    smoke | race)
        test=smoke
        [ "$command" = smoke ] || test=create_race
        servers=${2:-versitygw rustfs}
        # A wrong name must end here, not count as a failed server.
        for server in $servers; do select_server "$server"; done
        failed=0
        for server in $servers; do
            # Not in an `if`: that would switch off `set -e` in the subshell.
            set +e
            (
                set -e
                run_test "$server" "$test"
            )
            status=$?
            set -e
            if [ "$status" -eq 0 ]; then
                echo "$command $server: PASS"
            else
                echo "$command $server: FAIL ($status)"
                failed=1
                [ "$status" -ne 130 ] || exit 130
            fi
        done
        exit "$failed"
        ;;
    *) usage ;;
esac
