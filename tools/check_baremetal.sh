#!/bin/sh
# Copyright (c) 2026 Andrew Christison. MIT licence, see LICENSE.
# Cross-compile the no_std language core for baremetal ARM targets.
# Requires the target stdlibs: rustup target add thumbv7em-none-eabihf aarch64-unknown-none
set -eu
cargo check --lib --no-default-features --target thumbv7em-none-eabihf
cargo check --lib --no-default-features --target aarch64-unknown-none
