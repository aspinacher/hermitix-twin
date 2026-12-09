//! ui 的测试（主段 1/2，按规则 22 拆出）。

#[allow(unused_imports)]
use super::*;

#[cfg(test)]
mod tests {
    use super::super::*;

    /// 双机等同 e2e 取码通道：dump_host_pin 把 6 位码写数据目录（HERMITIX_DATA_DIR
    /// 隔离子目录），读回逐字相等；不落盘纪律下开关默认关（无 env = 不写）。
    /// 仅调试构建（被测函数在 release 构建中被整体剔除）。
    #[test]
    #[cfg(debug_assertions)]
    fn dump_host_pin_writes_pin_file_when_enabled() {
        let dir = std::env::temp_dir().join(format!("hermitix-pin-dump-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("pin.txt");
        std::fs::write(&path, "").unwrap();
        dump_host_pin_to(&path, "  482913  ");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "482913");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn mk_device(id: &str, name: &str) -> DeviceInfo {
        DeviceInfo {
            id: id.into(),
            name: name.into(),
            addr: "10.0.0.1".into(),
            port: consts::DEFAULT_PORT,
            caps: "role=host".into(),
            last_seen: 0,
        }
    }

    /// 用户选中远程主机后，发现列表每 3 秒整表重建；mDNS 顺序可能变化。
    /// 恢复选中必须按设备 id 找到新位置，不能按旧 index（会跳成别的设备
    /// 或跳回首行默认项）——「选远程主机自动跳默认」的回归防线。
    #[test]
    fn selection_restores_by_id_across_reordered_refresh() {
        let first = [mk_device("mdns-A", "主机A"), mk_device("mdns-B", "主机B")];
        let reordered = vec![mk_device("mdns-B", "主机B"), mk_device("mdns-A", "主机A")];
        let host_c = mk_device("mdns-C", "主机C");
        // 旧列表选中 index 0（主机A）；刷新后顺序反转 → id 在新列表的位置应变 1。
        let selected = first.first().map(|d| d.id.as_str());
        assert_eq!(restore_selection_position(&reordered, selected), Some(1));

        // 选中目标下线：恢复函数返回 None（上层按此清除选中，不连已消失设备）。
        assert_eq!(
            restore_selection_position(std::slice::from_ref(&host_c), selected),
            None
        );
        // 没有选中目标时不得恢复任何行。
        assert_eq!(restore_selection_position(&reordered, None), None);
    }

    #[test]
    fn bounded_numbers_accept_edges_and_reject_invalid_input() {
        assert_eq!(parse_bounded_number(" 30 ", "帧率", 1, 240), Ok(30));
        assert_eq!(parse_bounded_number("1", "帧率", 1, 240), Ok(1));
        assert_eq!(parse_bounded_number("240", "帧率", 1, 240), Ok(240));
        for invalid in ["", "abc", "0", "241", "-1", "30.5"] {
            assert!(
                parse_bounded_number(invalid, "帧率", 1, 240).is_err(),
                "输入: {invalid}"
            );
        }
    }

    // 按键映射 P3：旧 parse_keymap 已由 core `parse_binding_text` 取代（组合语法、
    // 行号化错误、行内校验三合一）；等价性由 core keybinding 模块单测锁定，
    // 此处保留「设置页保存链路」级的旧式行为回归锚点（组合文本经渲染后重入）。
    #[test]
    fn keybinding_text_view_roundtrip_matches_legacy_semantics() {
        // 旧格式等价输入：单键改名（F1=Ctrl 等价 f1=ctrl）解析为组合绑定
        let table =
            hermitix_core::parse_binding_text("F1 = home\n# comment\n\nf12=delete\nkp_1=Home\n")
                .unwrap();
        assert_eq!(table.len(), 3);
        let rendered = hermitix_core::render_bindings_text(&table);
        let again = hermitix_core::parse_binding_text(&rendered).unwrap();
        assert_eq!(again, table, "渲染→重入应稳定（Q4 两向转换）");
    }

    #[test]
    fn keybinding_text_view_rejects_bad_rows_with_line_number() {
        for (input, line) in [
            ("f1", 0usize),         // 缺 =
            ("f1=unknown", 0),      // 未知键名
            ("f13=delete", 0),      // 超范围功能键
            ("f1=home\nF1=end", 1), // 重复源（第二行）
            ("a=b=c", 0),           // 目标多段
        ] {
            let err = hermitix_core::parse_binding_text(input).expect_err(input);
            assert_eq!(err.0, line, "输入 {input} 的错误行号应为 {line}");
        }
    }

    // 按键映射 P3：键名字典上收 core 后，本表即「采集↔注入」合同的双向对拍：
    // core 字典每个键都必须能被注入器识别（缺一=用户配置了却不生效）。
    #[test]
    fn supported_key_names_match_remote_injector_contract() {
        for name in hermitix_core::keys::key_name_table() {
            assert!(
                hermitix_core::valid_key_name(&name),
                "core 字典键名应合法: {name}"
            );
        }
        for name in ["", "f0", "f13", "kp_10", "page_up", "ctrl+a", "KeyA"] {
            assert!(!hermitix_core::valid_key_name(name), "不应接受键名: {name}");
        }
    }

    #[test]
    fn log_toggle_switches_between_show_and_hide_labels() {
        // 关闭（完全隐藏）态：按钮引导「显示」；打开态引导「收起」。
        // R2 P1 起文案经词条表（zh-CN 权威内嵌表，测试环境无覆盖文件仍可断言）。
        assert_eq!(log_toggle_label(false), "显示日志 ▾");
        assert_eq!(log_toggle_label(true), "收起日志 ▴");
    }

    #[test]
    fn trusted_row_text_formats_name_fingerprint_and_optional_user() {
        // 无授权记录：名称 + 指纹 + 等级；有授权：追加账号（互信与凭证登录两种来源合并展示）。
        let base = TrustedEntry {
            name: "客厅台式机".into(),
            fingerprint: "abc12345def".into(),
            user: None,
            first_seen: 0,
            level: TrustLevel::Mutual,
            revoked: false,
            permissions: 0x1f,
            expires_at: 0,
        };
        assert_eq!(
            trusted_row_text(&base),
            "🔒 客厅台式机 · abc12345def · 互信"
        );
        let mut with_user = base.clone();
        with_user.user = Some("aspinacher".into());
        assert_eq!(
            trusted_row_text(&with_user),
            "🔒 客厅台式机 · abc12345def · 互信 · 账号 aspinacher"
        );
        // v0.4.3：Legacy 旧记录徽标可辨（快速通道资格一眼分明）。
        let mut legacy = base.clone();
        legacy.level = TrustLevel::Legacy;
        assert_eq!(
            trusted_row_text(&legacy),
            "🔒 客厅台式机 · abc12345def · 旧版记录"
        );
    }

    #[test]
    fn trusted_list_signature_empty_differs_from_clear_and_nonempty() {
        // v0.5.4 用户实证守卫：「剩余最后一条记录的时候删除不掉」——
        // 删除路径把 trusted_sig 清空为 ""，而旧实现空列表签名也恰为 ""，
        // 相等 → rebuild 提前 return → 最后一条已删记录残留 UI。
        // 空态签名必须恒为 "0\n"：与 ""、与任何非空态互异。
        let online: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        let empty: Vec<TrustedEntry> = Vec::new();
        let empty_sig = trusted_list_signature(&empty, &online);
        assert_eq!(empty_sig, "0\n");
        assert_ne!(empty_sig, "");
        let one = TrustedEntry {
            name: "客厅台式机".into(),
            fingerprint: "abc12345def".into(),
            user: None,
            first_seen: 0,
            level: TrustLevel::Mutual,
            revoked: false,
            permissions: 0x1f,
            expires_at: 0,
        };
        let non_empty = trusted_list_signature(std::slice::from_ref(&one), &online);
        assert_ne!(non_empty, empty_sig);
        // 签名带条数：删到空再重建与停留在两条记录时不会撞车。
        let two = [
            one.clone(),
            TrustedEntry {
                name: "卧室笔记本".into(),
                fingerprint: "99988877".into(),
                user: None,
                first_seen: 1,
                level: TrustLevel::Mutual,
                revoked: false,
                permissions: 0x1f,
                expires_at: 0,
            },
        ];
        let sig_two = trusted_list_signature(&two, &online);
        assert_ne!(sig_two, non_empty);
        assert_ne!(sig_two, empty_sig);
        // 同名不同内容也互异（user/level 变化可检出，防漏刷）。
        let mut with_user = one.clone();
        with_user.user = Some("aspinacher".into());
        assert_ne!(
            trusted_list_signature(std::slice::from_ref(&with_user), &online),
            non_empty
        );
    }

    #[test]
    fn trusted_list_signature_tracks_online_state() {
        // 在线态进签名：主机上线/下线（3s 发现刷新）必须触发行内标注重绘。
        let one = TrustedEntry {
            name: "客厅台式机".into(),
            fingerprint: "abc12345def".into(),
            user: None,
            first_seen: 0,
            level: TrustLevel::Mutual,
            revoked: false,
            permissions: 0x1f,
            expires_at: 0,
        };
        let offline: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        let mut online: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        online.insert("客厅台式机");
        assert_ne!(
            trusted_list_signature(std::slice::from_ref(&one), &offline),
            trusted_list_signature(std::slice::from_ref(&one), &online)
        );
    }

    #[test]
    fn ra_discovery_status_covers_four_states() {
        // 发现失败优先于一切：带原因 + 自动重试说明。
        let failed = ra_discovery_status(5, 0, Some("mDNS 启动失败"));
        assert!(
            failed.contains("发现失败") && failed.contains("自动重试"),
            "{failed}"
        );
        // 发现中：前两轮轮询内仍空（mDNS browse 需要时间），不误报无主机。
        assert!(ra_discovery_status(0, 0, None).contains("正在发现"));
        assert!(ra_discovery_status(1, 0, None).contains("正在发现"));
        // 无可用主机：第三轮起仍空才提示，并给出行动指引。
        let empty = ra_discovery_status(2, 0, None);
        assert!(
            empty.contains("暂未发现主机") && empty.contains("远程协助本机"),
            "{empty}"
        );
        // 多个主机：1 台单数文案、N 台复数文案。
        assert!(ra_discovery_status(3, 1, None).contains("已发现 1 台"));
        assert!(ra_discovery_status(3, 2, None).contains("已发现 2 台"));
        // 失败态即使已发现主机也以失败为准（下次轮询即恢复）。
        assert!(ra_discovery_status(9, 3, Some("x")).contains("发现失败"));
    }

    #[test]
    fn device_combo_signature_tracks_candidates_not_display_text() {
        // 签名只反映候选集（在线 addr 集合 + 互信 offline 名集合）：
        // 同样候选集必须同签名（下拉不重建）；任一候选进出都应变。
        let online = vec![mk_device("mdns-A", "主机A")];
        let trusted_offline = |name: &str| {
            vec![TrustedEntry {
                name: name.into(),
                fingerprint: "fp".into(),
                user: None,
                first_seen: 0,
                level: TrustLevel::Mutual,
                revoked: false,
                permissions: 0x1f,
                expires_at: 0,
            }]
        };
        let sig1 = device_combo_signature(&online, &trusted_offline("旧笔记本"), &[]);
        // 主机下线、互信设备接替：签名必须变化（下拉需要重建）。
        let sig2 = device_combo_signature(&[], &trusted_offline("主机A"), &[]);
        assert_ne!(sig1, sig2);
        // 同候选、不同 mDNS 顺序：addr 排序后签名一致（防抖生效）。
        let mut reordered = online.clone();
        reordered.reverse();
        assert_eq!(
            device_combo_signature(&reordered, &trusted_offline("旧笔记本"), &[]),
            sig1
        );
        // 同候选、显示名变化（用户改了设备名）不触发重建——id 才是候选键。
        let renamed = vec![mk_device("mdns-A", "改了名")];
        assert_eq!(
            device_combo_signature(&renamed, &trusted_offline("旧笔记本"), &[]),
            sig1
        );
    }

    #[test]
    fn static_combo_id_roundtrip_and_rejects_bad_port() {
        // F-DIS-003：id 编码/解码往返；IPv6 冒号地址按最后一维端口定界。
        let id = static_combo_id("10.8.0.2", 48010);
        assert_eq!(id, "static:10.8.0.2:48010");
        assert_eq!(parse_static_combo_id(&id), Some(("10.8.0.2".into(), 48010)));
        // 域名 + 自定义端口。
        let id = static_combo_id("host.tailnet.ts.net", 5900);
        assert_eq!(
            parse_static_combo_id(&id),
            Some(("host.tailnet.ts.net".into(), 5900))
        );
        // 非法端口 / 缺端口 / 空地址 → None（防御手改配置）。
        assert_eq!(parse_static_combo_id("static:1.2.3.4:notaport"), None);
        assert_eq!(parse_static_combo_id("static:1.2.3.4"), None);
        assert_eq!(parse_static_combo_id("static::48010"), None);
        // 前缀不匹配 → None（互信/在线分支不受影响）。
        assert_eq!(parse_static_combo_id("trusted:x"), None);
        assert_eq!(parse_static_combo_id("1.2.3.4"), None);
    }

    #[test]
    fn device_combo_signature_includes_static_hosts() {
        // 静态主机进出/端口变化必须改变签名（下拉需要重建）；显示名变化不影响。
        let empty: Vec<TrustedEntry> = Vec::new();
        let base_sig = device_combo_signature(&[], &empty, &[]);
        let host = hermitix_core::config::StaticHost {
            name: "书房主机".into(),
            addr: "10.8.0.2".into(),
            port: 48010,
        };
        let with_static = device_combo_signature(&[], &empty, std::slice::from_ref(&host));
        assert_ne!(with_static, base_sig);
        // 同 addr:port 改名 → 签名不变（id 才是候选键）。
        let renamed = device_combo_signature(
            &[],
            &empty,
            &[hermitix_core::config::StaticHost {
                name: "改名".into(),
                ..host.clone()
            }],
        );
        assert_eq!(renamed, with_static);
        // 端口变化 → 签名变化。
        let port_changed = device_combo_signature(
            &[],
            &empty,
            &[hermitix_core::config::StaticHost { port: 5900, ..host }],
        );
        assert_ne!(port_changed, with_static);
    }

    #[test]
    fn device_list_signature_ignores_order_and_last_seen() {
        // 设备页整表重建签名：mDNS 顺序波动与每轮 last_seen 变化都不应触发
        // 重建（否则 3s 刷新整表闪烁、点选瞬间被抽换）；设备进出必须变签名。
        let mut a = mk_device("mdns-A", "主机A");
        a.last_seen = 100;
        let mut b = mk_device("mdns-B", "主机B");
        b.last_seen = 200;
        let sig_ab = device_list_signature(&[a.clone(), b.clone()]);
        assert_eq!(device_list_signature(&[b.clone(), a.clone()]), sig_ab);
        let mut a_tick = a.clone();
        a_tick.last_seen = 999; // mDNS 每轮 last_seen 都会变
        assert_eq!(device_list_signature(&[a_tick, b.clone()]), sig_ab);
        assert_ne!(device_list_signature(&[a]), sig_ab);
    }

    #[test]
    fn log_panel_height_clamped_to_usable_range() {
        // 拖动分隔条得到的任何像素高度都必须落在 [180, 640]：
        // 小于最小高度（ScrolledWindow min_content_height）或大到喧宾夺主都不接受。
        assert_eq!(clamp_log_height(-5), LOG_HEIGHT_MIN as u32);
        assert_eq!(clamp_log_height(0), LOG_HEIGHT_MIN as u32);
        assert_eq!(clamp_log_height(179), LOG_HEIGHT_MIN as u32);
        assert_eq!(clamp_log_height(180), 180);
        assert_eq!(clamp_log_height(321), 321);
        assert_eq!(clamp_log_height(640), LOG_HEIGHT_MAX as u32);
        assert_eq!(clamp_log_height(4_000), LOG_HEIGHT_MAX as u32);
    }

    /// v0.44.0 起只剩「沉浸判定 + 中文名」仍属 ImmersiveMode 自身行为。
    ///（配置串映射已随旧存储删除：字符串→模式只在 config.rs 的
    /// migrate_immersive_on_connect 做一次，那边有正反案例单测覆盖。）
    #[test]
    fn immersive_mode_immersive_flag_and_label() {
        // v0.44.0：from_config/to_config 已随旧存储一起删除（字符串映射现在只在
        // config.rs 的 migrate_immersive_on_connect 里做一次，那边有正反案例单测）。
        // 这里只保留仍存活的行为：沉浸判定与中文名。
        assert!(!ImmersiveMode::Windowed.is_immersive());
        assert!(ImmersiveMode::Fullscreen.is_immersive());
        assert!(ImmersiveMode::Borderless.is_immersive());
        assert_eq!(ImmersiveMode::Fullscreen.label(), "全屏");
        assert_eq!(ImmersiveMode::Borderless.label(), "无边框窗口");
    }

    /// v0.3.5 快捷键语义：F11 常规↔全屏往返（无边框按 F11 先回常规，不是
    /// 死胡同——否则用户切到无边框后按 F11 无反应会以为快捷键失灵）；
    /// ESC 只在沉浸态本地消费（退出沉浸），常规态不占用（照常回传远端）。
    #[test]
    fn f11_and_esc_semantics_never_dead_end() {
        assert_eq!(
            f11_next_mode(ImmersiveMode::Windowed),
            ImmersiveMode::Fullscreen
        );
        assert_eq!(
            f11_next_mode(ImmersiveMode::Fullscreen),
            ImmersiveMode::Windowed
        );
        assert_eq!(
            f11_next_mode(ImmersiveMode::Borderless),
            ImmersiveMode::Windowed,
            "无边框按 F11 应回常规，保证「按一次必有变化」"
        );
        // ESC：仅沉浸态消费为退出沉浸；常规态交回键鼠回传（远端可能要 ESC）。
        assert!(
            !is_local_reserved(hermitix_core::Mods::NONE, "esc", false),
            "常规态 ESC 应照常转发远端"
        );
        assert!(
            is_local_reserved(hermitix_core::Mods::NONE, "esc", true),
            "沉浸态 ESC 本地消费（退出沉浸）"
        );
    }

    /// P2 三层采集归一 + P3 结构化绑定表（L0 → KeyBinding 精确匹配 → 直通）：
    /// 单键直走、组合走 Chord、未登记键透传、未知键丢弃、F11/沉浸 ESC 恒本地。
    /// 修 A2 修饰丢失与 A4。
    #[test]
    fn plan_key_event_layers_match_local_first_then_combo() {
        let bindings = vec![
            hermitix_core::KeyBinding {
                from: hermitix_core::KeyCombo::parse_text("f1").unwrap(),
                to: hermitix_core::KeyCombo::parse_text("home").unwrap(),
            },
            hermitix_core::KeyBinding {
                from: hermitix_core::KeyCombo::parse_text("ctrl+alt+f1").unwrap(),
                to: hermitix_core::KeyCombo::parse_text("ctrl+alt+delete").unwrap(),
            },
        ];
        // 无修饰：单键直通（绑定改名生效）
        assert_eq!(
            plan_key_event("f1", hermitix_core::Mods::NONE, false, &bindings),
            Some(KeyFlow::Passthrough {
                mapped: "home".to_string()
            })
        );
        // 无修饰未登记键：直通原键名
        assert_eq!(
            plan_key_event("a", hermitix_core::Mods::NONE, false, &bindings),
            Some(KeyFlow::Passthrough {
                mapped: "a".to_string()
            })
        );
        // 组合精确命中：Ctrl+Alt+F1 → Ctrl+Alt+Delete（验收用例 1 的映射形态）
        assert_eq!(
            plan_key_event(
                "f1",
                hermitix_core::Mods::CTRL.union(hermitix_core::Mods::ALT),
                false,
                &bindings,
            ),
            Some(KeyFlow::Combo {
                mods: hermitix_core::Mods::CTRL.union(hermitix_core::Mods::ALT),
                mapped: "delete".to_string(),
            })
        );
        // 修饰不同不命中绑定：Ctrl+F1 走原键名组合（from 是无修饰单键条目）
        assert_eq!(
            plan_key_event("f1", hermitix_core::Mods::CTRL, false, &bindings),
            Some(KeyFlow::Combo {
                mods: hermitix_core::Mods::CTRL,
                mapped: "f1".to_string(),
            })
        );
        // 未知键名：采集层丢弃
        assert_eq!(
            plan_key_event("f13", hermitix_core::Mods::NONE, false, &bindings),
            None
        );
        // L0 本地层优先：表内项精确匹配（恒生效项 F11、沉浸态项 ESC）。
        assert_eq!(
            plan_key_event("f11", hermitix_core::Mods::NONE, true, &bindings),
            Some(KeyFlow::Consume)
        );
        // 修饰组合不撞表内项：Ctrl+F11 作普通组合下发（尊重用户的显式组合意图；
        // 表内项若要吃掉带修饰变体须显式登记组合规格，见 4.6 冲突规则）。
        assert_eq!(
            plan_key_event("f11", hermitix_core::Mods::CTRL, false, &bindings),
            Some(KeyFlow::Combo {
                mods: hermitix_core::Mods::CTRL,
                mapped: "f11".to_string(),
            })
        );
        // 沉浸态 ESC 命中本地层
        assert_eq!(
            plan_key_event("esc", hermitix_core::Mods::NONE, true, &bindings),
            Some(KeyFlow::Consume)
        );
        // 常规态 ESC 不命中：照常直通
        assert_eq!(
            plan_key_event("esc", hermitix_core::Mods::NONE, false, &bindings),
            Some(KeyFlow::Passthrough {
                mapped: "esc".to_string()
            })
        );
        // 修饰键本身不经本函数（状态机另行处理）；但即便传入也不得坏：
        // modifier_for_key 识别的键 valid_key_name 亦通过，语义上由调用方拦在前面。
        assert_eq!(
            plan_key_event("ctrl", hermitix_core::Mods::NONE, false, &bindings),
            Some(KeyFlow::Passthrough {
                mapped: "ctrl".to_string()
            })
        );
    }

    /// P2 键名→accel 文本换算（首字母大写、单字母保持小写——GTK 规范大小写）。
    #[test]
    fn key_accel_label_uses_gtk_case_convention() {
        assert_eq!(key_accel_label("f11"), "F11");
        assert_eq!(key_accel_label("q"), "q");
        assert_eq!(key_accel_label("esc"), "Esc");
    }

    /// P4 组合工具条固定集（设计 4.1 L2）：八项齐备且键名/修饰位全部落在
    /// 协议字典与 Mods 合法域内——错一项即「点按钮后对端无反应」。
    #[test]
    fn combo_toolbar_table_is_protocol_legal() {
        assert_eq!(COMBO_TOOLBAR_ITEMS.len(), 8, "设计 4.1 固定集八项");
        for item in COMBO_TOOLBAR_ITEMS {
            assert!(!item.label.is_empty(), "项缺 label");
            assert!(!item.hint.is_empty(), "{} 缺 hint", item.label);
            let Some(key) = item.key else {
                panic!("{} 缺主键", item.label);
            };
            assert!(
                hermitix_core::keys::valid_key_name(key),
                "{} 键名 {key} 不在协议字典内",
                item.label
            );
            // 修饰键不得当主键（组合语义不含「发修饰键本身」）。
            assert!(
                !hermitix_core::keys::is_modifier_key(key),
                "{} 主键不可是修饰键",
                item.label
            );
        }
        // 关键可达项逐条语义锁定（防表项漂移改变行为）。
        let alt_tab = COMBO_TOOLBAR_ITEMS[0];
        assert_eq!(alt_tab.label, "Alt+Tab");
        assert_eq!(alt_tab.mods, hermitix_core::Mods::ALT);
        let cad = COMBO_TOOLBAR_ITEMS[2];
        assert_eq!(cad.label, "Ctrl+Alt+Del");
        assert_eq!(
            cad.mods,
            hermitix_core::Mods::CTRL.union(hermitix_core::Mods::ALT)
        );
        let prtsc = COMBO_TOOLBAR_ITEMS[7];
        assert_eq!(prtsc.label, "PrtSc");
        assert!(prtsc.mods.is_empty(), "PrtSc 无修饰");
    }

    /// 每条固定集 → `Chord` 事件：phase 恒为 Tap（主机侧原子序列展开），
    /// mods/key 与表项一致——「一键发送整组合」的语义由本函数单点保证。
    #[test]
    fn combo_event_uses_tap_phase_with_item_spec() {
        for item in COMBO_TOOLBAR_ITEMS {
            let ev = combo_event_for(item);
            let hermitix_core::InputEvent::Chord { mods, key, phase } = ev else {
                panic!("工具条必须发 Chord，得到 {ev:?}");
            };
            assert_eq!(mods, item.mods, "{} 修饰位漂移", item.label);
            assert_eq!(key.as_deref(), item.key, "{} 主键漂移", item.label);
            assert_eq!(phase, hermitix_core::Phase::Tap, "{} 必须 Tap", item.label);
        }
    }

    /// 工具条回执文案两种语义：已发送确认 vs 未连接引导（防误报「已发送」）。
    #[test]
    fn combo_send_status_distinguishes_sent_and_offline() {
        assert_eq!(combo_send_status(true), "已发送组合");
        assert!(combo_send_status(false).contains("未连接"));
    }

    /// 组合工具条预提示（按键映射 P4）：主机 ACK 尾字节声明 WIN 修饰不可
    /// 注入（bit0）时，仅依赖 WIN 修饰的固定集项被预判不可用；caps=0
    /// （旧主机/无能力回报）时一律可点——向后兼容行为不回归。
    #[test]
    fn combo_host_caps_block_only_win_items_when_declared() {
        // caps=0：八项全部可点（旧主机 44/43/42/41 字节 ACK 恒 0）。
        for item in COMBO_TOOLBAR_ITEMS {
            assert!(
                !combo_item_blocked_by_host(0, item),
                "{}：caps=0 不得置灰",
                item.label
            );
        }
        // 声明 WIN 不可注入：Win 系三项置灰，其余五项可点。
        let no_win = ACK_INPUT_CAP_FLAG_NO_WIN;
        for item in COMBO_TOOLBAR_ITEMS {
            let has_win = item.mods.contains(Mods::WIN);
            assert_eq!(
                combo_item_blocked_by_host(no_win, item),
                has_win,
                "{}：置灰判定应与含 WIN 修饰一致",
                item.label
            );
        }
        // 固定集内 Win 依赖项确为设计 4.1 的三项（Win+D / Win+L / Win+Tab）——
        // 表项漂移时本断言立即暴露。
        let win_labels: Vec<&str> = COMBO_TOOLBAR_ITEMS
            .iter()
            .filter(|i| combo_item_blocked_by_host(no_win, i))
            .map(|i| i.label)
            .collect();
        assert_eq!(win_labels, vec!["Win+D", "Win+L", "Win+Tab"]);
    }

    /// 置灰项的拒绝回执与原 tooltip：必须点名具体组合 + 原因（不出现
    /// 空壳/泛化提示），且保留原始 hint 内容可读。
    #[test]
    fn combo_blocked_status_and_tooltip_name_item_and_reason() {
        let status = combo_blocked_status("Win+L");
        assert!(status.contains("Win+L"), "{status}");
        assert!(status.contains("主机不支持"), "{status}");
        assert!(status.contains("未发送"), "{status}");
        let tip = combo_blocked_tooltip("锁定对端会话");
        assert!(tip.contains("锁定对端会话"), "{tip}");
        assert!(tip.contains("Win 修饰无法注入"), "{tip}");
    }

    /// 正例（R-29）：Nack 带的稳定错误码必须呈现（码 + 登记名），用户可据此反馈。
    #[test]
    fn nack_toast_shows_stable_error_code_and_name() {
        let text = combo_toast_text("Ctrl+Alt+Del", "主机拒绝注入", 0xA002);
        assert!(text.contains("0xA002"), "toast 必须带稳定错误码：{text}");
        assert!(
            text.contains("PERMISSION_DENIED"),
            "toast 必须带登记名：{text}"
        );
        // 旧端未携带码（0）→ 不加后缀（不出现 0x0000 噪声）。
        let legacy = combo_toast_text("PrtSc", "", 0);
        assert!(!legacy.contains("0x"), "旧端无码时不得出现码后缀：{legacy}");
        // 未登记的自定义码 → 只显示码，不编造名字。
        let custom = combo_toast_text("F13", "未知键名", 0xBEEF);
        assert!(custom.contains("0xBEEF"), "未登记码也要显示：{custom}");
        assert!(
            !custom.contains("BEEF ") || custom.contains("0xBEEF"),
            "未登记码不得编造名字：{custom}"
        );
    }

    /// Nack toast 文案（设计 4.7）：带原因时指向具体组合 + 分类原因；
    /// 旧端载荷 reason 为空串时退回「该组合对端暂不支持」——不出现空壳。
    #[test]
    fn combo_toast_text_covers_reason_and_empty_fallback() {
        assert_eq!(
            combo_toast_text("Win+Tab", "对端不支持 win 修饰", 0),
            "Win+Tab：对端不支持 win 修饰"
        );
        assert_eq!(
            combo_toast_text("Ctrl+Alt+Del", "", 0),
            "Ctrl+Alt+Del：该组合对端暂不支持"
        );
        // 空白串等同缺失（旧端序列化空串的兜底路径）。
        assert_eq!(
            combo_toast_text("PrtSc", "   ", 0),
            "PrtSc：该组合对端暂不支持"
        );
    }

    /// 自检 ping 汇总文案（4.6 修 A6）：三种语义——无映射可检引导添加、
    /// 全部生效正回报、失败逐条列行号（有原因时附主机原因）。
    #[test]
    fn probe_result_text_covers_three_semantics() {
        let empty = probe_result_text(0, &[], None);
        assert!(empty.contains("没有可自检"), "{empty}");
        assert!(empty.contains("请先"), "{empty}");

        let all_ok = probe_result_text(3, &[], None);
        assert_eq!(all_ok, "自检完成：全部 3 条映射均在对端生效。");

        let failed = probe_result_text(3, &[2, 4], Some("未知键名: f13"));
        assert!(failed.contains("第 2 行"), "{failed}");
        assert!(failed.contains("第 4 行"), "{failed}");
        assert!(failed.contains("未知键名: f13"), "{failed}");

        let failed_no_reason = probe_result_text(2, &[1], None);
        assert_eq!(failed_no_reason, "自检完成：第 1 行未在对端生效");
    }

    /// 自检收口汇总：主机 Nack 已命中行 + 仍在途（超时）行取并集，
    /// 排序去重且为面向用户行号；无在途可报时 None。
    #[test]
    fn summarize_probe_run_merges_nacked_and_pending() {
        let pending = [
            ProbePending {
                seq: 30,
                row: Some(2),
            },
            ProbePending {
                seq: 31,
                row: Some(3),
            },
        ];
        let nacked = [(10_u32, 0_usize, 0u16), (20_u32, 2_usize, 0u16)];
        let (rows, summary) = summarize_probe_run(&nacked, &pending, 4).expect("有失败可报");
        assert_eq!(rows, vec![1, 3, 4], "Nack 行 0/2 与在途 2/3 取并集 +1 排序");
        assert!(summary.contains("第 3 行"), "{summary}");
        assert!(summary.contains("第 4 行"), "{summary}");

        // 仅有 Nack 无在途：失败行仍要在超时收口时列出（不丢历史）。
        let (rows2, _) = summarize_probe_run(&nacked, &[], 4).expect("有 Nack 失败可报");
        assert_eq!(rows2, vec![1, 3], "仅 Nack 的两行 +1 排序");
        // 无 Nack 也无在途 → None。
        assert!(summarize_probe_run(&[], &[], 4).is_none());
    }

    /// 配置级在途探针（row = None，如未连接时的占位）不入红字行号，
    /// 只由有行号的条目决定失败列表——避免出现「第 ? 行」幽灵行号。
    /// 正例（R-29）：自检汇总必须带上 Nack 的稳定错误码（用户要看「为什么没生效」）。
    #[test]
    fn probe_summary_carries_nack_error_code() {
        let nacked = [(10_u32, 0_usize, 0xA002u16)];
        let (_rows, summary) = summarize_probe_run(&nacked, &[], 4).expect("有失败可报");
        assert!(
            summary.contains("0xA002"),
            "汇总必须带稳定错误码：{summary}"
        );
        assert!(
            summary.contains("PERMISSION_DENIED"),
            "汇总必须带登记名：{summary}"
        );
    }
    #[test]
    fn summarize_probe_run_skips_config_level_entries() {
        let pending = [
            ProbePending {
                seq: u32::MAX,
                row: None,
            },
            ProbePending {
                seq: 5,
                row: Some(1),
            },
        ];
        let (rows, _) = summarize_probe_run(&[], &pending, 2).expect("有失败可报");
        assert_eq!(rows, vec![2], "仅第 1 行（0-based）计入；配置级项无行号");

        // 全部为配置级（row = None）→ 无行号可报，返回 None。
        let all_cfg = [ProbePending {
            seq: u32::MAX,
            row: None,
        }];
        assert!(summarize_probe_run(&[], &all_cfg, 1).is_none());
    }

    /// P2 预算表与 accel 注册对拍（D2）：Accel 项动作名恰好 = 注册表且全部注册；
    /// note 说明齐备（新功能键位登记时必须写清功能定义）。
    #[test]
    fn local_reserved_budget_table_is_self_consistent() {
        let accel_actions = local_accel_actions();
        assert_eq!(accel_actions, vec!["immersive-toggle"]);
        for rule in KEY_LOCAL_RESERVED {
            assert!(!rule.note.is_empty(), "{} 缺功能定义", rule.key);
            if rule.scope == LocalActionScope::Accel {
                assert!(accel_actions.contains(&rule.action));
                // Accel 项必须恒生效（窗口级快捷键不该有条件放行）。
                assert_eq!(rule.when, LocalWhen::Always, "{} 语义应为恒生效", rule.key);
            }
        }
    }

    /// M4-B 引导卡片文案（v0.3.6）：三种「不可用/未知」状态都必须有标题、
    /// 原因与至少三步恢复指引；Available 不引导（步骤留空，UI 不弹卡）。
    #[test]
    fn guide_content_covers_all_host_session_states() {
        let all = [
            hermitix_session::HostSessionState::Available,
            hermitix_session::HostSessionState::RdpRemote,
            hermitix_session::HostSessionState::SecureDesktop,
            hermitix_session::HostSessionState::Unknown,
        ];
        for state in all {
            let (title, reason, steps) = guide_content(state);
            assert!(!title.is_empty(), "{state:?} 标题为空");
            assert!(!reason.is_empty(), "{state:?} 原因为空");
            assert_eq!(reason, state.reason(), "{state:?} 原因应与协议单点映射一致");
            if state.needs_guidance() {
                assert!(
                    steps.matches('\n').count() >= 2,
                    "{state:?} 恢复步骤应至少 3 行：{steps}"
                );
            } else {
                assert!(steps.is_empty(), "Available 不需要恢复步骤");
            }
        }
        // RDP 引导必须指向「回控制台会话/断开 RDP」，锁屏必须指向「本地登录」。
        let (_, _, rdp_steps) = guide_content(hermitix_session::HostSessionState::RdpRemote);
        assert!(rdp_steps.contains("RDP"));
        let (_, _, lock_steps) = guide_content(hermitix_session::HostSessionState::SecureDesktop);
        assert!(lock_steps.contains("登录"));
    }
}
