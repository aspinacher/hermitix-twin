//! runtime 的测试（2/3，按规则 22 拆出）。

use crate::runtime::*;

#[test]
fn failure_message_carries_stable_error_code() {
    let (kind, msg) = classify_failure(&HermitixError::PinMismatch);
    assert_eq!(kind, FailKind::PinMismatch);
    assert!(msg.contains("0x1003"), "PIN 不一致必须带 0x1003：{msg}");
    assert!(msg.contains("PinMismatch"), "文案必须带变体名：{msg}");

    let (_, revoked) = classify_failure(&HermitixError::TrustRevoked("互信已撤销".into()));
    assert!(
        revoked.contains("0x9002"),
        "撤销必须带 SEC 域码 0x9002：{revoked}"
    );

    let (_, timeout) = classify_failure(&HermitixError::Network("连接超时".into()));
    assert!(
        timeout.contains("0x800F"),
        "网络失败必须带 NET 域泛化码：{timeout}"
    );
}
#[test]
/// 守护：设置快照变更须被原子检出（逐字段比对的散漏不得漏检）。
/// 守护：设置快照变更须被原子检出（逐字段比对的散漏不得漏检）。
fn settings_snapshot_changes_are_detected_atomically() {
    let applied = VideoSettings::default();
    let shared = Arc::new(Mutex::new(applied.clone()));
    assert!(!settings_changed(&shared, &applied));
    *shared.lock().unwrap_or_else(|e| e.into_inner()) = VideoSettings {
        stream_width: 640,
        stream_height: 360,
        fps: 60,
        bitrate_kbps: 2000,
        ..applied.clone()
    };
    assert!(settings_changed(&shared, &applied));
}

/// 将测试期的数据根（TOFU 信任库 / 配置 / 日志）整体隔离到
/// `target/runtime-ui-test-home/<pid-ms>`，避免测试改写真实用户数据。
/// `current_exe()` 父目录（= 测试二进制的 build/<pkg>/<hash>/out 目录），
/// runtime 闭环测试的真实握手 trust() 会向该处写 trust.json——曾被人手
/// 复制传播成用户设备页「预置数据」。本守卫从根上截断这条路径。
///
/// TestHome 生命周期互斥锁：两条集成测试的隔离窗口不得交叠。
/// `HERMITIX_DATA_DIR` 等是进程级环境变量——A 测试 set 后 B 测试的
/// `TestHome::new` 立即覆盖，随后谁先 Drop 就整栈恢复成快照值，另一
/// 测试的隔离当场失效（客户端线程的 trust() 落到真实 out 目录，正是
/// 两个用例都是 TestHome::new 先于 use_free_test_port 调用，顺序一致，
// 隔离夹具（TestHome + 全进程唯一的 TEST_HOME_LOCK）统一在 tests_iso ——
// tests_b 与 tests_c 必须共用**同一把锁**：环境变量是进程级全局资源，
// 两把锁互不感知会让一个测试的 Drop 把另一个测试的隔离当场拔掉
#[cfg(windows)]
use super::tests_iso::TestHome;

#[cfg(windows)]
/// HT_TEST_PORT 是进程级环境变量：两条集成测试必须串行设置/使用，
/// 否则并行测试会互相覆盖端口（cargo test 默认多线程）。
static PORT_HOOK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(windows)]
/// 为集成测试分配空闲端口并写入 HT_TEST_PORT（生产构建不含此钩子，
/// 单端口 48010 约定不变）。返回（串行守卫, 端口）：守卫随测试结束释放；
/// 端口仅用于 DeviceInfo 展示一致性。取代旧「48010 被占即跳过」——
/// 本机跑 Sunshine 等占用 48010 时，两条 Runtime 闭环回归仍真实执行。
pub(super) fn use_free_test_port() -> (std::sync::MutexGuard<'static, ()>, u16) {
    let guard = PORT_HOOK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let port = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.local_addr())
        .map(|a| a.port())
        .expect("无法分配空闲测试端口");
    std::env::set_var("HT_TEST_PORT", port.to_string());
    (guard, port)
}

/// 生成一把随机长期身份私钥（32 字节原始 X25519 私钥，可写 identity.key）。
pub(super) fn generate_identity_bytes() -> [u8; 32] {
    hermitix_crypto::IdentityKeypair::generate()
        .expect("生成测试身份失败")
        .secret_bytes()
}

/// 读取隔离数据根当前的 identity.key（**还原后的私钥**）。
///
/// R-9 起落盘内容按平台保护（Windows = DPAPI 密文），不能直接读文件字节——
/// 走 `identity_store::local_secret` 还原。
pub(super) fn read_identity_bytes() -> [u8; 32] {
    hermitix_session::identity_store::local_secret()
        .expect("读取 identity.key 失败")
        .expect("identity.key 应存在")
}

/// 把指定私钥写进隔离数据根的 identity.key。
///
/// 二者天然共享一份 identity.key（同安装=同身份，这是生产正确语义），
/// 但单进程里会让两侧信任条目键相同、互相覆盖名字，`has_mutual_named`
/// 判据失效。生产环境两台机器天然持有不同身份；测试里显式分染：
/// 主机线程启动时加载一次身份（见 start_host），测试在主机就绪后
/// 换写客户端身份，两角色即可持有不同长期密钥。
pub(super) fn write_identity_bytes(key: &[u8; 32]) {
    // R-9：写入走 identity_store（按平台保护后落盘），与生产路径同一口径。
    hermitix_session::identity_store::store_secret(key).expect("写入测试身份失败");
}

/// 等信任库出现 count 条 Mutual 记录（两侧 accept/connect 各自异步落账，
/// 且共享同一 trust.json 的两次 save 有先后——先握手指纹条目到齐再断言，
/// 消除「先写者整文件覆盖后写者」的竞态窗口）。
pub(super) fn wait_for_mutual_entries(count: usize, timeout: Duration) -> usize {
    let deadline = Instant::now() + timeout;
    loop {
        let n = TrustStore::load()
            .entries()
            .into_iter()
            .filter(|(_, t)| t.is_mutual())
            .count();
        if n >= count {
            return n;
        }
        assert!(
            Instant::now() < deadline,
            "等待 {count} 条 Mutual 记录超时，当前 {n}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 等待并命中首个满足条件的阶段消息；等待期间产生的旧帧会被消费掉
/// （断线静默期后排空积压帧，避免把第一段会话的尾巴误判为第二段）。
pub(super) fn wait_for_phase(
    rx: &async_channel::Receiver<UiMessage>,
    label: &str,
    timeout: Duration,
    phases: &mut Vec<Phase>,
    hit: impl Fn(&Phase) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "{label} 超时；阶段序列：{phases:?}");
        match rx.try_recv() {
            Ok(UiMessage::Phase(p)) => {
                let matched = hit(&p);
                phases.push(p);
                if matched {
                    return true;
                }
            }
            Ok(UiMessage::Failed(kind, message)) => {
                panic!("{label} 运行失败：{kind:?} {message}；阶段序列：{phases:?}")
            }
            Ok(UiMessage::Status(message)) | Ok(UiMessage::Error(message)) => {
                phases.push(Phase::Connecting {
                    target: format!("(status) {message}"),
                });
            }
            // 其余消息（含第一段会话积压的 Frame）在静默期等待中被消费掉。
            Ok(_) => {}
            Err(async_channel::TryRecvError::Empty) => {
                std::thread::sleep(Duration::from_millis(20).min(remaining));
            }
            Err(e) => panic!("{label} 消息通道关闭：{e}；阶段序列：{phases:?}"),
        }
    }
}

pub(super) fn next_ui_frame(
    rx: &async_channel::Receiver<UiMessage>,
    label: &str,
    timeout: Duration,
    expected_size: Option<(u32, u32)>,
    phases: &mut Vec<Phase>,
) -> (u64, Vec<u8>, u32, u32) {
    let deadline = Instant::now() + timeout;
    let mut messages = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "{label} 超时；消息：{messages:?}");
        match rx.try_recv() {
            Ok(UiMessage::Frame(id, bytes, w, h)) => {
                assert!(w >= 2 && h >= 2, "{label} 尺寸异常：{w}x{h}");
                assert_eq!(bytes.len(), (w * h * 4) as usize, "{label} BGRA 长度错误");
                assert!(
                    bytes
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|px| px[..3] != [0, 0, 0]),
                    "{label} 收到全黑 RGB 帧"
                );
                if expected_size.is_none_or(|expected| expected == (w, h)) {
                    return (id, bytes, w, h);
                }
            }
            Ok(UiMessage::Failed(kind, message)) => {
                panic!("{label} 运行失败：{kind:?} {message}；消息：{messages:?}")
            }
            Ok(UiMessage::Status(message)) | Ok(UiMessage::Error(message)) => {
                messages.push(message);
            }
            Ok(UiMessage::Phase(p)) => phases.push(p),
            Ok(_) => {}
            Err(async_channel::TryRecvError::Empty) => {
                std::thread::sleep(Duration::from_millis(20).min(remaining));
            }
            Err(e) => panic!("{label} 消息通道关闭：{e}；消息：{messages:?}"),
        }
    }
}

/// 等主机侧 `UiMessage::Pin`：Pin 由捕获线程在 48010 绑定成功后发出，
/// 若端口被其他实例占用导致运行失败，同样快速失败。
pub(super) fn next_ui_pin(
    rx: &async_channel::Receiver<UiMessage>,
    label: &str,
    timeout: Duration,
    messages: &mut Vec<String>,
) -> String {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "{label} 超时；消息：{messages:?}");
        match rx.try_recv() {
            Ok(UiMessage::Pin(pin)) => {
                assert!(!pin.is_empty(), "{label} PIN 为空");
                return pin;
            }
            Ok(UiMessage::Failed(kind, message)) => {
                panic!("{label} 运行失败：{kind:?} {message}；消息：{messages:?}")
            }
            Ok(UiMessage::Status(message)) | Ok(UiMessage::Error(message)) => {
                messages.push(message);
            }
            Ok(_) => {}
            Err(async_channel::TryRecvError::Empty) => {
                std::thread::sleep(Duration::from_millis(20).min(remaining));
            }
            Err(e) => panic!("{label} 消息通道关闭：{e}；消息：{messages:?}"),
        }
    }
}

#[cfg(windows)]
#[test]
fn runtime_ui_messages_deliver_client_first_frame() {
    let _home = TestHome::new();
    let (_port_guard, test_port) = use_free_test_port();
    let (host_tx, host_rx) = async_channel::unbounded();
    let (client_tx, client_rx) = async_channel::unbounded();
    let mut host = Runtime::new();
    let device = DeviceInfo {
        id: "runtime-host".into(),
        name: "runtime-host".into(),
        addr: "127.0.0.1".into(),
        port: test_port,
        caps: String::new(),
        last_seen: 0,
    };
    // 故意选择不存在的 DXGI 适配器：远端首帧必须来自自动 CPU 回退，
    // 不能因用户选错 GPU 或 GPU 初始化失败而只剩握手和黑屏。
    let settings = VideoSettings {
        capture_backend: CaptureBackend::Gpu,
        gpu_adapter: u32::MAX,
        fps: 30,
        quality: 80,
        ..VideoSettings::default()
    };
    host.start_host(host_tx, device, settings, "246810", false)
        .unwrap();
    // 等 Pin 同时证明 48010 已绑定——否则客户端 bind_preferred 可能抢走端口。
    let _host_pin = next_ui_pin(
        &host_rx,
        "主机 Pin（等待 48010 就绪）",
        Duration::from_secs(15),
        &mut Vec::new(),
    );

    let mut client = Runtime::new();
    client
        .start_client(
            client_tx,
            "127.0.0.1",
            0,
            "runtime-host",
            "246810",
            false,
            "runtime-client",
            8,
        )
        .unwrap();
    let (_, _, cw, ch) = next_ui_frame(
        &client_rx,
        "GPU 回退后的客户端首帧",
        Duration::from_secs(45),
        None,
        &mut Vec::new(),
    );
    eprintln!("Runtime UI 闭环：GPU 回退后客户端首帧 {cw}x{ch}");

    // 同一个 Client 不重建、不重新握手；主机热应用精确分辨率/fps/码率。
    host.set_video_settings(VideoSettings {
        capture_backend: CaptureBackend::Cpu,
        video_encoder: VideoEncoderChoice::Auto,
        screen_mode: ScreenMode::PrimaryOnly,
        hdr_mode: hermitix_core::HdrMode::Auto,
        gpu_adapter: 0,
        monitor_index: 0,
        stream_width: 640,
        stream_height: 360,
        fps: 15,
        quality: 75,
        bitrate_kbps: 2000,
        keyframe_secs: 1,
        capture_window: String::new(),
    });
    let (_, _, rw, rh) = next_ui_frame(
        &client_rx,
        "热更新后的客户端帧",
        Duration::from_secs(45),
        Some((640, 360)),
        &mut Vec::new(),
    );
    assert_eq!((rw, rh), (640, 360));
    eprintln!("Runtime 热更新闭环：原客户端不断线收到 {rw}x{rh}");

    client.stop();
    host.stop();
}

/// 真实 Runtime 回归：观看中断线后，同一个 Client Runtime 不重建、
/// 不重新调用 start_client，自动重新握手并恢复可渲染画面；
/// 手动 stop 后立即停止重连，不再产出画面或重连阶段。
#[cfg(windows)]
#[test]
fn runtime_client_auto_reconnects_after_watching_session_breaks() {
    let _home = TestHome::new();
    let (_port_guard, test_port) = use_free_test_port();
    let mk_device = |name: &str| DeviceInfo {
        id: name.into(),
        name: name.into(),
        addr: "127.0.0.1".into(),
        port: test_port,
        caps: String::new(),
        last_seen: 0,
    };
    let settings = VideoSettings {
        capture_backend: CaptureBackend::Cpu,
        gpu_adapter: 0,
        fps: 20,
        quality: 70,
        ..VideoSettings::default()
    };

    // 主机与客户端分染长期身份（单进程集成测试需要；生产天然分离）。
    let (host_tx, host_rx) = async_channel::unbounded();
    let mut host = Runtime::new();
    host.start_host(
        host_tx,
        mk_device("runtime-host-a"),
        settings.clone(),
        "135790",
        false,
    )
    .unwrap();
    // 等主机侧 Pin：Pin 在 48010 绑定成功后由捕获线程发出，证明端口就绪
    //（否则客户端 bind_preferred 会抢走端口，客户端 HELLO 发回自己，
    let _ = next_ui_pin(
        &host_rx,
        "主机 Pin（等待 48010 就绪）",
        Duration::from_secs(15),
        &mut Vec::new(),
    );
    let host_identity = read_identity_bytes(); // 主机线程已一次加载完成
    let client_identity = generate_identity_bytes();
    write_identity_bytes(&client_identity); // 客户端之后拿到另一把

    let (client_tx, client_rx) = async_channel::unbounded();
    let mut client = Runtime::new();
    client
        .start_client(
            client_tx,
            "127.0.0.1",
            0,
            "runtime-host-a",
            "135790",
            false,
            "runtime-client",
            8,
        )
        .unwrap();
    // 第一段会话必须先真正看到画面：区分“已观看后断线”（无限自动重连）
    // 与“黑屏中失败”（一次性上报）的重连语义。
    let _ = next_ui_frame(
        &client_rx,
        "重连前首帧",
        Duration::from_secs(45),
        None,
        &mut Vec::new(),
    );
    // 首段 PIN 配对后，两侧互信账本各落一条 Mutual（主机认客户端 /
    // 客户端认主机）。到齐再往下走，躲开共享 trust.json 的写盘竞态。
    wait_for_mutual_entries(2, Duration::from_secs(10));

    // 中断当前观看会话：主机下线。客户端不重建 Runtime、不重新 connect。
    host.stop();

    // 新主机上线，且**配对码故意换成另一个**（246802）——客户端重连请求的
    // （与下线主机同一份私钥），首段会话双方已互落 Mutual，重连走免 PIN
    // 快速通道——配对码不同也应重连成功。
    write_identity_bytes(&host_identity); // 主机重启：换回主机身份再启动
    let (host2_tx, host2_rx) = async_channel::unbounded();
    let mut host2 = Runtime::new();
    host2
        .start_host(
            host2_tx,
            mk_device("runtime-host-a"),
            settings,
            "246802",
            false,
        )
        .unwrap();
    let _ = next_ui_pin(
        &host2_rx,
        "第二台主机 Pin（等待重连目标就绪）",
        Duration::from_secs(15),
        &mut Vec::new(),
    );
    write_identity_bytes(&client_identity); // 客户端重连时其身份必须与首段一致

    // 等待自动重连阶段：12s 无帧判定 + 1s 退避后才出现；等待期间第一段
    // 会话积压的旧帧被消费掉，不会把断线前的尾巴误判为重连后的画面。
    let mut phases = Vec::new();
    let reconnecting = wait_for_phase(
        &client_rx,
        "自动重连阶段",
        Duration::from_secs(40),
        &mut phases,
        |p| matches!(p, Phase::Reconnecting { .. }),
    );
    assert!(reconnecting, "未观察到自动重连阶段，阶段序列：{phases:?}");

    // 重连成功后的第二段会话帧。
    let (_, _, rw, rh) = next_ui_frame(
        &client_rx,
        "自动重连后的首帧",
        Duration::from_secs(40),
        None,
        &mut phases,
    );
    eprintln!("Runtime 自动重连闭环：重连后恢复 {rw}x{rh} 画面");

    // 手动断开：stop 后不得再有画面或重连阶段产出。
    // 先排空停机前会话仍在产出的积压帧（那是合法的在途帧，不是泄漏），
    // 再 stop（join 全部线程 → 通道自此冻结），停机后的残留才等于泄漏。
    while client_rx.try_recv().is_ok() {}
    client.stop();
    let mut saw_frame_after_stop = false;
    let mut saw_reconnect_after_stop = false;
    while let Ok(msg) = client_rx.try_recv() {
        match msg {
            UiMessage::Frame(..) => saw_frame_after_stop = true,
            UiMessage::Phase(Phase::Reconnecting { .. }) => saw_reconnect_after_stop = true,
            _ => {}
        }
    }
    assert!(!saw_frame_after_stop, "手动断开后仍产出画面");
    assert!(!saw_reconnect_after_stop, "手动断开后仍继续重连");
    host2.stop();
}

/// ① 快速通道请求被主机的信任门拒绝（记录已不在库）；
/// ② 自动回落 PIN 路径，但主机已轮换配对码 → PinMismatch；
/// ③ 因客户端原本申请了快速通道，错误升级为「重新配对」文案
///     （FailKind::RePair，永久错误不再无限重连）。
/// 端到端证明 G-4「免验通道使用过期码」的修复闭环。
#[cfg(windows)]
#[test]
fn runtime_mutual_revoked_on_host_reports_reapair_message() {
    let _home = TestHome::new();
    let (_port_guard, test_port) = use_free_test_port();
    let mk_device = |name: &str| DeviceInfo {
        id: name.into(),
        name: name.into(),
        addr: "127.0.0.1".into(),
        port: test_port,
        caps: String::new(),
        last_seen: 0,
    };
    let settings = VideoSettings {
        capture_backend: CaptureBackend::Cpu,
        gpu_adapter: 0,
        fps: 20,
        quality: 70,
        ..VideoSettings::default()
    };

    let (host_tx, host_rx) = async_channel::unbounded();
    let mut host = Runtime::new();
    host.start_host(
        host_tx,
        mk_device("runtime-host-a"),
        settings.clone(),
        "135790",
        false,
    )
    .unwrap();
    let _ = next_ui_pin(
        &host_rx,
        "主机 Pin（等待端口就绪）",
        Duration::from_secs(15),
        &mut Vec::new(),
    );
    let host_identity = read_identity_bytes();
    let client_identity = generate_identity_bytes();
    write_identity_bytes(&client_identity); // 客户端持有另一把长期身份

    let (client_tx, client_rx) = async_channel::unbounded();
    let mut client = Runtime::new();
    client
        .start_client(
            client_tx,
            "127.0.0.1",
            0,
            "runtime-host-a",
            "135790",
            false,
            "runtime-client",
            8,
        )
        .unwrap();
    let _ = next_ui_frame(
        &client_rx,
        "撤销前首帧",
        Duration::from_secs(45),
        None,
        &mut Vec::new(),
    );
    wait_for_mutual_entries(2, Duration::from_secs(10));

    // 主机下线后，主机侧撤销对客户端的互信记录——只删主机为客户端写的
    // 那条（按客户端公钥指纹），客户端侧「认主机」的记录不动，
    // 因此客户端重连时仍会申请快速通道（UX 判据成立）。
    host.stop();
    let client_pub = hermitix_crypto::IdentityKeypair::from_bytes(client_identity).public_bytes();
    let client_fp = TrustStore::fingerprint(&client_pub);
    let mut store = TrustStore::load();
    assert!(
        store.untrust(&client_fp).expect("撤销互信记录失败"),
        "首段会话后应存在该客户端的互信记录"
    );
    drop(store);

    // 新主机上线并轮换配对码：信任门不认得这个客户端公钥（已撤销）。
    write_identity_bytes(&host_identity); // 主机重启：换回主机身份
    let (host2_tx, host2_rx) = async_channel::unbounded();
    let mut host2 = Runtime::new();
    host2
        .start_host(
            host2_tx,
            mk_device("runtime-host-a"),
            settings,
            "246802",
            false,
        )
        .unwrap();
    let _ = next_ui_pin(
        &host2_rx,
        "第二台主机 Pin",
        Duration::from_secs(15),
        &mut Vec::new(),
    );
    write_identity_bytes(&client_identity); // 客户端重连时其身份必须与首段一致

    // 12s 无帧判定 + 退避 → 重连请求被拒 → 永久错误立即上报 Failed。
    // （若修复缺失：要么无限重连不到点，要么误报「配对码不匹配」。）
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut trails = Vec::new();
    let (kind, message) = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "未等到失败上报；轨迹：{trails:?}");
        match client_rx.try_recv() {
            Ok(UiMessage::Failed(kind, message)) => break (kind, message),
            Ok(UiMessage::Phase(p)) => trails.push(format!("{p:?}")),
            Ok(UiMessage::Status(s)) | Ok(UiMessage::Error(s)) => {
                trails.push(format!("status: {s}"))
            }
            Ok(_) => {}
            Err(async_channel::TryRecvError::Empty) => {
                std::thread::sleep(Duration::from_millis(50).min(remaining));
            }
            Err(e) => panic!("客户端消息通道关闭：{e}；轨迹：{trails:?}"),
        }
    };
    assert_eq!(
        kind,
        FailKind::RePair,
        "撤销互信后应报「重新配对」而非 {kind:?}；消息：{message}"
    );
    assert!(
        message.contains("重新配对"),
        "文案应引导重新配对：{message}"
    );
    eprintln!("Runtime 撤销互信闭环：{kind:?} / {message}");
    client.stop();
    host2.stop();
}

/// 主机输入能力位接线（按键映射 P4 组合工具条预提示）：
/// 与 hermitix-input 探测函数的位序对齐一致（WIN 位 -> ACK bit0）。
/// 当前探测事实集为空，两端恒 0——本测试防「位映射面悄悄漂移」。
#[test]
fn host_input_caps_bits_mirror_probe_win_bit() {
    let unsupported = hermitix_input::probe_host_unsupported_mods();
    let expected_no_win = unsupported.contains(hermitix_core::Mods::WIN);
    assert_eq!(
        super::host_input_caps_bits() & ACK_INPUT_CAP_FLAG_NO_WIN != 0,
        expected_no_win,
        "探测事实变化时接线必须同步（本测试防止位映射面悄悄漂移）"
    );
}

#[test]
fn pin_mismatch_message_explains_rotation_and_next_action() {
    let (kind, msg) = crate::runtime::types::classify_failure_public(&HermitixError::PinMismatch);
    assert_eq!(kind, crate::runtime::types::FailKind::PinMismatch);
    assert!(msg.contains("轮换"), "文案必须说明主机码会轮换: {msg}");
    assert!(msg.contains("刷新配对码"), "文案必须给出下一步动作: {msg}");
    assert!(
        msg.contains(&hermitix_core::config::PIN_REFRESH_DEFAULT_SECS.to_string()),
        "文案应带轮换周期: {msg}"
    );
    assert!(msg.contains("0x1003"), "文案须保留稳定错误码: {msg}");
}

#[cfg(windows)]
#[test]
fn client_close_notifies_host_immediately() {
    use crate::runtime::tests_iso::TestHome;
    use std::time::Instant;

    let _home = TestHome::new();
    let (_port_guard, test_port) = use_free_test_port();
    let device = DeviceInfo {
        id: "close-host".into(),
        name: "close-host".into(),
        addr: "127.0.0.1".into(),
        port: test_port,
        caps: String::new(),
        last_seen: 0,
    };
    let (host_tx, host_rx) = async_channel::unbounded();
    let mut host = Runtime::new();
    host.start_host(host_tx, device, VideoSettings::default(), "246813", false)
        .unwrap();
    let _ = next_ui_pin(
        &host_rx,
        "主机 Pin（等待端口就绪）",
        std::time::Duration::from_secs(15),
        &mut Vec::new(),
    );

    let (client_tx, client_rx) = async_channel::unbounded();
    let mut client = Runtime::new();
    client
        .start_client(
            client_tx,
            "127.0.0.1",
            0,
            "close-host",
            "246813",
            false,
            "close-client",
            8,
        )
        .unwrap();
    let _ = next_ui_frame(
        &client_rx,
        "客户端首帧（确认已连接）",
        std::time::Duration::from_secs(30),
        None,
        &mut Vec::new(),
    );

    client.stop();

    let deadline = Instant::now() + std::time::Duration::from_secs(5);
    let mut seen = false;
    while Instant::now() < deadline && !seen {
        while let Ok(msg) = host_rx.try_recv() {
            if let UiMessage::Status(text) = msg {
                if text.contains("客户端已结束会话") {
                    seen = true;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        seen,
        "客户端关闭后主机必须立即感知 ✓（不得只靠 8 s 存活超时 ✓）"
    );
}

#[cfg(windows)]
#[test]
/// R6 回归（2026-12-16 缺陷轮）：首选端口被占退避时，host_actual_port() 必须在
/// start_host 返回后立即有效（绑定已从线程内移到同步段）。原先 spawn 后立即读
/// 几乎必然得 0 → UI「重新广播实际端口」从不触发 → mDNS 仍宣告旧端口，发现到
/// 的客户端全部连不上（双实例测试实证：host 角色退避到 48011 而广播仍是 48010）。
fn host_actual_port_is_valid_immediately_after_fallback() {
    let _home = TestHome::new();
    let (_port_guard, port) = use_free_test_port();
    // 占用 port 且不释放 → 主机 bind_udp_port(port, Auto) 必然退避到别的端口。
    let _occupier = std::net::UdpSocket::bind(format!("0.0.0.0:{port}")).expect("占用测试端口失败");
    // 宣告端口 = 0 → Auto 模式；host_listen_port 走 HT_TEST_PORT 钩子（= port）。
    let device = DeviceInfo {
        id: "r6-host".into(),
        name: "r6-host".into(),
        addr: "127.0.0.1".into(),
        port: 0,
        caps: String::new(),
        last_seen: 0,
    };
    let (host_tx, _host_rx) = async_channel::unbounded();
    let mut host = Runtime::new();
    host.start_host(host_tx, device, VideoSettings::default(), "135790", false)
        .expect("start_host 应成功（端口被占自动退避）");
    // 核心断言：返回后实际端口立即可读（同步绑定修复点），且不是被占的首选端口。
    let actual = host.host_actual_port();
    assert_ne!(
        actual, 0,
        "host_actual_port 必须在 start_host 返回后立即有效（R6 回归：重广播端口靠它）"
    );
    assert_ne!(actual, port, "必须已退避到别的端口，而非被占用的那个");
}
