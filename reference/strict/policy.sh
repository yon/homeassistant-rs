#!/usr/bin/env bash
set -euo pipefail

base=${1:?expected base SHA}
head=${2:?expected head SHA}
[[ $base =~ ^[0-9a-f]{40}$ && $head =~ ^[0-9a-f]{40}$ ]] || exit 2

# Compare complete subtree entries, including type and mode. A missing path
# changes the listing; failure to read a tree must stop the check.
implementation=(
  crates/ha-core/src crates/ha-core/Cargo.toml Cargo.toml
  crates/ha-{automation,event-bus,script,service-registry,state-store,template}/{src,Cargo.toml}
)
checker=(reference .github/workflows crates/ha-core/examples Makefile)
base_code=$(git ls-tree "$base" -- "${implementation[@]}")
head_code=$(git ls-tree "$head" -- "${implementation[@]}")
base_checker=$(git ls-tree "$base" -- "${checker[@]}")
head_checker=$(git ls-tree "$head" -- "${checker[@]}")

if [[ $base_code != "$head_code" && $base_checker != "$head_checker" ]]; then
  echo 'Change the Rust implementation and its checks in separate pull requests.' >&2
  exit 1
fi
