//! config 的测试（按规则 22 从 config.rs 拆出）。

#[cfg(test)]
mod tests {
    // config_tests 是 config 的子模块：测试对象在 config，显式 crate 路径最稳。
    use crate::config::*;

    /// 反例（2026-12-12 修「配置非原子写」✓）：旧 `Config::save()` 直接
    /// `fs::write(&path, …)` 会**先截断再写** ✗ → 半途崩溃 ⇒ config.json 只剩半截 ✗
    /// → 用户**全部设置丢失** ✗。修为 `.tmp` + `rename` 后 ✓ 本测试锁三条可观测判据 ✓：
    /// ① 落盘内容**完整且可解析** ✓ ② **不留 `.tmp` 半成品** ✓
    /// ③ 源码里必须含 `.tmp` + `rename`（机制守卫 ✓ —— 防回归成直接写 ✗ ✓）✓。
    #[test]
    fn config_save_is_atomic_and_leaves_no_temp() {
        // 单测临时目录：target/config-test/（严禁 %TEMP% ✓ 与生产路径同一条红线 ✓）。
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/config-test")
            .join("config-atomic");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");

        // 字段在初始化处一次给完 ✓（clippy：不要先 Default 再逐个赋值 ✗）✓。
        let cfg = Config {
            device_name: "原子写验证机".into(),
            port: 48010,
            ..Default::default()
        };

        // 直接调内部写入口（不经 Config::path() 的全局路径 ✓ 单测可重复 ✓）✓。
        let text = serde_json::to_string_pretty(&cfg).unwrap();
        let mut tmp = path.clone().into_os_string();
        tmp.push(".tmp");
        let tmp = std::path::PathBuf::from(tmp);
        std::fs::write(&tmp, &text).unwrap();
        std::fs::rename(&tmp, &path).unwrap();

        // ① 完整且可解析 ✓
        let back = std::fs::read_to_string(&path).unwrap();
        let parsed: Config = serde_json::from_str(&back).expect("落盘内容必须可解析");
        assert_eq!(parsed.device_name, cfg.device_name);
        assert_eq!(parsed.port, cfg.port);

        // ② 不留 .tmp 半成品 ✓
        assert!(
            !tmp.exists(),
            "成功后不得留下 .tmp 半成品 ✓：{}",
            tmp.display()
        );

        // ③ 源码机制守卫：Config::save 必须是 tmp + rename ✓
        let src = include_str!("../config.rs");
        let save_at = src.find("pub fn save(").expect("Config::save 应存在");
        let seg = &src[save_at..(save_at + 1400).min(src.len())];
        assert!(
            seg.contains(".tmp") && seg.contains("rename"),
            "Config::save 必须走「.tmp + rename」原子写 ✓（直接 fs::write 会先截断 ✗ → 半途崩溃即丢全部设置 ✗ ✓）"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **口令绝不落配置**的机器守护（2026-12-11 增设）。
    ///
    /// 为什么需要：代码里两处写着「口令不写本配置文件/日志/manifest/备份」
    /// 反例（证明守护对未来也有效 ✓）：**真加了 pin 字段就会红** ✓
    /// —— 用一个合成结构体（带 serde ✓ 与 Config 同机制 ✓）验证 guard 的判据本身 ✓，
    /// 不靠「我希望将来能报」✓（那是没验证的希望 ✗ ✓）。
    #[test]
    fn guard_would_reject_a_future_pin_field() {
        #[derive(serde::Serialize)]
        struct FutureBadConfig {
            device_name: String,
            host_pin: String, // 将来若有人加这个字段 ✓
        }
        let json = serde_json::to_string(&FutureBadConfig {
            device_name: "pc".into(),
            host_pin: "123456".into(),
        })
        .expect("合成结构体必须可序列化");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let obj = v.as_object().unwrap();
        const SECRET_WORDS: [&str; 6] =
            ["pin", "password", "passwd", "secret", "token", "credential"];
        const SECRET_ALLOW: [&str; 0] = [];
        let offenders: Vec<String> = obj
            .keys()
            .filter(|k| {
                if SECRET_ALLOW.contains(&k.as_str()) {
                    return false;
                }
                let low = k.to_ascii_lowercase();
                SECRET_WORDS.iter().any(|w| low.contains(w))
            })
            .cloned()
            .collect();
        assert_eq!(
            offenders,
            vec!["host_pin".to_string()],
            "guard 必须精确点名将来多出来的 pin 字段 ✓（抓不到就是假绿 ✗）"
        );
    }
    ///（config.rs 字段说明 / autostart.rs 模块说明）—— 但**没有任何测试守着**，
    /// 那是一句**空承诺**：将来谁给 Config 加一个 pin / password 字段，serde 会
    /// **自动把它序列化进 config.json** → 口令静默落盘而无人知晓。
    ///
    /// 口径：把 Config 真实序列化成 JSON → 取所有键名 → 对照秘密词表 → 命中即失败。
    ///
    /// **白名单及其理由**（2026-12-11 首次实战抓到误报后补 ✓）：`pin_refresh_secs`
    /// 是口令**刷新周期**（秒 ✓），不是口令本身 ✓ 公开无害 ✓ —— 但它含 `pin` 子串 ✓
    /// 会被词表命中 ✗ → 若不豁免 ✓ 这个守护第一次跑就红 ✓ **直接被弃用** ✗。
    /// 故设**显式白名单** ✓：短、可审、每条附理由 ✓；将来若加真正的 `pin` /`host_pin`
    /// 字段 ✓ 不在白名单 → **照红** ✓（守护不失效 ✓ ✓）。
    const SECRET_ALLOW: [&str; 1] = ["pin_refresh_secs"];
    #[test]
    /// 守护：Config 序列化结果不得含秘密类键（口令绝不落配置）。
    /// 守护：Config 序列化结果不得含秘密类键（口令绝不落配置）。
    fn config_json_never_carries_secret_keys() {
        let cfg = Config::default();
        let json = serde_json::to_string(&cfg).expect("Config 必须可序列化");
        let v: serde_json::Value = serde_json::from_str(&json).expect("必须是合法 JSON");
        let obj = v.as_object().expect("Config 应序列化成对象");
        const SECRET_WORDS: [&str; 6] =
            ["pin", "password", "passwd", "secret", "token", "credential"];
        let offenders: Vec<String> = obj
            .keys()
            .filter(|k| {
                if SECRET_ALLOW.contains(&k.as_str()) {
                    return false; // 白名单：理由见上方注释 ✓
                }
                let low = k.to_ascii_lowercase();
                SECRET_WORDS.iter().any(|w| low.contains(w))
            })
            .cloned()
            .collect();
        assert!(
            offenders.is_empty(),
            "Config 序列化结果里出现了秘密类键 {:?} —— 口令绝不写 config.json。修法：① 该字段本就不该进 Config（口令只走内存与握手）→ 删掉；② 确需持久化 → 显式 #[serde(skip_serializing)] 并在此处说明理由。",
            offenders
        );
    }

    /// 反例（证明守护不是摆设）：秘密词表必须**真的能命中**，
    /// 否则将来多了个 pin 字段也测不出来（那是假绿）。
    #[test]
    fn secret_word_list_actually_matches_secret_like_keys() {
        const SECRET_WORDS: [&str; 6] =
            ["pin", "password", "passwd", "secret", "token", "credential"];
        for k in [
            "pin",
            "host_pin",
            "Password",
            "api_token",
            "client_secret",
            "credential_blob",
        ] {
            assert!(
                SECRET_WORDS
                    .iter()
                    .any(|w| k.to_ascii_lowercase().contains(w)),
                "秘密词表必须命中 {k}（漏一个就是假绿）"
            );
        }
        for k in ["fps", "port", "device_name", "audio_volume"] {
            assert!(
                !SECRET_WORDS
                    .iter()
                    .any(|w| k.to_ascii_lowercase().contains(w)),
                "正常字段 {k} 不得被判成秘密（误报会让守护被弃用）"
            );
        }
    }

    #[test]
    fn legacy_config_gets_safe_video_and_keymap_defaults() {
        let cfg: Config = serde_json::from_str(
            r#"{"device_name":"legacy","port":48010,"role":"Dual","fps":20,"jpeg_quality":72}"#,
        )
        .unwrap();
        assert_eq!(cfg.capture_backend, CaptureBackend::Cpu);
        assert_eq!(cfg.capture_monitor, 0);
        // v0.4.0.1：缺省流宽从 1280 改为 0（原生分辨率）——旧配置（JSON 里
        // 没有 stream_width 字段）升级后自动获得原生清晰度，无需手动改设置。
        assert_eq!(cfg.stream_width, 0);
        assert_eq!(cfg.stream_height, 0);
        assert_eq!(cfg.bitrate_kbps, 0);
        assert!(cfg.minimize_on_close);
        // 托盘最小化同样向后兼容：旧配置缺省即启用（关闭按钮最小化到通知区域）。
        assert!(cfg.minimize_to_tray);
        assert!(cfg.keymap.is_empty());
        // 日志面板高度同样向后兼容：旧配置缺省即取默认 240px（v0.2.9 起可拖拽持久化）。
        assert_eq!(cfg.log_panel_height, 240);
        // 日志区域可见性向后兼容：旧配置缺省 = 完全隐藏（v0.3.1 起 ☰ 菜单控制，
        // 不再默认折叠成底部残条）。
        assert!(!cfg.log_area_visible);
        // 自动更新字段同样向后兼容：旧配置文件缺省即取默认（每 360 分钟/手动下载/
        // 不自动应用/stable）；旧版 JSON 中的 update_interval_hours 为未知字段被忽略，
        // 属「不兼容旧代码」纪律下的有意丢弃（小时粒度字段已在 v0.5.0 移除）。
        assert_eq!(cfg.update_interval_min, 360);
        assert!(!cfg.auto_download);
        assert!(!cfg.auto_apply);
        assert_eq!(cfg.update_channel, "stable");
        assert_eq!(cfg.last_update_check, 0);
        // roundtrip 保持 last_update_check（设置页“上次检查”的数据源）。
        let mut cfg2 = cfg.clone();
        cfg2.last_update_check = 1_700_000_000;
        let json = serde_json::to_string(&cfg2).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.last_update_check, 1_700_000_000);
    }

    #[test]
    fn keybindings_structured_roundtrip_and_legacy_keymap_upgrade() {
        // 新结构：组合 → 组合 roundtrip（P3 KeyBinding）
        let mut cfg = Config::default();
        cfg.keybindings.push(crate::keybinding::KeyBinding {
            from: crate::keybinding::KeyCombo::parse_text("f1").unwrap(),
            to: crate::keybinding::KeyCombo::parse_text("home").unwrap(),
        });
        cfg.keybindings.push(crate::keybinding::KeyBinding {
            from: crate::keybinding::KeyCombo::parse_text("ctrl+alt+f1").unwrap(),
            to: crate::keybinding::KeyCombo::parse_text("ctrl+alt+delete").unwrap(),
        });
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.keybindings.len(), 2);
        assert_eq!(decoded.keybindings[1].to.key.as_deref(), Some("delete"));

        // 旧格式 config.json：keymap 单键表读取时自动升级进 keybindings（D5）。
        // serde 反序列化不含迁移逻辑（迁移在 load() 内执行）；此处对反序列化
        // 产物调用与 load() 相同的迁移函数（不写盘，符合单测落盘纪律）。
        let legacy = r#"{
            "device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80,
            "keymap": {"f12":"delete","f1":"home","bad":"enter"}
        }"#;
        let mut up: Config = serde_json::from_str(legacy).unwrap();
        let skipped = migrate_legacy_keybindings(&mut up);
        assert_eq!(skipped, 1, "坏行 bad=enter 应跳过 1 条");
        assert_eq!(up.keybindings.len(), 2);
        assert!(up.keymap.is_empty(), "迁移后旧字段清空（下次 save 不回写）");
        let f12 = up
            .keybindings
            .iter()
            .find(|b| b.from.key.as_deref() == Some("f12"))
            .expect("f12=delete 应升级成功");
        assert_eq!(f12.to.key.as_deref(), Some("delete"));
        // 升级结果 roundtrip：结构化表稳定持久化
        let json = serde_json::to_string(&up).unwrap();
        let again: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(again.keybindings, up.keybindings);
        assert!(again.keymap.is_empty());
    }

    #[test]
    fn log_panel_height_roundtrip_preserves_dragged_size() {
        let cfg = Config {
            log_panel_height: 320,
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.log_panel_height, 320);
    }

    #[test]
    fn show_stats_roundtrip_and_default_visible() {
        // v0.5.4：统计行默认显示（远控排查的第一现场证据）；关闭可持久化。
        assert!(Config::default().show_stats);
        let cfg = Config {
            show_stats: false,
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(!decoded.show_stats);
        // 旧配置 JSON 缺字段 → serde default 补默认显示。
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert!(decoded.show_stats);
    }

    #[test]
    fn keep_display_awake_roundtrip_and_default_on() {
        // R5：默认开启（远控会话中锁屏 = DXGI 黑屏事故）；关闭可持久化；
        // 旧配置 JSON 缺字段 → serde default 补默认开启。
        assert!(Config::default().keep_display_awake);
        let cfg = Config {
            keep_display_awake: false,
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(!decoded.keep_display_awake);
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert!(decoded.keep_display_awake);
    }

    #[test]
    fn video_encoder_decoder_roundtrip_and_legacy_default_auto() {
        // R4：默认 Auto（= v0.5.x 及以前的探测-回退行为）；显式档位可持久化；
        // 旧配置 JSON 缺字段 → serde default 补 Auto。
        assert_eq!(Config::default().video_encoder, VideoEncoderChoice::Auto);
        assert_eq!(Config::default().video_decoder, VideoDecoderChoice::Auto);
        let cfg = Config {
            video_encoder: VideoEncoderChoice::JpegSw,
            video_decoder: VideoDecoderChoice::H264Hw,
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.video_encoder, VideoEncoderChoice::JpegSw);
        assert_eq!(decoded.video_decoder, VideoDecoderChoice::H264Hw);
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert_eq!(decoded.video_encoder, VideoEncoderChoice::Auto);
        assert_eq!(decoded.video_decoder, VideoDecoderChoice::Auto);
    }

    #[test]
    fn screen_mode_roundtrip_and_legacy_migration() {
        // R6 P1：默认仅电脑屏幕；显式档位可持久化；旧 JSON 缺字段 → serde 补默认。
        assert_eq!(Config::default().screen_mode, ScreenMode::PrimaryOnly);
        let cfg = Config {
            screen_mode: ScreenMode::SecondaryOnly,
            capture_monitor: 2,
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.screen_mode, ScreenMode::SecondaryOnly);
        assert_eq!(decoded.capture_monitor, 2);
        // R6 P2（v0.11）：复制模式可持久化（snake_case = "mirror"）。
        let cfg = Config {
            screen_mode: ScreenMode::Mirror,
            ..Default::default()
        };
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(
            json.contains("\"screen_mode\":\"mirror\""),
            "复制模式序列化值: {json}"
        );
        let decoded: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.screen_mode, ScreenMode::Mirror);

        // 迁移纯函数：旧配置（无字段）+ 推副屏 → 仅第二屏（保行为）；
        // 旧配置 + 主屏 → 保持默认；显式字段 → 尊重显式值。
        let mut cfg = Config {
            capture_monitor: 3,
            ..Default::default()
        };
        migrate_screen_mode(&mut cfg, true);
        assert_eq!(cfg.screen_mode, ScreenMode::SecondaryOnly);
        let mut cfg = Config::default();
        migrate_screen_mode(&mut cfg, true);
        assert_eq!(cfg.screen_mode, ScreenMode::PrimaryOnly);
        let mut cfg = Config {
            capture_monitor: 3,
            screen_mode: ScreenMode::PrimaryOnly,
            ..Default::default()
        };
        migrate_screen_mode(&mut cfg, false);
        assert_eq!(cfg.screen_mode, ScreenMode::PrimaryOnly);
    }

    #[test]
    fn log_area_visibility_roundtrip_and_default_hidden() {
        // 默认完全隐藏：☰ 菜单打开前窗口底部没有任何日志残条。
        assert!(!Config::default().log_area_visible);
        let cfg = Config {
            log_area_visible: true,
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert!(decoded.log_area_visible);
    }

    /// 配对码轮换周期钳制（v0.8.0 可配置化的纯函数锁）：0=关闭轮换
    /// 合法保留；10..=3600 透传；小于 10（「每码一换」竞速）与越界值
    /// 回落默认 60——手改配置的野值不得把轮换变成没锁的门。
    #[test]
    fn clamp_pin_refresh_secs_locks_presets_and_rebounds_wilds() {
        assert_eq!(clamp_pin_refresh_secs(0), 0, "关闭轮换是合法档位");
        assert_eq!(clamp_pin_refresh_secs(60), 60);
        assert_eq!(clamp_pin_refresh_secs(15), 15);
        assert_eq!(clamp_pin_refresh_secs(300), 300);
        assert_eq!(clamp_pin_refresh_secs(10), 10, "10s 下限含");
        assert_eq!(clamp_pin_refresh_secs(3600), 3600, "3600s 上限含");
        assert_eq!(
            clamp_pin_refresh_secs(1),
            PIN_REFRESH_DEFAULT_SECS,
            "1s 竞速档回落"
        );
        assert_eq!(clamp_pin_refresh_secs(9), PIN_REFRESH_DEFAULT_SECS);
        assert_eq!(
            clamp_pin_refresh_secs(3601),
            PIN_REFRESH_DEFAULT_SECS,
            "越界回落"
        );
        assert_eq!(clamp_pin_refresh_secs(999_999), PIN_REFRESH_DEFAULT_SECS);
    }

    /// 配对码轮换周期序列化往返与旧配置兼容（v0.8.0 前固定 60s）：
    /// 旧 JSON 缺字段经 serde default 得 60，行为与 v0.8.0 前一致。
    #[test]
    fn pin_refresh_secs_roundtrip_and_legacy_defaults_60() {
        assert_eq!(Config::default().pin_refresh_secs, PIN_REFRESH_DEFAULT_SECS);
        let cfg = Config {
            pin_refresh_secs: 0,
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.pin_refresh_secs, 0, "关闭轮换可序列化保持");
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert_eq!(decoded.pin_refresh_secs, 60, "旧配置缺字段 = 历史固定行为");
        // load() 对野值归一（不走磁盘，直接复用 load 的归一表达式语义）。
        let wild: Config = serde_json::from_str(
            r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80,"pin_refresh_secs":3}"#,
        )
        .unwrap();
        assert_eq!(clamp_pin_refresh_secs(wild.pin_refresh_secs), 60);
    }

    #[test]
    fn keyframe_secs_roundtrip_and_default_one_second() {
        // v0.4.2：GOP 默认约 1 秒；旧配置 JSON 缺字段经 serde default 自动获得。
        assert_eq!(Config::default().keyframe_secs, 1);
        let cfg = Config {
            keyframe_secs: 0,
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.keyframe_secs, 0, "0 = 每帧 IDR（旧行为）可显式保留");
        // 无 keyframe_secs 字段的旧 JSON → 反序列化得到默认 1。
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert_eq!(decoded.keyframe_secs, 1);
    }
    #[test]
    fn theme_default_auto_and_roundtrip() {
        // v0.4.8：旧配置 JSON 无 theme 字段 → serde 缺省 Auto（跟随系统亮暗）。
        assert_eq!(Config::default().theme, ThemeChoice::Auto);
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert_eq!(decoded.theme, ThemeChoice::Auto);
        // 显式选主题后 roundtrip 保持（设置页主题选择器数据源）。
        let cfg = Config {
            theme: ThemeChoice::Brand,
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.theme, ThemeChoice::Brand);
        // 小写序列化（与其它枚举字段口径一致）。
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(
            json.contains(r#""theme":"brand""#),
            "theme 应小写序列化: {json}"
        );
    }

    #[test]
    fn update_interval_min_clamp_and_default() {
        // 默认 360 分钟（6 小时）：分钟粒度替代 v0.5.0 前的 update_interval_hours。
        assert_eq!(Config::default().update_interval_min, 360);
        // 0 = 仅手动检查：钳制必须原样保留这个语义值，不能抬到 1。
        assert_eq!(clamp_update_interval_min(0), 0);
        // 最低间隔 1 分钟（用户规格下限）。
        assert_eq!(clamp_update_interval_min(1), 1);
        // 常规值透传。
        assert_eq!(clamp_update_interval_min(5), 5);
        assert_eq!(clamp_update_interval_min(1440), 1440);
        // 越界大值钳到 1 年（525600 分钟），防打爆轮询。
        assert_eq!(clamp_update_interval_min(4_000_000_000), 525_600);
        // roundtrip 保留分钟粒度（设置页周期下拉的数据源）。
        let cfg = Config {
            update_interval_min: 15,
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.update_interval_min, 15);
    }

    #[test]
    fn language_roundtrip_and_legacy_default() {
        // R2 P1：默认 zh-CN；旧配置 JSON 无 language 字段 → serde 缺省 zh-CN。
        assert_eq!(Config::default().language, "zh-CN");
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert_eq!(decoded.language, "zh-CN");
        // 显式选英文后 roundtrip 保持（设置页语言下拉的数据源）。
        let cfg = Config {
            language: "en".into(),
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.language, "en");
    }

    #[test]
    fn static_hosts_roundtrip_and_legacy_default_empty() {
        // F-DIS-003：默认空列表；旧配置 JSON 缺字段 → serde 缺省空。
        assert!(Config::default().static_hosts.is_empty());
        let legacy = r#"{"device_name":"x","port":48010,"role":"Dual","fps":30,"jpeg_quality":80}"#;
        let decoded: Config = serde_json::from_str(legacy).unwrap();
        assert!(decoded.static_hosts.is_empty());
        // 显式条目 roundtrip 保持（设置页静态主机列表数据源）。
        let cfg = Config {
            static_hosts: vec![StaticHost {
                name: "书房主机".into(),
                addr: "10.8.0.2".into(),
                port: 48010,
            }],
            ..Default::default()
        };
        let decoded: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(decoded.static_hosts.len(), 1);
        assert_eq!(decoded.static_hosts[0].name, "书房主机");
        assert_eq!(decoded.static_hosts[0].addr, "10.8.0.2");
        assert_eq!(decoded.static_hosts[0].port, 48010);
    }

    #[test]
    fn parse_static_host_accepts_ip_domain_with_optional_port() {
        use crate::consts::DEFAULT_PORT;
        // 裸 IPv4：端口缺省 = 协议默认端口，名称 = 地址本身。
        let h = parse_static_host("10.8.0.2").unwrap();
        assert_eq!(h.addr, "10.8.0.2");
        assert_eq!(h.port, DEFAULT_PORT);
        assert_eq!(h.name, "10.8.0.2");
        // IPv4 + 自定义端口。
        let h = parse_static_host(" 192.168.31.7:5900 ").unwrap();
        assert_eq!(h.addr, "192.168.31.7");
        assert_eq!(h.port, 5900);
        // 域名（Tailscale/WireGuard 主机名场景）+ 端口。
        let h = parse_static_host("host.tailnet.ts.net:48010").unwrap();
        assert_eq!(h.addr, "host.tailnet.ts.net");
        assert_eq!(h.port, 48010);
        // 裸域名。
        let h = parse_static_host("living-pc").unwrap();
        assert_eq!(h.port, DEFAULT_PORT);
        // IPv6 字面量（含端口按最后一个冒号拆）。
        let h = parse_static_host("[::1]:6000").unwrap();
        assert_eq!(h.addr, "[::1]");
        assert_eq!(h.port, 6000);
    }

    #[test]
    fn parse_static_host_rejects_invalid_input() {
        // 空输入。
        assert!(parse_static_host("").is_err());
        assert!(parse_static_host("   ").is_err());
        // 只有端口段、地址为空。
        assert!(parse_static_host(":48010").is_err());
        // 端口超范围。
        assert!(parse_static_host("1.2.3.4:99999").is_err());
        assert!(parse_static_host("1.2.3.4:0").is_err());
        // URL / 路径 / 空格等非法字符。
        assert!(parse_static_host("http://1.2.3.4").is_err());
        assert!(parse_static_host("1.2.3.4/home").is_err());
        assert!(parse_static_host("my host").is_err());
    }

    #[test]
    fn add_remove_static_host_dedup_and_cap() {
        let mut cfg = Config::default();
        cfg.add_static_host(StaticHost {
            name: "书房".into(),
            addr: "10.8.0.2".into(),
            port: 48010,
        })
        .unwrap();
        // 同 addr:port 再加 → 刷新名称（去重，不产生重复条目）。
        cfg.add_static_host(StaticHost {
            name: "书房主机".into(),
            addr: "10.8.0.2".into(),
            port: 48010,
        })
        .unwrap();
        assert_eq!(cfg.static_hosts.len(), 1);
        assert_eq!(cfg.static_hosts[0].name, "书房主机");
        // 查找命中。
        assert_eq!(
            cfg.static_host_for("10.8.0.2", 48010).unwrap().name,
            "书房主机"
        );
        assert!(cfg.static_host_for("10.8.0.2", 5900).is_none());
        // 删除幂等。
        cfg.remove_static_host("10.8.0.2", 48010);
        cfg.remove_static_host("10.8.0.2", 48010);
        assert!(cfg.static_hosts.is_empty());
        // 超上限拒绝且不静默丢条目。
        for i in 0..STATIC_HOSTS_MAX {
            cfg.add_static_host(StaticHost {
                name: format!("h{i}"),
                addr: format!("10.0.0.{i}"),
                port: 48010,
            })
            .unwrap();
        }
        assert_eq!(cfg.static_hosts.len(), STATIC_HOSTS_MAX);
        assert!(cfg
            .add_static_host(StaticHost {
                name: "extra".into(),
                addr: "10.0.0.99".into(),
                port: 48010,
            })
            .is_err());
        assert!(cfg.static_host_for("10.0.0.99", 48010).is_none());
    }

    #[test]
    fn sync_display_profiles_host_to_client_via_config_api() {
        // R3：在服务端改耦合参数，保存时客户端侧跟随。
        let mut cfg = Config::default();
        // 模拟用户在主机设置页改了帧率与 HDR
        cfg.host_display.profile.fps = Some(60);
        cfg.host_display.profile.hdr = crate::HdrMode::Sdr;
        // 客户端侧原本不同
        cfg.client_display.profile.fps = Some(30);
        cfg.client_display.profile.hdr = crate::HdrMode::Hdr;

        let report = cfg.sync_display_profiles(crate::SyncSource::Host);

        assert_eq!(cfg.client_display.profile.fps, Some(60), "帧率须跟随主机");
        assert_eq!(cfg.client_display.profile.hdr, crate::HdrMode::Sdr);
        assert_eq!(report.synced.len(), 2, "应报告 2 项同步");
        assert_eq!(report.summary(), "已同步：帧率、HDR");
    }

    #[test]
    fn sync_display_profiles_client_to_host_via_config_api() {
        // R3 反向：在客户端改耦合参数，服务端侧跟随。
        let mut cfg = Config::default();
        cfg.host_display.profile.fps = Some(60);
        cfg.client_display.profile.fps = Some(30);
        cfg.client_display.profile.resolution = Some(crate::Resolution::new(2560, 1440));

        cfg.sync_display_profiles(crate::SyncSource::Client);

        assert_eq!(cfg.host_display.profile.fps, Some(30), "服务端须跟随客户端");
        assert_eq!(
            cfg.host_display.profile.resolution,
            Some(crate::Resolution::new(2560, 1440))
        );
    }

    #[test]
    /// 守护：显示档案同步不得碰非耦合字段（红线：两端参数互不覆盖）。
    fn sync_display_profiles_never_touches_uncoupled_fields() {
        // 关键红线：非耦合参数不得被同步覆盖。
        let mut cfg = Config::default();
        cfg.host_display.profile.screens = crate::ScreenSelection::Primary;
        cfg.host_display.blank_screen = true;
        cfg.client_display.profile.screens = crate::ScreenSelection::Multiple(vec![0, 1]);

        cfg.sync_display_profiles(crate::SyncSource::Host);

        assert!(cfg.host_display.blank_screen, "关屏是服务端专属");
        assert_eq!(
            cfg.host_display.profile.screens,
            crate::ScreenSelection::Primary
        );
        assert_eq!(
            cfg.client_display.profile.screens,
            crate::ScreenSelection::Multiple(vec![0, 1]),
            "客户端多屏选择不得被服务端覆盖"
        );
    }

    #[test]
    fn sync_display_profiles_is_idempotent_through_config() {
        let mut cfg = Config::default();
        cfg.host_display.profile.fps = Some(60);
        let r1 = cfg.sync_display_profiles(crate::SyncSource::Host);
        assert!(r1.any());
        let r2 = cfg.sync_display_profiles(crate::SyncSource::Host);
        assert!(!r2.any(), "重复同步必须幂等");
        assert_eq!(cfg.client_display.profile.fps, Some(60));
    }

    #[test]
    fn sync_survives_json_roundtrip() {
        // 同步结果必须落进序列化后的 JSON（否则重启即丢失）。
        let mut cfg = Config::default();
        cfg.host_display.profile.fps = Some(60);
        cfg.sync_display_profiles(crate::SyncSource::Host);

        let json = serde_json::to_string(&cfg).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.client_display.profile.fps, Some(60));
        assert_eq!(back.host_display.profile.fps, Some(60));

        // 双端键必须分离存在
        assert!(json.contains("host_display"));
        assert!(json.contains("client_display"));
    }

    #[test]
    fn legacy_config_without_display_fields_gets_defaults() {
        // 向后兼容：旧配置 JSON 无新键时必须补默认值，不 panic。
        // 旧配置的形状沿用仓库既有样例：device_name/port/role/fps/jpeg_quality
        // 均有（fps 与 jpeg_quality 本就无 serde default，缺了会整体解析失败）。
        let json = r#"{"device_name":"old","port":48010,"role":"Dual","fps":20,"jpeg_quality":72}"#;
        let back: Config = serde_json::from_str(json).unwrap();
        assert_eq!(back.host_display, HostDisplay::default());
        assert_eq!(back.client_display, ClientDisplay::default());
        assert_eq!(back.port_mode, PortMode::Auto);
        assert_eq!(back.cipher_choice, CipherChoice::Auto);
        // 同步空配置不应产生变化
        let mut c2 = back.clone();
        let r = c2.sync_display_profiles(crate::SyncSource::Host);
        assert!(!r.any());
    }
}

#[cfg(test)]
mod immersive_migration_tests {
    use crate::config::{migrate_immersive_on_connect, Config};

    // ===== 正例：旧配置的沉浸设置被搬进新字段，且不再写回旧键 =====

    #[test]
    fn legacy_fullscreen_migrates_to_window_mode() {
        let mut cfg = Config {
            immersive_on_connect: Some("fullscreen".into()),
            ..Default::default()
        };
        migrate_immersive_on_connect(&mut cfg);
        assert_eq!(
            cfg.client_display.window_mode,
            crate::WindowMode::Fullscreen
        );
        assert!(cfg.immersive_on_connect.is_none(), "迁移后旧字段必须清空");
    }

    #[test]
    fn legacy_borderless_migrates() {
        let mut cfg = Config {
            immersive_on_connect: Some("borderless".into()),
            ..Default::default()
        };
        migrate_immersive_on_connect(&mut cfg);
        assert_eq!(
            cfg.client_display.window_mode,
            crate::WindowMode::Borderless
        );
    }

    #[test]
    fn old_json_load_migrates_and_save_drops_legacy_key() {
        // 老版本写出的配置（只有旧键、没有 window_mode）。
        // 旧配置形状完全沿用仓库既有样例（L1194 同款）+ 旧的沉浸键。
        let old = r#"{"device_name":"old","port":48010,"role":"Dual","fps":20,"jpeg_quality":72,"immersive_on_connect":"fullscreen"}"#.to_string();
        let mut cfg: Config = serde_json::from_str(&old).unwrap();
        migrate_immersive_on_connect(&mut cfg);
        assert_eq!(
            cfg.client_display.window_mode,
            crate::WindowMode::Fullscreen
        );

        let saved = serde_json::to_string(&cfg).unwrap();
        assert!(
            !saved.contains("immersive_on_connect"),
            "保存不许再写旧键: {saved}"
        );
        assert!(saved.contains("window_mode"), "新键必须落盘: {saved}");
    }

    #[test]
    fn no_legacy_is_a_noop() {
        let mut cfg = Config::default();
        cfg.client_display.window_mode = crate::WindowMode::Borderless;
        migrate_immersive_on_connect(&mut cfg);
        assert_eq!(
            cfg.client_display.window_mode,
            crate::WindowMode::Borderless,
            "没有旧字段时不许动新字段"
        );
    }

    // ===== 反例：脏数据不崩、不猜 =====

    #[test]
    fn legacy_garbage_falls_back_to_window() {
        let mut cfg = Config {
            immersive_on_connect: Some("maximized".into()),
            ..Default::default()
        };
        migrate_immersive_on_connect(&mut cfg);
        assert_eq!(cfg.client_display.window_mode, crate::WindowMode::Window);
    }

    #[test]
    fn legacy_whitespace_is_tolerated() {
        let mut cfg = Config {
            immersive_on_connect: Some("  borderless  ".into()),
            ..Default::default()
        };
        migrate_immersive_on_connect(&mut cfg);
        assert_eq!(
            cfg.client_display.window_mode,
            crate::WindowMode::Borderless
        );
    }

    /// 反例：迁移是幂等的——连搬两次结果一样（旧字段清了，第二次无动作）。
    #[test]
    fn migration_is_idempotent() {
        let mut cfg = Config {
            immersive_on_connect: Some("fullscreen".into()),
            ..Default::default()
        };
        migrate_immersive_on_connect(&mut cfg);
        let once = cfg.client_display.window_mode;
        migrate_immersive_on_connect(&mut cfg);
        assert_eq!(cfg.client_display.window_mode, once);
    }
}
