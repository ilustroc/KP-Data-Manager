#!/usr/bin/env bash
set -euo pipefail

export PATH="/usr/local/cargo/bin:${PATH}"
apt-get update -qq
apt-get install -y -qq python3 python3-pymysql >/dev/null

cd /workspace/etl-rust
cargo build --release --locked --target-dir /tmp/linux-target
/tmp/linux-target/release/kpdm-etl version

RUST_BIN=/tmp/linux-target/release/kpdm-etl \
BENCH_MYSQL_HOST="${BENCH_MYSQL_HOST:-kpdm-bench-mysql8}" \
python3 /workspace/etl-rust/scripts/benchmark_linux_vps.py
