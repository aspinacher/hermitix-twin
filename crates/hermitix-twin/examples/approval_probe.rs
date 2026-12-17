//! approval_probe（B1 阶段2b 截图辅助，调试用）：模拟陌生设备连接本机批准模式主机。
//!
//! 用法：`cargo run -p hermitix-twin --example approval_probe -- [起始端口...]`
//! 对每个端口试握手（临时身份 + 空 PIN + TRUST_REQ，twin 客户端同款）：
//! - 批准主机（空 PIN + approval_mode）→ 进 HOLD → 打印 HOLD_ENTERED 并阻塞等裁决；
//! - 其他端口（PIN 主机/未监听）→ 快速失败，试下一个。
//!
//! 截图脚本以 HOLD_ENTERED 为「已进待批准清单」信号（随后审批卡由 1s tick 物化）。
//! 不触碰用户实例：调用方负责只传确认属于本测实例的端口段。

use hermitix_session::{DeviceIdentity, HandshakeInitiator, TrustStore};
use std::net::UdpSocket;
use std::sync::Arc;

fn main() {
    let mut ports: Vec<u16> = std::env::args()
        .skip(1)
        .filter_map(|a| a.parse().ok())
        .collect();
    if ports.is_empty() {
        ports = vec![48010, 48011, 48012];
    }
    for port in ports {
        let sock = match UdpSocket::bind("127.0.0.1:0") {
            Ok(s) => s,
            Err(e) => {
                eprintln!("PORT {port}: bind 失败 {e}");
                continue;
            }
        };
        let ident = DeviceIdentity::ephemeral();
        let fp = TrustStore::fingerprint(&ident.public_bytes());
        let initiator = HandshakeInitiator::with_identity(ident, "").map(|i| {
            i.with_trust_fast(true).with_hold_hook(Arc::new(move |_| {
                println!("HOLD_ENTERED port={port} fp={fp}");
            }))
        });
        let initiator = match initiator {
            Ok(i) => i,
            Err(e) => {
                eprintln!("PORT {port}: 发起方初始化失败 {e}");
                continue;
            }
        };
        eprintln!("TRY port={port}");
        match initiator.handshake_full(&sock, &format!("127.0.0.1:{port}"), "截图探针机") {
            Ok(_) => {
                println!("ESTABLISHED port={port}");
                return;
            }
            Err(e) => eprintln!("FAIL port={port}: {e}"),
        }
    }
    println!("ALL_FAILED");
}
