#!/usr/bin/env bash
# 一键跑原型全部测试（传输闭环 + 配置往返）。
set -e
cd "$(dirname "$0")/.."
cargo test --workspace --locked 2>&1 | tail -40
