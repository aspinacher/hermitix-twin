#!/usr/bin/env bash
# 双实例联调一键脚本（同机 host+client，验证「点回环条目」连接路径）。
#
# 背景：客户端侧「本机回环（同机测试）」条目仅在 HT_SHOW_LOOPBACK=1 时插入列表首位
# （devices_panel.rs），它是同机双实例测试的主路径，不依赖 mDNS/防火墙。
#
# 用法：bash scripts/dual_instance_e2e.sh
# 依赖：target/debug/hermitix-twin.exe（debug 才有 HT_DUMP_PIN 配对码落盘）

set -uo pipefail
cd "$(dirname "$0")/.."
ROOT=$(pwd)
DBG="$ROOT/target/debug"
OUT="$ROOT/.workbuddy/dual-e2e.log"
CLIENT_DIR="$ROOT/.localdata/ht_dual_test"
: > "$OUT"
say() { echo "$*" | tee -a "$OUT"; }

# ① 清场（旧实例会占 48010 且触发单实例退出）
taskkill //F //IM hermitix-twin.exe >/dev/null 2>&1
sleep 4
running=$(tasklist 2>/dev/null | grep -ci hermitix-twin || true)
say "[1] 清场后实例数: ${running:-0}"

# ② 主机：默认 Dual 启动即自动开共享；HT_DUMP_PIN 落盘配对码
rm -f "$DBG/pin.txt"
HT_DUMP_PIN=1 "$DBG/hermitix-twin.exe" &
HOST_PID=$!
PIN=""
for _ in $(seq 1 40); do
    if [ -f "$DBG/pin.txt" ]; then PIN=$(tr -d '\r\n ' < "$DBG/pin.txt"); break; fi
    sleep 0.5
done
[ -n "$PIN" ] || { say "[2] FATAL: 未拿到配对码（主机未开共享？）"; exit 1; }
say "[2] 主机 pid=$HOST_PID 配对码=$PIN"

# ③ 客户端：独立数据目录 + 关单实例 + 显示回环条目
mkdir -p "$CLIENT_DIR"
node -e "const fs=require('fs');const p=process.argv[1];const c=JSON.parse(fs.readFileSync(p,'utf8'));c.single_instance=false;c.device_name='hermitix-client-test';fs.writeFileSync(p+'.tmp',JSON.stringify(c,null,2));fs.renameSync(p+'.tmp',p);" "$DBG/config.json" "$CLIENT_DIR/config.json" 2>/dev/null || cp "$DBG/config.json" "$CLIENT_DIR/config.json"
HT_SHOW_LOOPBACK=1 HERMITIX_DATA_DIR="$CLIENT_DIR" "$DBG/hermitix-twin.exe" &
CLIENT_PID=$!
sleep 14
say "[3] 客户端 pid=$CLIENT_PID（HT_SHOW_LOOPBACK=1，数据目录 $CLIENT_DIR）"

# ④ 报告：剩余步骤需 GUI 操作（系统锁屏或 pwsh 前台占用时按键送不到应用）。
#    已验证可用：AttachThreadInput 可把应用窗口置前台（见 .workbuddy/foreground-technique.md）。
say "[4] 请在客户端窗口完成：选设备下拉 → 本机回环（同机测试）→ 输配对码 $PIN → 连接"
say "[4] 配对码 60 秒轮换；超时请重跑本脚本"
say ""
say "[done] 双实例已就绪；客户端 pid=$CLIENT_PID 主机 pid=$HOST_PID"

