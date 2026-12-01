#!/usr/bin/env bash
# 跑 GUI 相关测试：
#   - playback_probe：无头，任何环境都能跑（需要 ffmpeg）
#   - gui_smoke：真实窗口 + 截图，需要 Wayland（niri + grim + wtype）
#
# 用法：
#   scripts/gui-smoke.sh           # 无头 + 有桌面就跑
#   scripts/gui-smoke.sh --headless  # 只跑无头部分
set -euo pipefail

cd "$(dirname "$0")/.."

headless=0
for arg in "$@"; do
  case "$arg" in
    --headless) headless=1 ;;
    -h|--help)
      sed -n '2,9p' "$0"
      exit 0
      ;;
    *)
      echo "未知参数：$arg" >&2
      exit 2
      ;;
  esac
done

echo "==> 无头播放链路（libmpv → PPM）"
cargo test -p dy-live-gui --test playback_probe -- --nocapture

if (( headless )); then
  exit 0
fi

if [[ -z "${WAYLAND_DISPLAY:-}" ]] || ! command -v niri >/dev/null \
  || ! command -v grim >/dev/null || ! command -v wtype >/dev/null; then
  echo "==> 跳过 GUI 冒烟测试：没有可用的 Wayland 桌面（niri/grim/wtype）"
  exit 0
fi

echo "==> 真实窗口冒烟（自动串行）"
cargo test -p dy-live-gui --test gui_smoke -- --nocapture --test-threads=1
