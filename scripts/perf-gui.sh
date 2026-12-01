#!/usr/bin/env bash
# 在真实窗口里播放一段 1080x1920@60 的本地视频，测 release 二进制的 CPU / 内存。
#
# 用法：
#   scripts/perf-gui.sh              # 默认 10 秒采样
#   SECS=30 scripts/perf-gui.sh      # 采样 30 秒
#   BIN=target/debug/dy-live-gui scripts/perf-gui.sh
#
# 前置：cargo build --release -p dy-live-gui（或自己指定 BIN）
set -euo pipefail

cd "$(dirname "$0")/.."

BIN=${BIN:-target/release/dy-live-gui}
SECS=${SECS:-10}
VIDEO=${VIDEO:-/tmp/dy-live-perf-1080p60.mp4}

if [[ ! -x "$BIN" ]]; then
  echo "找不到 $BIN，先跑：cargo build --release -p dy-live-gui" >&2
  exit 2
fi
if ! command -v ffmpeg >/dev/null; then
  echo "需要 ffmpeg 生成测试视频" >&2
  exit 2
fi

if [[ ! -f "$VIDEO" ]]; then
  echo "==> 生成 1080x1920@60 测试视频（30s）"
  ffmpeg -hide_banner -loglevel error -y \
    -f lavfi -i testsrc2=size=1080x1920:rate=60 \
    -t 30 -pix_fmt yuv420p -c:v libx264 -preset veryfast "$VIDEO"
fi

echo "==> 启动 $BIN（autoplay 1080p60）"
DY_LIVE_AUTOPLAY="$VIDEO" "$BIN" >/tmp/dy-live-perf.log 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT

# 等窗口出现并进入稳定解码。
sleep 5
if ! kill -0 "$pid" 2>/dev/null; then
  echo "GUI 已退出，日志：" >&2
  cat /tmp/dy-live-perf.log >&2
  exit 1
fi

hz=$(getconf CLK_TCK)
t1=$(awk '{print $14+$15}' "/proc/$pid/stat")
rss1=$(awk '/VmRSS/ {print $2}' "/proc/$pid/status" | head -1)
sleep "$SECS"
t2=$(awk '{print $14+$15}' "/proc/$pid/stat")
rss2=$(awk '/VmRSS/ {print $2}' "/proc/$pid/status" | head -1)

cpu=$(( (t2 - t1) * 100 / (hz * SECS) ))
rss=$(( (rss2 - rss1) / 1024 ))
threads=$(ls "/proc/$pid/task" | wc -l)

echo
echo "播放 1080x1920@60（${SECS}s 采样）"
echo "  CPU   : ${cpu}%（单核百分比）"
echo "  内存  : ${rss2} KiB（采样期间 ${rss} MiB）"
echo "  线程  : ${threads}"
echo "  日志  : /tmp/dy-live-perf.log"
