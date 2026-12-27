#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
python3 benchmarks/run_benchmarks_v3.py
python3 benchmarks/agent_bench/run_agent_bench_v3.py
