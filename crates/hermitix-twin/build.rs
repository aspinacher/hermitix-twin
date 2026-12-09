//! Windows 可执行资源嵌入：图标 + 版本信息（资源管理器/任务栏/「设置→应用」可见）。
//!
//! 策略：
//! - 显式定位 Windows SDK 的 rc.exe（按文件系统查找最新版本），绕开 winresource
//!   默认的注册表探测（reg.exe 在受限环境会被安全策略拦截）；
//! - 定位失败或编译失败时**降级为警告**（构建继续，exe 无图标但不影响功能）——
//!   图标属外观增强，不应阻断开发/沙箱构建。
//!
//! 非 Windows 目标为空操作。

fn main() {
    // 受限环境（沙箱）下 winresource 的 SDK 探测会触发 reg.exe 被安全策略拦截。
    // 默认跳过资源嵌入；干净环境用 HT_EMBED_RES=1 显式开启（打正式包时开启）。
    if std::env::var("HT_EMBED_RES").ok().as_deref() != Some("1") {
        return;
    }
    #[cfg(windows)]
    {
        use winresource::WindowsResource;

        // 显式 SDK 探测：bin/<最新版本>/x64/rc.exe
        let rc_candidates = [
            "C:/Program Files (x86)/Windows Kits/10/bin/10.0.26100.0/x64",
            "C:/Program Files (x86)/Windows Kits/10/bin/10.0.22621.0/x64",
            "C:/Program Files (x86)/Windows Kits/10/bin/10.0.22000.0/x64",
            "C:/Program Files (x86)/Windows Kits/10/bin/10.0.19041.0/x64",
        ];
        let mut toolkit = None;
        for dir in rc_candidates {
            if std::path::Path::new(dir).join("rc.exe").is_file() {
                toolkit = Some(dir.to_string());
                break;
            }
        }

        let mut res = WindowsResource::new();
        res.set_icon("assets/hermitix.ico");
        res.set("ProductName", "Hermitix Twin");
        res.set(
            "FileDescription",
            "Hermitix Twin - 双角色串流（Moonlight 式 Client + Sunshine 式 Host）",
        );
        res.set(
            "LegalCopyright",
            "Copyright (c) 2026 aspinacher (一颗菠菜) - Apache-2.0 License",
        );
        res.set("CompanyName", "aspinacher (一颗菠菜)");
        res.set("OriginalFilename", "hermitix-twin.exe");
        if let Some(dir) = toolkit {
            res.set_toolkit_path(&dir);
            // 资源编译失败不阻断构建（图标是增强项，不是功能项）。
            if let Err(e) = res.compile() {
                println!("cargo:warning=嵌入 Windows 资源失败（跳过图标，不影响功能）: {e}");
            }
        } else {
            println!("cargo:warning=未找到 Windows SDK rc.exe（跳过图标嵌入，不影响功能）");
        }
    }
}
