//! 开发期握手 Host（M3-T01 联调用）：只跑 X25519 + PIN 握手回环，不起媒体流。
//!
//! 用途：
//!   - 配合 scripts/cabi_probe（C ABI 自检）验证 `connect` 成功路径与
//!     Session 方法指针（session_id_hex/peer_addr/epoch）；
//!   - 供 Android/iOS/鸿蒙原生壳联调：真机连本机 Host 做首次连通性验证。
//!
//! 用法：
//!   cargo run -p hermitix-bindings --example handshake_host -- [端口] [PIN]
//! 例：
//!   cargo run -p hermitix-bindings --example handshake_host -- 48110 135790
//!   ./cabi_probe --host 127.0.0.1:48110   # PIN 传 135790
//!
//! 生产 Host（含捕获/编码/流送）属桌面壳（hermitix-host UI），不在此例范围。

use hermitix_session::HandshakeResponder;
use std::net::UdpSocket;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port: u16 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(48110);
    let pin = std::env::args().nth(2).unwrap_or_default();

    let responder = HandshakeResponder::with_pin(&pin)?;
    let socket = UdpSocket::bind(("0.0.0.0", port))?;
    println!("handshake_host: 监听 0.0.0.0:{port}，PIN={pin:?}（Ctrl-C 退出）");

    loop {
        match responder.accept(&socket) {
            Ok((ctx, peer, client_name)) => {
                println!(
                    "已接受会话：peer={peer} client={client_name} session_id={} epoch={}",
                    hex(&ctx.session_id),
                    ctx.epoch
                );
                // 仅握手回环：媒体/输入通道接线后此处转交流送循环。
            }
            Err(e) => {
                eprintln!("accept 失败（继续等待）：{e}");
            }
        }
    }
}
