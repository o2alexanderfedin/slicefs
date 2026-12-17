#!/bin/bash
# Shared helper of the Docker test scripts: the seed flow of a new store in one call.
# Source it from the folder of the script ("$(dirname "$0")/seed-flow.sh", /dk in
# Docker); it defines only the function seed_flow.
#
# seed_flow BIN STORE SRC NAME BRANCH [STORE-CREATE-OPTION...]
#   1. BIN store create STORE [STORE-CREATE-OPTION...]   (the store settings go here)
#   2. BIN seed STORE SRC --name NAME                     (makes the tag NAME)
#   3. BIN root clone STORE NAME --name BRANCH            (makes the branch BRANCH;
#      skipped when BRANCH is -)
# A seed never makes a branch: only `root create` and `root clone` make one. A
# script that mounts the branch of the host with no --branch exports
# SLICEFS_BRANCH=BRANCH, so the mount and the other commands use that branch.
# BIN can be a shell function (for example one that adds global options).
# The function stops at the first failed command and returns its status. It
# prints the output of the commands; the caller redirects it.
seed_flow() {
  local bin=$1 store=$2 src=$3 name=$4 branch=$5
  shift 5
  "$bin" store create "$store" "$@" || return
  "$bin" seed "$store" "$src" --name "$name" || return
  [ "$branch" = - ] || "$bin" root clone "$store" "$name" --name "$branch"
}
