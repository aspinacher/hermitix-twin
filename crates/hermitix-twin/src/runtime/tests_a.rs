//! runtime 的测试（1/3，按规则 22 拆出）。

use crate::runtime::*;

/// R1 P1：HDR 桌面实况文案——开启时如实注明编码链仍是 SDR 8bit（P2 前
/// 探测只显式化状态，不改变编码行为），关闭时简洁陈述。
#[test]
fn hdr_line_states_encoding_chain_remains_sdr() {
    // HDR 桌面但编码链为 SDR（客户端不支持/协议未到 v2/用户选 8bit 档/
    // 本机无 HEVC 编码器）：如实注明，不谎报画面 HDR。
    assert_eq!(hdr_line(true, false), "HDR 桌面：开启（编码链 SDR 8bit）");
    // HDR 链：P2 起真实状态。
    assert_eq!(hdr_line(true, true), "HDR 桌面：开启（编码链 HDR 10bit）");
    // 桌面未开 HDR：与链档位无关。
    assert_eq!(hdr_line(false, true), "HDR 桌面：关闭");
    assert_eq!(hdr_line(false, false), "HDR 桌面：关闭");
}

/// R1 v0.7 HDR 管线裁决：五条能力事实全满足才启用 HEVC Main10，缺一回落 H.264。
#[test]
fn hdr_pipeline_gate_requires_all_five_conditions() {
    // 基线：全满足 → 启用（双方 Auto，纯能力事实裁决）。
    let gate =
        |desktop_hdr: bool, peer_hevc: bool, v2: bool, enc: VideoEncoderChoice, hevc: bool| {
            hdr_pipeline_decision(
                hermitix_core::HdrMode::Auto,
                Some(hermitix_core::HdrMode::Auto),
                desktop_hdr,
                peer_hevc,
                v2,
                enc,
                hevc,
            )
            .is_enabled()
        };
    assert!(gate(true, true, true, VideoEncoderChoice::Auto, true));
    // 缺桌面 HDR。
    assert!(!gate(false, true, true, VideoEncoderChoice::Auto, true));
    // 对端未上报 HEVC 能力位（旧客户端）：恒 SDR 链。
    assert!(!gate(true, false, true, VideoEncoderChoice::Auto, true));
    // 协议未协商到 v2（旧主机/旧客户端混合）：恒 SDR 链。
    assert!(!gate(true, true, false, VideoEncoderChoice::Auto, true));
    // 用户显式选 8bit 编码档（H264Hw/JpegSw）：尊重，不上 HDR。
    assert!(!gate(true, true, true, VideoEncoderChoice::H264Hw, true));
    assert!(!gate(true, true, true, VideoEncoderChoice::JpegSw, true));
    // 本机无 HEVC Main10 编码器：能力不具备，回落。
    assert!(!gate(true, true, true, VideoEncoderChoice::Auto, false));
}

/// R5：主机侧 HDR 策略与客户端请求必须真正参与运行期裁决——
/// 选「强制 SDR」时，即使源是 HDR 且双方都支持，也**不得**启用 HDR 链。
#[test]
fn hdr_policy_gates_pipeline_by_host_mode_and_client_request() {
    let all_ok = |host: hermitix_core::HdrMode, client: Option<hermitix_core::HdrMode>| {
        hdr_pipeline_decision(
            host,
            client,
            true, // 源是 HDR
            true, // 对端支持 HEVC
            true, // 协议 v2
            VideoEncoderChoice::Auto,
            true, // 本机有 HEVC Main10 编码器
        )
    };
    // 正例：双方 Auto、源 HDR、能力齐备 → 启用。
    assert!(all_ok(
        hermitix_core::HdrMode::Auto,
        Some(hermitix_core::HdrMode::Auto)
    )
    .is_enabled());
    // 反例①：主机「强制 SDR」→ 不得启用（用户选择优先于源与客户端）。
    let forced_sdr = all_ok(
        hermitix_core::HdrMode::Sdr,
        Some(hermitix_core::HdrMode::Hdr),
    );
    assert!(!forced_sdr.is_enabled(), "主机强制 SDR 时不得发 HDR 链");
    assert_eq!(
        forced_sdr.reason(),
        Some(hermitix_core::HdrDisabledReason::HostForcedSdr)
    );
    // 反例②：客户端请求 SDR → 不得启用。
    let client_sdr = all_ok(
        hermitix_core::HdrMode::Auto,
        Some(hermitix_core::HdrMode::Sdr),
    );
    assert!(!client_sdr.is_enabled(), "客户端请求 SDR 时不得发 HDR 链");
    assert_eq!(
        client_sdr.reason(),
        Some(hermitix_core::HdrDisabledReason::ClientRequestedSdr)
    );
    // 反例③：客户端请求位无法识别 → 保守不发 HDR（不静默当成 Auto）。
    let unknown = all_ok(hermitix_core::HdrMode::Auto, None);
    assert!(!unknown.is_enabled());
    assert_eq!(
        unknown.reason(),
        Some(hermitix_core::HdrDisabledReason::ClientRequestUnknown)
    );
}

/// R5：强制 HDR 但源不是 HDR → 回落 SDR 且给出**专属**原因（告知用户），
/// 不能与「双方都 Auto 但恰好源是 SDR」混为一谈。
#[test]
fn forced_hdr_fallback_reason_distinguishes_from_plain_sdr() {
    let forced = hdr_pipeline_decision(
        hermitix_core::HdrMode::Hdr,
        Some(hermitix_core::HdrMode::Hdr),
        false, // 源不是 HDR
        true,
        true,
        VideoEncoderChoice::Auto,
        true,
    );
    assert_eq!(
        forced.reason(),
        Some(hermitix_core::HdrDisabledReason::ForcedHdrUnsupportedBySource)
    );
    assert!(forced.reason().unwrap().label().contains("强制 HDR"));

    let plain = hdr_pipeline_decision(
        hermitix_core::HdrMode::Auto,
        Some(hermitix_core::HdrMode::Auto),
        false,
        true,
        true,
        VideoEncoderChoice::Auto,
        true,
    );
    assert_eq!(
        plain.reason(),
        Some(hermitix_core::HdrDisabledReason::SourceNotHdr)
    );
}

/// R5：主机侧 HDR 模式必须随配置进入运行期设置快照（否则「强制 SDR」仍是死配置）。
#[test]
fn host_hdr_mode_flows_from_config_into_video_settings() {
    let mut cfg = hermitix_core::Config::default();
    cfg.host_display.profile.hdr = hermitix_core::HdrMode::Sdr;
    assert_eq!(
        VideoSettings::from(&cfg).hdr_mode,
        hermitix_core::HdrMode::Sdr,
        "主机侧 HDR 策略必须进入运行期快照"
    );
    // 客户端侧配置独立：改客户端不影响主机侧快照。
    cfg.client_display.profile.hdr = hermitix_core::HdrMode::Hdr;
    assert_eq!(
        VideoSettings::from(&cfg).hdr_mode,
        hermitix_core::HdrMode::Sdr,
        "客户端 HDR 模式不得串到主机侧快照"
    );
}

/// v0.4.7：accept 暂态连接重置判定——Windows ICMP 回执（10054/10053）与
/// 超时同类容忍，其余网络错误仍致命（主机停止服务的根因修复回归）。
#[test]
fn accept_tolerates_transient_conn_reset_but_not_other_network_errors() {
    assert!(is_conn_reset_message(
        "等待 HELLO 失败: 远程主机强迫关闭了一个现有的连接。 (os error 10054)"
    ));
    assert!(is_conn_reset_message("os error 10053"));
    assert!(is_conn_reset_message("Connection reset by peer"));
    // 其他网络错误（拒绝访问/网络不可达等）不赦免——仍应致命退出修环境。
    assert!(!is_conn_reset_message("os error 10065"));
    assert!(!is_conn_reset_message("绑定 0.0.0.0:48010 失败"));
    // 超时归超时通道，不混入重置通道。
    assert!(!is_conn_reset_message(
        "等待 ACK 失败: ... (os error 10060)"
    ));
}

/// v0.4.7：回环目标判定——客户端同机自连不能抢绑主机同端口（HELLO 环回）。
#[test]
fn loopback_host_detection_guards_client_port_choice() {
    assert!(is_loopback_host("127.0.0.1"));
    assert!(is_loopback_host("127.8.9.9"));
    assert!(is_loopback_host("::1"));
    assert!(is_loopback_host("[::1]"));
    assert!(is_loopback_host("LocalHost"));
    assert!(!is_loopback_host("192.168.1.20"));
    assert!(!is_loopback_host("hermitix-host.local"));
    assert!(!is_loopback_host("8.8.8.8"));
}

/// 断线重连退避序列（会话循环重连用）：1s→2s→4s→8s 封顶，防重连风暴。
#[test]
fn reconnect_backoff_doubles_and_caps_at_eight_seconds() {
    assert_eq!(reconnect_backoff(1), Duration::from_secs(1));
    assert_eq!(reconnect_backoff(2), Duration::from_secs(2));
    assert_eq!(reconnect_backoff(3), Duration::from_secs(4));
    assert_eq!(reconnect_backoff(4), Duration::from_secs(8));
    assert_eq!(reconnect_backoff(5), Duration::from_secs(8));
    assert_eq!(reconnect_backoff(999), Duration::from_secs(8));
    // 超大 attempt 不 panic（saturating 语义）。
    assert_eq!(reconnect_backoff(u32::MAX), Duration::from_secs(8));
}

/// 断线重连的确定性错误分类：配对码/互信撤销/协议/参数/配置不重试
/// （重试不会变好）；网络类暂态错误必须可重试（会话循环据 is_permanent_error 分流）。
#[test]
fn permanent_error_classifies_deterministic_failures_only() {
    assert!(is_permanent_error(&HermitixError::PinMismatch));
    // F-DIS-004：限速锁定也是确定性错误——冷却结束前重试只会继续被拒。
    assert!(is_permanent_error(&HermitixError::PinLocked {
        retry_after_secs: 60
    }));
    assert!(is_permanent_error(&HermitixError::TrustRevoked(
        "撤销".into()
    )));
    assert!(is_permanent_error(&HermitixError::Protocol("坏包".into())));
    assert!(is_permanent_error(&HermitixError::InvalidArgument(
        "参数".into()
    )));
    assert!(is_permanent_error(&HermitixError::Config("配置".into())));
    // 网络错误 = 暂态：允许退避重连。
    assert!(!is_permanent_error(&HermitixError::Network("超时".into())));
}

/// v0.4.0.1 清晰度/卡顿默认值回归：原生流宽（不降采样）+ 30fps + 画质 80。
/// 这三项是被用户实测「糊/卡」逼出来的默认值修正，防止未来被无意改回。
#[test]
fn default_settings_favor_clarity_and_smoothness() {
    let s = VideoSettings::default();
    assert_eq!(
        s.stream_width, 0,
        "默认必须原生分辨率（1080p+ 不再降到 1280）"
    );
    assert_eq!(s.stream_height, 0);
    assert_eq!(s.fps, 30);
    assert_eq!(s.quality, 80);
    assert_eq!(s.bitrate_kbps, 0, "码率 0 = 按分辨率与画质自动估算");
    assert_eq!(
        s.keyframe_secs, 1,
        "GOP 默认约 1 秒（v0.4.2 起不再每帧 IDR）"
    );
    // 原生语义：任何尺寸都按原样（偶数对齐后）输出，不放宽也不缩窄。
    assert_eq!(target_size_for(1920, 1080, &s), (1920, 1080));
    assert_eq!(target_size_for(3840, 2160, &s), (3840, 2160));
    assert_eq!(target_size_for(1280, 800, &s), (1280, 800));
    // 旧版 1280 缩窄档仍在（低带宽可手动选）：
    let scaled = VideoSettings {
        stream_width: 1280,
        ..Default::default()
    };
    assert_eq!(target_size_for(1920, 1080, &scaled), (1280, 720));
}

/// v0.4.2 GOP 间隔换算：秒 × fps；0 秒 = 每帧 IDR；fps 缺省钳 1。
#[test]
fn keyframe_interval_frames_maps_seconds_to_frames() {
    assert_eq!(keyframe_interval_frames(0, 30), 1, "0 秒 = 每帧 IDR");
    assert_eq!(keyframe_interval_frames(1, 30), 30);
    assert_eq!(keyframe_interval_frames(2, 60), 120);
    assert_eq!(
        keyframe_interval_frames(1, 0),
        1,
        "fps 0 钳成 1，间隔至少 1 帧"
    );
    assert_eq!(keyframe_interval_frames(3, 15), 45);
}

/// v0.4.0「刷新配对码」：规范化函数是显示与校验的唯一标准——
/// 恰 6 位 ASCII 数字（容忍首尾空白）才接受；其余长度/字符一律拒绝。
#[test]
fn normalize_pin6_accepts_exactly_six_digits() {
    assert_eq!(normalize_pin6("123456"), Some("123456".into()));
    assert_eq!(normalize_pin6(" 000000 "), Some("000000".into()));
    for bad in [
        "",
        "12345",
        "1234567",
        "12345a",
        "abcdef",
        "1234-6",
        "+12345",
        " 1234 ",
        "١٢٣٤٥٦",
    ] {
        assert_eq!(normalize_pin6(bad), None, "应拒绝: {bad:?}");
    }
}

/// set_host_pin：合法码写入后可读回；非法码拒绝且原值不被污染
/// （刷新入口绝不允许把会话码改成空/坏值）。
#[test]
fn set_host_pin_writes_valid_and_rejects_invalid() {
    let rt = Runtime::new();
    assert!(rt.set_host_pin("246810").is_ok());
    assert_eq!(rt.host_pin(), "246810");
    assert!(rt.set_host_pin("abc").is_err());
    assert!(rt.set_host_pin("12345").is_err());
    assert_eq!(rt.host_pin(), "246810", "非法刷新不得覆盖现有配对码");
}

#[test]
/// 守护：GPU 失败须区分「环境性」（可重试）与「永久性」（如实上报）。
/// 守护：GPU 失败须区分「环境性」（可重试）与「永久性」（如实上报）。
fn gpu_failure_classification_separates_environmental_from_permanent() {
    // 现场同源：DXGI 桌面复制在 RDP/锁屏/安全桌面下的拒绝访问。
    let denied = HermitixError::Capture(
        "适配器 0 输出 0 的 DuplicateOutput 失败: 拒绝访问。(0x80070005)".into(),
    );
    assert_eq!(
        classify_gpu_failure(&denied),
        GpuFailure::Environmental(
            "RDP 远程会话/锁屏/安全桌面(UAC)下桌面复制被拒——回到本地控制台会话即恢复".into()
        )
    );
    // 显卡驱动 TDR 重置/设备移除：可恢复。
    let tdr = HermitixError::Capture("D3D11 设备已移除：0x887A0005".into());
    assert_eq!(
        classify_gpu_failure(&tdr),
        GpuFailure::Environmental("显卡驱动重置(TDR)/设备移除——驱动恢复后自动切回 GPU".into())
    );
    // RDP 现场实测：DuplicateOutput 初始化「灾难性故障 (0x8000FFFF)」——
    // 同为环境性（回本地控制台即恢复），不得误判为永久失败。
    let catastrophic = HermitixError::Capture(
        "适配器 0 输出 0 的 DuplicateOutput 失败: 灾难性故障。(0x8000FFFF)".into(),
    );
    assert_eq!(
        classify_gpu_failure(&catastrophic),
        GpuFailure::Environmental(
            "DXGI 桌面复制在远程会话/驱动异常下初始化失败——回到本地控制台会话即恢复".into()
        )
    );
    // 枚举/设备创建失败与未知错误：永久，不自动重试。
    let enum_err = HermitixError::Capture("枚举适配器 1 失败: 找不到适配器".into());
    assert_eq!(
        classify_gpu_failure(&enum_err),
        GpuFailure::Permanent(
            "非环境性失败——请检查设置页「显卡」选择与驱动，或改用 CPU 后端".into()
        )
    );
    let unknown = HermitixError::Capture("GPU 转换器缺失".into());
    assert_eq!(
        classify_gpu_failure(&unknown),
        GpuFailure::Permanent(
            "非环境性失败——请检查设置页「显卡」选择与驱动，或改用 CPU 后端".into()
        )
    );
}

#[test]
fn gpu_failure_describe_maps_environmental_to_auto_retry() {
    let denied = HermitixError::Capture("拒绝访问。(0x80070005)".into());
    let (msg, retry) = describe_gpu_failure(&denied);
    assert!(retry, "拒绝访问必须走 CPU 兜底 + 后台自动重试");
    assert!(msg.contains("CPU 推流中，后台自动重试 GPU"), "msg={msg}");
    let permanent = HermitixError::Capture("枚举适配器 0 失败".into());
    let (_, retry) = describe_gpu_failure(&permanent);
    assert!(!retry, "永久失败不得自动重试");
}

#[test]
fn frame_is_uniform_detects_solid_color_without_error() {
    // 现场形态：RDP 客户端最小化/冻屏 —— 帧正常到达、无错误码，内容纯色。
    let solid = vec![0x10u8; 1280 * 720 * 4];
    assert!(frame_is_uniform(&solid));
    // 全黑（屏幕关闭同样走到这里）。
    assert!(frame_is_uniform(&vec![0u8; 640 * 360 * 4]));
    // 两种字节值（含 Alpha 差异的纯色边缘）仍算纯色（采样点 1024 处不同）。
    let mut two = vec![0x10u8; 4096 * 8];
    two[1024] = 0x11;
    assert!(frame_is_uniform(&two));
    // 真实桌面（哪怕纯色壁纸 + 光标）：三种以上值 → 非纯色。
    let mut real = vec![0x10u8; 4096 * 8];
    real[1024] = 0x22;
    real[5120] = 0x33;
    assert!(!frame_is_uniform(&real));
    // 渐变（测试帧/正常画面）→ 非纯色（缓冲区要大于采样步长，覆盖多个采样点）。
    let grad: Vec<u8> = (0..65536u32).map(|i| (i % 251) as u8).collect();
    assert!(!frame_is_uniform(&grad));
    // 空缓冲（采集失败路径）不告警。
    assert!(!frame_is_uniform(&[]));
}

#[test]
fn uniform_desktop_alert_requires_persistence() {
    assert!(!uniform_desktop_alert(0));
    assert!(!uniform_desktop_alert(500));
    assert!(uniform_desktop_alert(UNIFORM_DESKTOP_ALERT_MS));
    assert!(uniform_desktop_alert(UNIFORM_DESKTOP_ALERT_MS + 1));
}

#[test]
fn uniform_desktop_switch_needs_more_persistence_than_alert() {
    // 2s 只告警不改选；8s 才自动改选；阈值比告警大一档防震荡。
    assert!(!uniform_desktop_switch(UNIFORM_DESKTOP_ALERT_MS));
    assert!(!uniform_desktop_switch(UNIFORM_DESKTOP_ALERT_MS + 100));
    assert!(uniform_desktop_switch(UNIFORM_DESKTOP_SWITCH_MS));
    assert!(uniform_desktop_switch(UNIFORM_DESKTOP_SWITCH_MS + 1));
}

#[test]
fn probe_verdict_requires_real_frames() {
    // 任一帧非纯色 → 通过（可提前收场，试采 ≤1 帧即过）。
    assert_eq!(probe_verdict(&[Some(false)]), GpuProbeVerdict::Pass);
    assert_eq!(
        probe_verdict(&[Some(true), Some(false)]),
        GpuProbeVerdict::Pass
    );
    // 全纯色 → 验证失败（虚拟显示驱动/输出未激活的典型形态）。
    assert_eq!(
        probe_verdict(&[Some(true), Some(true)]),
        GpuProbeVerdict::Uniform
    );
    // 静止桌面（无帧）不能证明坏：中性放行，周期质检兜底。
    assert_eq!(probe_verdict(&[None, None]), GpuProbeVerdict::Neutral);
    // 有纯色帧但其余无帧：纯色即坏，不因"静止"豁免。
    assert_eq!(probe_verdict(&[Some(true), None]), GpuProbeVerdict::Uniform);
    // 空序列（异常路径兜底）不判坏。
    assert_eq!(probe_verdict(&[]), GpuProbeVerdict::Neutral);
}

#[test]
fn gpu_encode_stuck_ignores_static_desktop() {
    // 静止桌面：DuplicateOutput 周期性无帧（见 screen_activity 说明）——
    // 帧计数不增长，绝不误判卡死（v0.3.0 修复的核心误报场景）。
    assert!(!gpu_encode_stuck(0, 30, Duration::from_secs(600)));
    assert!(!gpu_encode_stuck(5, 30, Duration::from_secs(600)));
    // 真卡死：有帧无编码输出。
    assert!(gpu_encode_stuck(200, 30, Duration::from_secs(5)));
    // 阈值下限 90 帧：帧数不够不算。
    assert!(!gpu_encode_stuck(50, 60, Duration::from_secs(5)));
    // 时间未到 3s 也不算（刚启动/编码间歇）。
    assert!(!gpu_encode_stuck(200, 30, Duration::from_secs(2)));
    // 高 fps 下限仍是 90 帧：120fps 下 3×120=360，89 帧不算、360 帧算。
    assert!(!gpu_encode_stuck(359, 120, Duration::from_secs(4)));
    assert!(gpu_encode_stuck(360, 120, Duration::from_secs(4)));
}

/// v0.5.3 静止期保活帧触发判定：无活跃观看端不补发（没人看就不采）；
/// 新观看端接入（活动更新）立即补首帧；周期重同步按 2s 间隔。
#[test]
#[cfg(windows)]
fn standby_refresh_due_covers_peer_activity_and_cadence() {
    // 无活跃对端：一律不补。
    assert!(!standby_refresh_due(false, true, None));
    assert!(!standby_refresh_due(
        false,
        true,
        Some(Duration::from_secs(30))
    ));
    // 活跃 + 从未补过（新会话/新观看端）：立即补。
    assert!(standby_refresh_due(true, true, None));
    // 活跃 + 期间有新活动（对端接入/keepalive 晚于上次补发）：立即补。
    assert!(standby_refresh_due(
        true,
        true,
        Some(Duration::from_millis(50))
    ));
    // 活跃 + 无新活动：未到 2s 不补；到点才补（周期重同步）。
    assert!(!standby_refresh_due(
        true,
        false,
        Some(Duration::from_millis(1999))
    ));
    assert!(standby_refresh_due(
        true,
        false,
        Some(Duration::from_secs(2))
    ));
    assert!(standby_refresh_due(
        true,
        false,
        Some(Duration::from_secs(10))
    ));
}

#[test]
fn session_kind_is_readable_and_nonempty() {
    let kind = crate::winsession::session_kind();
    assert!(!kind.is_empty());
    assert!(
        kind.contains("控制台") || kind.contains("RDP") || kind.contains("安全桌面"),
        "kind={kind}"
    );
}

#[test]
fn video_settings_carry_monitor_index_from_config() {
    let mut cfg = Config::default();
    assert_eq!(VideoSettings::from(&cfg).monitor_index, 0);
    cfg.capture_monitor = 2;
    let settings = VideoSettings::from(&cfg);
    assert_eq!(settings.monitor_index, 2);
    assert_eq!(settings.gpu_adapter, cfg.gpu_adapter);
}

#[test]
fn video_watchdog_distinguishes_first_frame_and_playback_stall() {
    let started = Instant::now();
    assert_eq!(
        video_stall_reason(started, None, started, FIRST_FRAME_TIMEOUT),
        None
    );
    assert!(video_stall_reason(
        started,
        None,
        started + FIRST_FRAME_TIMEOUT,
        FIRST_FRAME_TIMEOUT
    )
    .is_some_and(|reason| reason.contains("首帧")));

    let decoded = started + Duration::from_secs(2);
    assert_eq!(
        video_stall_reason(started, Some(decoded), decoded, FIRST_FRAME_TIMEOUT),
        None
    );
    assert!(video_stall_reason(
        started,
        Some(decoded),
        decoded + FRAME_GAP_TIMEOUT,
        FIRST_FRAME_TIMEOUT
    )
    .is_some_and(|reason| reason.contains("中断")));
    // 有新解码帧后，首帧超时不能误杀正常会话。
    assert_eq!(
        video_stall_reason(
            started,
            Some(decoded),
            started + FIRST_FRAME_TIMEOUT,
            FIRST_FRAME_TIMEOUT
        ),
        None
    );
    // v0.7.1 远程登录卡死修复：主机桌面不可见的登录窗口，首帧宽限放宽到
    // GUIDE_FIRST_FRAME_GRACE——常规 10s 超时点不再拆会话，宽限外才拆。
    assert_eq!(
        video_stall_reason(
            started,
            None,
            started + FIRST_FRAME_TIMEOUT,
            GUIDE_FIRST_FRAME_GRACE
        ),
        None
    );
    assert!(video_stall_reason(
        started,
        None,
        started + GUIDE_FIRST_FRAME_GRACE,
        GUIDE_FIRST_FRAME_GRACE
    )
    .is_some_and(|reason| reason.contains("首帧")));
}

/// 主机侧采集宽限（RDP 登录中主机的凭证登录报障修复第二段）：截屏被拒
/// （Capture 类：登录界面/会话 0/桌面被占用）在宽限内可重试不拆会话——
/// 凭证登录/桌面交还的恢复窗口内拆会话 = 用户观感「登录到一半连接断了」。
/// 网络/协议类错误不宽限（重试不会变好）；宽限有界，超限终断。
#[test]
fn capture_failure_retryable_only_for_capture_errors_within_grace() {
    let capture = HermitixError::Capture("截屏失败: 拒绝访问".into());
    let network = HermitixError::Network("发送视频分片失败".into());
    let protocol = HermitixError::Protocol("尚未握手".into());
    assert!(capture_failure_retryable(&capture, Duration::from_secs(0)));
    assert!(capture_failure_retryable(
        &capture,
        CAPTURE_GRACE - Duration::from_secs(1)
    ));
    // 宽限外：照旧终断（防环境永不恢复时无限挂住会话）。
    assert!(!capture_failure_retryable(&capture, CAPTURE_GRACE));
    assert!(!capture_failure_retryable(
        &capture,
        CAPTURE_GRACE + Duration::from_secs(60)
    ));
    // 非采集类错误：即使宽限内也不重试。
    assert!(!capture_failure_retryable(&network, Duration::from_secs(0)));
    assert!(!capture_failure_retryable(
        &protocol,
        Duration::from_secs(0)
    ));
}

/// 对端端口裁决（v0.9.7 报障的回归锁）：0 = 回落默认端口（与
/// bind_port 同源，测试可能被 HT_TEST_PORT 改道）；自定义端口原样
/// 透传——自定义端口主机的输入/凭证/keepalive 必须落在同一端口。
#[test]
fn session_peer_port_falls_back_only_on_zero() {
    assert_eq!(session_peer_port(0), bind_port());
    assert_eq!(session_peer_port(48011), 48011);
    assert_eq!(session_peer_port(65535), 65535);
    assert_ne!(session_peer_port(0), 0, "对端端口不得为 0");
}

/// 主机监听端口裁决（自定义端口主机曾「宣告 X 听 48010」的回归锁）：
/// 自定义宣告端口原样监听；恰为默认端口时落在 bind_port（测试钩子）。
#[test]
fn host_listen_port_honors_custom_announcement() {
    assert_eq!(host_listen_port(48011), 48011);
    assert_eq!(host_listen_port(48010), bind_port());
    // 0（未宣告/非法）同样落默认——绝不绑临时端口让对端找不着。
    assert_eq!(host_listen_port(0), bind_port(), "0 非合法端口，落默认钩子");
}
/// 端口模式裁定（v0.14.0 R4）：配置档优先，但**自定义端口恒按 Fixed**
/// ——v0.9.7 修的「宣告 X 却听 48010」不能因新增 Auto 档而回归。
#[test]
fn effective_port_mode_respects_config_and_custom_port() {
    // 默认端口 + Auto → 允许退避
    assert_eq!(
        effective_port_mode(hermitix_core::PortMode::Auto, consts::DEFAULT_PORT),
        hermitix_core::PortMode::Auto
    );
    // 0（未宣告）+ Auto → 允许退避
    assert_eq!(
        effective_port_mode(hermitix_core::PortMode::Auto, 0),
        hermitix_core::PortMode::Auto
    );
    // **自定义端口 + Auto → 仍按 Fixed**（保住 v0.9.7 修复）
    assert_eq!(
        effective_port_mode(hermitix_core::PortMode::Auto, 48011),
        hermitix_core::PortMode::Fixed,
        "用户显式指定端口时不得退避，否则对端按宣告端口连不上"
    );
    // 显式 Fixed → 任何情况都不退避
    assert_eq!(
        effective_port_mode(hermitix_core::PortMode::Fixed, consts::DEFAULT_PORT),
        hermitix_core::PortMode::Fixed
    );
    assert_eq!(
        effective_port_mode(hermitix_core::PortMode::Fixed, 48011),
        hermitix_core::PortMode::Fixed
    );
}

/// Runtime 的端口模式读写 roundtrip（R4 的设置页链路）。
#[test]
fn runtime_port_mode_roundtrip() {
    let mut rt = Runtime::new();
    assert_eq!(rt.port_mode(), hermitix_core::PortMode::Auto, "默认自动");
    rt.set_port_mode(hermitix_core::PortMode::Fixed);
    assert_eq!(rt.port_mode(), hermitix_core::PortMode::Fixed);
    rt.set_port_mode(hermitix_core::PortMode::Auto);
    assert_eq!(rt.port_mode(), hermitix_core::PortMode::Auto);
}

#[test]
fn target_sizes_cover_native_scaled_custom_and_even_alignment() {
    let native = VideoSettings {
        stream_width: 0,
        stream_height: 0,
        ..Default::default()
    };
    assert_eq!(target_size_for(1921, 1081, &native), (1920, 1080));

    let scaled = VideoSettings {
        stream_width: 1280,
        stream_height: 0,
        ..Default::default()
    };
    assert_eq!(target_size_for(1920, 1080, &scaled), (1280, 720));
    // 已有尺寸小于目标宽度时不放大，沿用旧版“只缩窄”语义。
    assert_eq!(target_size_for(1024, 768, &scaled), (1024, 768));

    let custom = VideoSettings {
        stream_width: 1601,
        stream_height: 901,
        ..Default::default()
    };
    assert_eq!(target_size_for(1920, 1080, &custom), (1600, 900));
    let tiny = VideoSettings {
        stream_width: 1,
        stream_height: 1,
        ..Default::default()
    };
    assert_eq!(target_size_for(1, 1, &tiny), (2, 2));
}
