#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../crates/murmur-core"
cargo test --release --frozen --test scale --no-run --message-format=json |
python3 -c '
import json, os, sys
binary, = [v["executable"] for v in map(json.loads,sys.stdin) if v.get("executable") and v["target"]["name"]=="scale"]
for rows in ["10000","50000"]:
    for images in ["0","1"]:
        pid = os.spawnve(os.P_NOWAIT, binary, [binary,"--ignored","--nocapture","--exact","history_scale"],
                         dict(os.environ,MURMUR_ROWS=rows,MURMUR_IMAGES=images))
        _,status,usage=os.wait4(pid,0)
        if status: sys.exit(1)
        print("peak_rss_mib=%.1f" % (usage.ru_maxrss/(1048576 if sys.platform=="darwin" else 1024)),flush=True)
'
