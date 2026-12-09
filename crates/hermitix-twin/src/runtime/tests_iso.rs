//! runtime 集成测试的**共享**数据根隔离夹具（按规则 22 从 tests_b / tests_c 拆出）。
//!
//! ## 为什么必须共享（2026-12-08 R-6 验收时暴露的真实缺陷）
//!
//! `HERMITIX_DATA_DIR` / `USERPROFILE` / `HOME` 是**进程级环境变量**——
//! 两个测试文件各自声明一份 `static TEST_HOME_LOCK`（**两把不同的锁**），
//! 各自的 `TestHome` 改同一批环境变量。结果：
//!
//! - tests_b 的用例正跑到「读 identity.key」时，tests_c 的 `TestHome::drop`
//!   把 `HERMITIX_DATA_DIR` 还原成快照值 → tests_b 的数据根被「当场拔掉」
//!   → `读取 identity.key 失败: NotFound`；
//! - 两把锁互不感知，各自以为「本进程没有并发的环境变量读写」。
//!
//! 这不是 flake，是**互斥范围画错了**：要互斥的是「进程级环境变量」这一个全局资源，
//! 而非「某个文件里的两个用例」。修法 = **一把锁 + 一份实现**（本模块），
//! tests_b 与 tests_c 都从这里取 `TestHome`。
//!
//! 口径与纪律沿用原注释（2026-11-30 事故修复）：信任库/配置/日志全部走
//! `paths` 总闸改道到隔离目录，且 `USERPROFILE`/`HOME` 同指，
//! 防旧版迁移路径旁路。

#[cfg(windows)]
use crate::runtime::now_millis;

/// **全进程唯一**的隔离窗口锁：tests_b 与 tests_c 共用同一把。
#[cfg(windows)]
static TEST_HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 测试期数据根隔离守卫：存活期间环境变量指向隔离目录，drop 时还原。
#[cfg(windows)]
#[allow(dead_code)] // 字段经 Drop 消费（clippy 静态看不出的借用路径）
pub(super) struct TestHome {
    path: std::path::PathBuf,
    userprofile: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
    data_dir: Option<std::ffi::OsString>,
    /// 隔离窗口锁：随结构体存活，drop 时最后释放（字段声明序保证）。
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(windows)]
impl TestHome {
    /// 建立隔离数据根并**独占**隔离窗口（与所有其他 TestHome 串行）。
    pub(super) fn new() -> Self {
        // 先锁后设变量：所有 TestHome 严格串行，杜绝并行时
        // 某个测试的 Drop 把另一个测试的隔离当场拔掉（根因见 TEST_HOME_LOCK）。
        let lock = TEST_HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let path = std::path::PathBuf::from("target/runtime-ui-test-home").join(format!(
            "{}-{}",
            std::process::id(),
            now_millis()
        ));
        std::fs::create_dir_all(&path).unwrap();
        let userprofile = std::env::var_os("USERPROFILE");
        let home = std::env::var_os("HOME");
        let data_dir = std::env::var_os(hermitix_core::paths::DATA_DIR_ENV);
        // SAFETY：本测试二进制中只有看门狗测试并行运行，它不读取或修改环境。
        unsafe {
            std::env::set_var("USERPROFILE", &path);
            std::env::set_var("HOME", &path);
            std::env::set_var(hermitix_core::paths::DATA_DIR_ENV, &path);
        }
        Self {
            path,
            userprofile,
            home,
            data_dir,
            _lock: lock,
        }
    }
}

#[cfg(windows)]
impl Drop for TestHome {
    fn drop(&mut self) {
        // SAFETY：与 new 相同，TEST_HOME_LOCK 保证本进程没有并发的
        // 环境变量读写（另一持锁测试阻塞在 new()，不会走到这里）。
        unsafe {
            match &self.userprofile {
                Some(value) => std::env::set_var("USERPROFILE", value),
                None => std::env::remove_var("USERPROFILE"),
            }
            match &self.home {
                Some(value) => std::env::set_var("HOME", value),
                None => std::env::remove_var("HOME"),
            }
            match &self.data_dir {
                Some(value) => std::env::set_var(hermitix_core::paths::DATA_DIR_ENV, value),
                None => std::env::remove_var(hermitix_core::paths::DATA_DIR_ENV),
            }
        }
        let _ = std::fs::remove_dir_all(&self.path);
        // 收尾两层空壳：`target/runtime-ui-test-home` 与 `target/`（cargo 把
        // 测试二进制的 cwd 设在包目录，隔离根因此落在 crates/<pkg>/target/，
        // 与 workspace 的 target/ 无关，也不在 .gitignore 的 /target/ 范围）。
        // remove_dir 仅空目录成功——并行用例的在途目录天然保护，互不干扰。
        let mut shell = self.path.parent().map(std::path::Path::to_path_buf);
        while let Some(dir) = shell {
            if std::fs::remove_dir(&dir).is_err() {
                break;
            }
            shell = dir.parent().map(std::path::Path::to_path_buf);
        }
    }
}
