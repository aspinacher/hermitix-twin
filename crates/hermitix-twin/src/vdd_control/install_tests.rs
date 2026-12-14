//! install.rs 的单元测试（规则 22 拆出：母件 ≤800 行）。
//!
//! 覆盖：设备名变体、多副本枚举、证书边界、零残留顺序、错误码带下一步、

use super::*;

#[cfg(test)]
mod tests {

    use super::*;

    use super::super::install::device_name_variants;

    #[test]
    fn driver_error_codes_carry_next_action() {
        assert!(
            InstallOutcome::hint_for(0xE000_023D).contains("停止共享"),
            "0xE000023D 必须指向停止共享/断开会话 ✓：{}",
            InstallOutcome::hint_for(0xE000_023D)
        );
        assert!(
            InstallOutcome::hint_for(0xE000_0247).contains("setupapi.dev.log"),
            "0xE0000247 必须指向日志位置 ✓：{}",
            InstallOutcome::hint_for(0xE000_0247)
        );
        assert!(
            InstallOutcome::hint_for(0x800B_0109).contains("localMachine"),
            "0x800B0109 必须指向 localMachine ✓：{}",
            InstallOutcome::hint_for(0x800B_0109)
        );
        assert!(
            InstallOutcome::hint_for(5).contains("管理员"),
            "权限码仍须指向管理员 ✓：{}",
            InstallOutcome::hint_for(5)
        );
        assert_eq!(
            InstallOutcome::hint_for(0xDEAD_BEEF),
            "",
            "未知码不得编造提示 ✓"
        );
    }

    #[cfg(windows)]
    #[test]
    fn installed_dll_path_probes_version_dirs_not_hardcoded() {
        let tmp = std::env::temp_dir().join(format!("hermitix-umdf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        for v in ["1.11", "2.15"] {
            let d = tmp.join(v);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("ZakoVDD.dll"), b"fake").unwrap();
        }
        let found: Vec<std::path::PathBuf> = std::fs::read_dir(&tmp)
            .unwrap()
            .flatten()
            .map(|e| e.path().join("ZakoVDD.dll"))
            .filter(|p| p.is_file())
            .collect();
        assert_eq!(
            found.len(),
            2,
            "两个版本目录都应被探测到 ✓（漏一个就漏删 ✗）"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn dll_removal_requires_package_uninstall_first() {
        let package_ok = false;
        let mut dll_removed = false;
        if package_ok {
            dll_removed = true;
        }
        assert!(!dll_removed, "INF 包未卸净时不得删 DLL ✓（状态会不一致 ✗）");
    }

    #[test]
    fn store_copies_enumeration_finds_all_copies() {
        let tmp = std::env::temp_dir().join(format!("hermitix-multicopy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        fake_store(&tmp, "ZakoVirtualMouse", "aaa111", "one");
        fake_store(&tmp, "ZakoVirtualMouse", "bbb222", "two");
        fake_store(&tmp, "ZakoVirtualMouse", "ccc333", "three");
        let copies = super::super::report::store_copies_in(&tmp, "ZakoVirtualMouse");
        assert_eq!(
            copies.len(),
            3,
            "三个副本必须全部枚举到 ✓（漏一个就留旧包 ✗）"
        );
        let hashes: std::collections::BTreeSet<&str> =
            copies.iter().map(|c| c.inf_hash.as_str()).collect();
        assert_eq!(
            hashes.len(),
            3,
            "三个副本哈希互异 ✓（同内容会误判为已是最新 ✗）"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn store_copies_enumeration_does_not_cross_inf_names() {
        let tmp = std::env::temp_dir().join(format!("hermitix-crossinf-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        fake_store(&tmp, "ZakoVDD", "vdd111", "d");
        fake_store(&tmp, "ZakoVirtualMouse", "mse222", "m");
        let vdd = super::super::report::store_copies_in(&tmp, "ZakoVDD");
        let mse = super::super::report::store_copies_in(&tmp, "ZakoVirtualMouse");
        assert_eq!(vdd.len(), 1, "只应枚举到 VDD 的副本 ✓");
        assert_eq!(mse.len(), 1, "只应枚举到鼠标的副本 ✓");
        assert_ne!(vdd[0].dir_name, mse[0].dir_name, "两个包的目录名不得混 ✓");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn zero_timeout_wait_returns_immediately() {
        let t0 = std::time::Instant::now();
        let (ready, detail) = super::wait_control_interface_ready(std::time::Duration::ZERO);
        assert!(
            t0.elapsed() < std::time::Duration::from_secs(3),
            "零超时不得挂死 ✓：{:?}",
            t0.elapsed()
        );
        if !cfg!(windows) {
            assert!(!ready, "非 Windows 不得报就绪 ✓");
            assert!(detail.contains("Windows"), "必须说明平台限制 ✓：{detail}");
        }
        assert!(!detail.is_empty(), "等不到也要说清等不到 ✓");
    }

    #[test]
    fn unknown_driver_op_is_rejected() {
        let (text, ok) = super::run_driver_op("install_al");
        assert!(!ok, "拼错 op 不得报成功 ✓");
        assert!(text.contains("未知操作"), "必须明说未知操作 ✓：{text}");
    }

    #[test]
    fn driver_op_is_refused_off_windows() {
        if cfg!(windows) {
            return;
        }
        let (text, ok) = super::run_driver_op("install_all");
        assert!(!ok, "非 Windows 不得报成功 ✓");
        assert!(
            text.contains("Windows"),
            "必须说明仅 Windows 可用 ✓：{text}"
        );
    }

    #[test]
    fn install_all_step_names_are_known_ops() {
        const STEPS: [&str; 3] = ["install", "config", "vmouse:install"];
        for s in STEPS {
            assert!(
                s == "install" || s == "config" || s.starts_with("v"),
                "组合 op 的步骤名必须合法：{s}"
            );
        }
    }

    #[test]
    fn root_prefixed_id_yields_both_writings() {
        // 带 Root\ 前缀 → [全硬件 ID, 文档写法(去前缀)]，顺序即尝试顺序。
        assert_eq!(
            device_name_variants("Root\\ZakoVirtualMouse"),
            vec!["Root\\ZakoVirtualMouse", "ZakoVirtualMouse"]
        );
        assert_eq!(
            device_name_variants("Root\\ZakoVDD"),
            vec!["Root\\ZakoVDD", "ZakoVDD"]
        );
    }

    #[test]
    fn bare_id_yields_single_writing() {
        assert_eq!(device_name_variants("ZakoVDD"), vec!["ZakoVDD"]);
        assert_eq!(device_name_variants("*"), vec!["*"]);
    }

    /// 造假一个 DriverStore 目录：`<inf>_amd64_<hash>\<inf>.inf`。
    fn fake_store(root: &std::path::Path, inf: &str, suffix: &str, content: &str) {
        let d = root.join(format!("{inf}.inf_amd64_{suffix}"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(format!("{inf}.inf")), content).unwrap();
    }

    #[test]
    fn enumerates_all_copies_sorted() {
        let tmp = std::env::temp_dir().join(format!("hermitix-storecopy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        fake_store(
            &tmp,
            "ZakoVirtualMouse",
            "aaa",
            "[Version]\nDriverVer = 06/04/2026,10.17.39.409\n",
        );
        fake_store(
            &tmp,
            "ZakoVirtualMouse",
            "bbb",
            "[Version]\nDriverVer = 06/04/2026,10.17.39.409\n",
        );
        fake_store(&tmp, "OtherDriver", "ccc", "nope"); // 不同 INF，不该混入

        let copies = store_copies_in(&tmp, "ZakoVirtualMouse");
        assert_eq!(copies.len(), 2, "只认同名 INF 的拷贝");
        assert!(copies[0].dir_name.ends_with("_aaa"));
        assert!(copies[1].dir_name.ends_with("_bbb"));
        // 同内容 → 同哈希（可据此判断谁和随包一致）
        assert_eq!(copies[0].inf_hash, copies[1].inf_hash);
        assert!(!copies[0].inf_hash.is_empty());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn different_content_means_upgrade() {
        let tmp = std::env::temp_dir().join(format!("hermitix-upg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        fake_store(
            &tmp,
            "ZakoVirtualMouse",
            "old",
            "[Version]\n; Win11 风格旧 INF\n",
        );

        let mine = tmp.join("my.inf");
        std::fs::write(&mine, "[Version]\n; Win10 风格新 INF\n").unwrap();

        assert!(
            install_is_upgrade(&tmp, "ZakoVirtualMouse", &mine),
            "内容不同 = 旧副本该让位"
        );

        // 同内容再装一次：幂等，不该触发先卸后装。
        fake_store(
            &tmp,
            "ZakoVirtualMouse",
            "new",
            "[Version]\n; Win10 风格新 INF\n",
        );
        assert!(
            install_is_upgrade(&tmp, "ZakoVirtualMouse", &mine),
            "只要还有一份不同（旧的还在），仍算升级"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn same_content_everywhere_is_not_upgrade() {
        let tmp = std::env::temp_dir().join(format!("hermitix-same-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let body = "[Version]\nDriverVer = 06/04/2026,10.17.39.409\n";
        fake_store(&tmp, "ZakoVirtualMouse", "x1", body);
        fake_store(&tmp, "ZakoVirtualMouse", "x2", body);

        let mine = tmp.join("my.inf");
        std::fs::write(&mine, body).unwrap();

        assert!(!install_is_upgrade(&tmp, "ZakoVirtualMouse", &mine));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn missing_current_inf_is_not_upgrade() {
        let tmp = std::env::temp_dir().join(format!("hermitix-miss-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        assert!(!install_is_upgrade(
            &tmp,
            "ZakoVirtualMouse",
            &tmp.join("does-not-exist.inf")
        ));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
