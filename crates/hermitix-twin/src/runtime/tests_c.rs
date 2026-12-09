//! runtime 的测试（3/3，按规则 22 拆出）。

use crate::runtime::*;

// 隔离夹具（TestHome + 全进程唯一的 TEST_HOME_LOCK）统一在 tests_iso ——
// tests_b 与 tests_c 必须共用**同一把锁**：环境变量是进程级全局资源，
// 两把锁互不感知会让一个测试的 Drop 把另一个测试的隔离当场拔掉
// （2026-12-08 R-6 验收实测：读取 identity.key 失败 NotFound）。
#[cfg(windows)]
use super::tests_iso::TestHome;

/// 配置真实文件存取验收（v0.14.0 R1/R2/R3/R4/R5 的**文件级**闭环）。
///
/// 前面的测试都只验证 serde 内存 roundtrip，没验证过「写盘→读回」——
/// 而用户重启后拿到的是磁盘上的那份。这里补上真实 save/load，并顺带
/// 验证双端键在 JSON 里**物理分离**（R2 的核心承诺）。
// Config 有 40+ 字段，测试只关心其中几个：逐个填满会把意图淹掉，
// 故允许 default()+赋值 的写法（可读性优先于此条 lint）。
#[allow(clippy::field_reassign_with_default)]
#[test]
fn config_file_roundtrip_preserves_dual_display_and_port_fields() {
    let _home = TestHome::new();

    let mut cfg = hermitix_core::Config::default();
    cfg.device_name = "acceptance-host".into();
    // 服务端
    cfg.host_display.profile.resolution = Some(hermitix_core::Resolution::new(2560, 1440));
    cfg.host_display.profile.fps = Some(144);
    cfg.host_display.profile.hdr = hermitix_core::HdrMode::Hdr;
    cfg.host_display.blank_screen = true;
    // 客户端（多屏 + 与主机原本不同的 HDR，验证 R3 同步会拉平）
    cfg.client_display.profile.screens = hermitix_core::ScreenSelection::Multiple(vec![0, 2]);
    cfg.client_display.profile.hdr = hermitix_core::HdrMode::Sdr;
    // 端口与加密
    cfg.port_mode = hermitix_core::PortMode::Fixed;
    cfg.cipher_choice = hermitix_core::CipherChoice::ChaCha20Poly1305;

    // R3：保存前同步耦合参数
    let report = cfg.sync_display_profiles(hermitix_core::SyncSource::Host);
    cfg.save().expect("写盘不应失败");

    // 磁盘上必须真有文件
    let path = hermitix_core::Config::path();
    assert!(path.exists(), "配置文件应已落盘: {}", path.display());

    // ---- 读回，逐字段核对 ----
    let back = hermitix_core::Config::load();
    assert_eq!(back.device_name, "acceptance-host");

    // 服务端
    assert_eq!(
        back.host_display.profile.resolution,
        Some(hermitix_core::Resolution::new(2560, 1440))
    );
    assert_eq!(back.host_display.profile.fps, Some(144));
    assert_eq!(back.host_display.profile.hdr, hermitix_core::HdrMode::Hdr);
    assert!(back.host_display.blank_screen, "关屏开关须持久化");

    // 客户端：**屏幕选择必须不被同步覆盖**（非耦合参数）
    assert_eq!(
        back.client_display.profile.screens,
        hermitix_core::ScreenSelection::Multiple(vec![0, 2]),
        "客户端多屏选择是各侧专属，不得被服务端同步拉平"
    );
    // 但 HDR 是耦合参数，已被同步成主机的 Hdr
    assert_eq!(
        back.client_display.profile.hdr,
        hermitix_core::HdrMode::Hdr,
        "HDR 属耦合参数，保存时须已同步"
    );
    assert!(report.any(), "主机与客户端原本不同，应报告有同步");

    // 端口与加密
    assert_eq!(back.port_mode, hermitix_core::PortMode::Fixed);
    assert_eq!(
        back.cipher_choice,
        hermitix_core::CipherChoice::ChaCha20Poly1305
    );
}

/// 双端键在 JSON 里**物理分离**（R2 的承诺）：不是同一组字段被读两次，
/// 而是两个独立顶层键。这是「同时作服务端与客户端不打架」的根。
#[test]
fn config_json_has_physically_separate_dual_keys() {
    let _home = TestHome::new();
    let mut cfg = hermitix_core::Config::default();
    cfg.host_display.profile.fps = Some(60);
    cfg.client_display.profile.fps = Some(30);
    // 有意不做同步，验证两个键能各自独立存在
    cfg.save().expect("写盘");

    let text = std::fs::read_to_string(hermitix_core::Config::path()).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    // 两个键都必须存在且是独立对象
    assert!(v.get("host_display").is_some(), "缺 host_display 键");
    assert!(v.get("client_display").is_some(), "缺 client_display 键");
    assert!(
        v["host_display"].get("profile").is_some(),
        "host_display 下应有 profile"
    );
    assert!(
        v["client_display"].get("profile").is_some(),
        "client_display 下应有 profile"
    );
    // 各自的值必须独立（没被互相覆盖）
    assert_eq!(v["host_display"]["profile"]["fps"], 60);
    assert_eq!(v["client_display"]["profile"]["fps"], 30);
    // port_mode / cipher_choice 也应是顶层独立键
    assert_eq!(v["port_mode"], "auto");
    assert_eq!(v["cipher_choice"], "auto");
}

/// 旧配置读入后新字段必须是默认值（向后兼容），且不得清空用户既有设置。
#[test]
fn legacy_config_file_keeps_old_fields_and_defaults_new_ones() {
    let _home = TestHome::new();
    let path = hermitix_core::Config::path();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // 一份「升级前」的配置：只有旧字段，没有任何 v0.14.0 新键。
    let legacy = r#"{
            "device_name": "old-box",
            "port": 48010,
            "role": "Dual",
            "fps": 20,
            "jpeg_quality": 72,
            "capture_monitor": 0
        }"#;
    std::fs::write(&path, legacy).unwrap();

    let cfg = hermitix_core::Config::load();
    // 旧字段必须原样保留
    assert_eq!(cfg.device_name, "old-box", "旧配置的设备名不得丢");
    assert_eq!(cfg.fps, 20, "旧配置的 fps 不得丢");
    assert_eq!(cfg.jpeg_quality, 72);
    // 新字段必须是默认值
    assert_eq!(cfg.host_display, hermitix_core::HostDisplay::default());
    assert_eq!(cfg.client_display, hermitix_core::ClientDisplay::default());
    assert_eq!(cfg.port_mode, hermitix_core::PortMode::Auto);
    assert_eq!(cfg.cipher_choice, hermitix_core::CipherChoice::Auto);
    // 同步一份默认配置不应产生变化
    let mut c2 = cfg.clone();
    let r = c2.sync_display_profiles(hermitix_core::SyncSource::Host);
    assert!(!r.any());
}

/// 落回契约：四种取帧结果里，只有「真有帧」才继续，其余一律落回。
///
/// 这是锁屏捕获链路的核心安全属性（详见 vdd_frame_or_fallback 的文档）。
/// 若 `Err(_) => None` 哪天被改成传播错误，编译仍会过，
/// 但一次通道抖动就会让整个采集失败——本测试就是防这个。
#[test]
fn vdd_fallback_contract_never_propagates_error() {
    use crate::vdd_channel::{VddError, VddFrame};

    // 1) 真拿到帧 → 继续用它。
    let frame = VddFrame {
        rgba: vec![1, 2, 3, 4],
        width: 2,
        height: 1,
        frame_counter: 42,
    };
    let got = vdd_frame_or_fallback(Ok(Some(frame)));
    assert_eq!(got.map(|f| f.frame_counter), Some(42));

    // 2) 通道未就绪（本次没有新帧）→ 落回，不 panic。
    assert!(vdd_frame_or_fallback(Ok(None)).is_none());

    // 3) 设备重建 → 落回。下次调用会重新 discover，本次不抛错。
    let reinit = VddError::Reinit("通道代际 1→2".into());
    assert!(vdd_frame_or_fallback(Err(reinit)).is_none());

    // 4) 真实错误（无驱动/无权限）→ 同样落回，不把原因透传给采集循环。
    let fatal = VddError::Fatal("staging 纹理创建失败".into());
    assert!(vdd_frame_or_fallback(Err(fatal)).is_none());
}
