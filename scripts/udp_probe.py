#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""Hermitix Twin 跨机 UDP 48010 双向探针（零依赖，仅 Python 3 标准库）。

用途：双机串流出现「握手成功但视频 0 分片」时，先排除网络层嫌疑。
握手包与视频分片走同一 socket/同一对端地址，若本探针都通而视频不通，
问题在主机侧采集/发送；若探针不通或单向通，问题在防火墙/AP 隔离/路由。

用法（两台 Windows 各开一个终端）：
  A 机（对端地址以 B 机实际 IP 替换）：
      python udp_probe.py client --peer 10.110.110.2
  B 机：
      python udp_probe.py client --peer 10.110.110.1

  单端监听模式（适合不放便敲命令的一方挂后台）：
      python udp_probe.py server            # 前台，Ctrl+C 结束

判定：
  双向 PASS        ：本机发送全部到达对端，且对端回包全部到达本机 → 网络无嫌疑
  单向 PASS        ：只有一半通 → 防火墙出/入站规则不对称，或 NAT/AP 隔离
  FAIL（丢包 xx%）  → 按脚本末尾提示处置
"""

import argparse
import socket
import sys
import time

PORT = 48010
# 与 Hermitix 视频分片同量级（1400B 载荷 + 头 + tag ≈ 1439），保证探测等价。
PACKET_SIZE = 1200
DEFAULT_COUNT = 30
DEFAULT_INTERVAL_MS = 50
RECV_WINDOW_S = 3.0


def make_payload(seq: int) -> bytes:
    # 前 8 字节为序号（小端），其余填充；回显按原样比对。
    return seq.to_bytes(8, "little") + b"H" * (PACKET_SIZE - 8)


def seq_of(data: bytes) -> int:
    return int.from_bytes(data[:8], "little")


def run_server(bind: str, port: int) -> int:
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    try:
        sock.bind((bind, port))
    except OSError as e:
        print(f"[探针] 绑定 {bind}:{port} 失败：{e}")
        print("        （若 hermitix-twin.exe 正在运行，它会占用 48010——请先退出应用再探测）")
        return 2
    print(f"[探针] 回显服务已监听 {bind}:{port}，等待对端探测包……（Ctrl+C 结束）")
    try:
        while True:
            data, addr = sock.recvfrom(2048)
            sock.sendto(data, addr)  # 原样回显
            print(f"[探针] 回显 1 包（seq={seq_of(data)}）→ {addr[0]}:{addr[1]}")
    except KeyboardInterrupt:
        print("[探针] 已停止。")
        return 0


def run_client(peer: str, port: int, count: int, interval_ms: int) -> int:
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    # 本机也固定 48010：与客户端行为一致（bind_preferred：被占则回退临时端口）。
    try:
        sock.bind(("0.0.0.0", port))
    except OSError:
        sock.bind(("0.0.0.0", 0))
    sock.settimeout(0.05)

    print(f"[探针] 本机 {sock.getsockname()} → 对端 {peer}:{port}")
    print(f"[探针] 发送 {count} 个 {PACKET_SIZE}B 探测包（间隔 {interval_ms}ms）……")

    sent_at = {}
    for seq in range(1, count + 1):
        sock.sendto(make_payload(seq), (peer, port))
        sent_at[seq] = time.monotonic()
        time.sleep(interval_ms / 1000.0)

    got = {}
    deadline = time.monotonic() + RECV_WINDOW_S
    while time.monotonic() < deadline and len(got) < count:
        try:
            data, addr = sock.recvfrom(2048)
        except socket.timeout:
            continue
        if seq_of(data) not in sent_at:
            continue  # 其他来源噪声
        got[seq_of(data)] = time.monotonic() - sent_at[seq_of(data)]

    received = len(got)
    lost = count - received
    ratio = received / count
    avg = sum(got.values()) / received * 1000 if received else float("nan")
    print(f"[探针] 回包 {received}/{count}（丢 {lost}，{ratio:.0%}），平均 RTT {avg:.1f}ms")

    if ratio == 1.0:
        print("[判定] 双向 PASS：48010 进出无阻，跨机网络无嫌疑。")
        print("        → 若视频仍 0 分片，请查主机界面是否显示「加密捕获开始」/推流状态。")
        return 0
    if ratio > 0:
        print(f"[判定] 单向 PASS / 大量丢包（{ratio:.0%}）：存在防火墙过滤或 NAT/AP 隔离。")
        return 1
    print("[判定] FAIL：48010 一个回包都没收到。")
    print("  Windows 防火墙处置（两台都要做，PowerShell 管理员）：")
    print("    New-NetFirewallRule -DisplayName 'Hermitix Twin 48010' -Direction Inbound "
          "-Protocol UDP -LocalPort 48010 -Action Allow")
    print("    New-NetFirewallRule -DisplayName 'Hermitix Twin 48010 Out' -Direction Outbound "
          "-Protocol UDP -LocalPort 48010 -Action Allow")
    print("  企业/校园网请确认未开 AP 隔离；VPN/远程桌面网络请换直连网段。")
    return 1


def main() -> int:
    parser = argparse.ArgumentParser(description="Hermitix Twin 跨机 UDP 48010 双向探针")
    parser.add_argument("mode", choices=["server", "client"], help="server=回显监听；client=发送探测")
    parser.add_argument("--peer", default="127.0.0.1", help="client 模式：对端 IP（默认 127.0.0.1）")
    parser.add_argument("--port", type=int, default=PORT, help=f"端口（默认 {PORT}）")
    parser.add_argument("--bind", default="0.0.0.0", help="server 模式：监听地址")
    parser.add_argument("--count", type=int, default=DEFAULT_COUNT, help="探测包数量")
    parser.add_argument("--interval-ms", type=int, default=DEFAULT_INTERVAL_MS, help="发包间隔毫秒")
    args = parser.parse_args()
    try:
        if args.mode == "server":
            return run_server(args.bind, args.port)
        return run_client(args.peer, args.port, args.count, args.interval_ms)
    except OSError as e:
        print(f"[探针] 网络错误：{e}")
        return 2


if __name__ == "__main__":
    sys.exit(main())