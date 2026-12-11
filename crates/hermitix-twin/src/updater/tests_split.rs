//! updater 测试续篇（按规则 22 拆出 ✓ —— 母件超 800 行 ✓）。

use super::tests::test_tmp;
use super::*;

#[test]
fn apply_update_rejects_staging_without_exe() {
    // 指向必然不存在的目录：必须拒绝且不产生任何副作用（写文件/拉进程之前先校验）。
    let missing = test_tmp("absent-staging");
    let _ = std::fs::remove_dir_all(&missing);
    let err = apply_update(&missing, "0.2.7").unwrap_err();
    assert!(
        err.to_string().contains(EXE_NAME),
        "错误必须指出缺 exe: {err}"
    );
}

#[test]
fn flatten_single_root_lifts_version_dir_to_staging_root() {
    // 复刻发布 zip 的目录形态：暂存根下只有一个带版本名的子目录。
    let base = test_tmp("flatten");
    let _ = std::fs::remove_dir_all(&base);
    let staging = base.join("staging");
    let nested = staging.join("hermitix-twin-0.1.0-win64");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join(EXE_NAME), b"exe").unwrap();
    std::fs::create_dir_all(nested.join("share")).unwrap();
    flatten_single_root(&staging).unwrap();
    assert!(staging.join(EXE_NAME).exists(), "exe 必须被提升到暂存根");
    assert!(staging.join("share").is_dir(), "子目录内容一并提升");
    assert!(
        !staging.join("hermitix-twin-0.1.0-win64").exists(),
        "旧版本目录不得残留"
    );
    // 已是正确布局（根有多个条目）时不得改动。
    std::fs::write(staging.join("README.txt"), b"readme").unwrap();
    flatten_single_root(&staging).unwrap();
    assert!(staging.join(EXE_NAME).exists() && staging.join("README.txt").exists());
    let _ = std::fs::remove_dir_all(&base);
}

/// 真实发布包冒烟（仅本机有 dist/ 制品时运行；反斜杠条目来自 Compress-Archive）。
/// 若失败，说明 zip crate 吃不下非标准分隔符——extract_zip 需要加名字规整。
#[test]
fn extract_real_published_zip_with_backslash_entries() {
    let zip_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../dist/hermitix-twin-v0.2.7-win64-portable.zip");
    if !zip_path.exists() {
        eprintln!("跳过：无本地发布包（非发布机）");
        return;
    }

    let dest = test_tmp("extract-check");
    let _ = std::fs::remove_dir_all(&dest);
    extract_zip(&zip_path, &dest).expect("必须能解压真实发布包");

    // flatten 后 hermitix-twin.exe 必须在暂存根（修复 zip 根目录错位的兼容路径）。
    assert!(
        dest.join(EXE_NAME).exists(),
        "解压+提升后暂存根必须含 {EXE_NAME}"
    );
    let _ = std::fs::remove_dir_all(&dest);
}

/// 反例（2026-12-11 安全整改 ✓）：恶意 zip 必须**整包拒绝** ✓ ——
/// `zip` 2.6.1 的 `extract()` 有已知路径穿越（GHSA-2QF6-H4Q7-HXF8 / CVE-2026-115908 ✓）✓。
/// 测三类条目 ✓：① 绝对路径逃逸 ✓ ② `..` 逃逸 ✓ ③ 符号链接 ✓。
///
/// 期望 ✓：`extract_zip` 返回 **Err** ✓ 且**未在目标目录外落任何文件** ✓
/// （不放行「解了一半」的更新 ✗ —— 要么干净全解 ✓ 要么明确失败 ✓）✓。
#[test]
fn malicious_zip_is_rejected_whole_package() {
    use std::io::Write as _;
    let tmp = std::env::temp_dir().join(format!("hermitix-evilzip-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let dest = tmp.join("staging");
    std::fs::create_dir_all(&dest).unwrap();
    let zip_path = tmp.join("evil.zip");

    // ① 绝对路径条目：若不加校验，会把文件写到 C:/ 根 ✗。
    {
        let f = std::fs::File::create(&zip_path).unwrap();
        let mut z = zip::ZipWriter::new(f);
        let name = "C:/hermitix-pwned.txt";
        z.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(b"pwned").unwrap();
        z.finish().unwrap();
    }
    let e1 = crate::updater::history::extract_zip(&zip_path, &dest).unwrap_err();
    let m1 = e1.to_string();
    assert!(
        m1.contains("不可信条目") || m1.contains("条目名不可信"),
        "绝对路径条目必须被判不可信 ✓：{m1}"
    );

    // ② `..` 逃逸条目：路径规范化后仍被拒 ✓。
    {
        let f = std::fs::File::create(&zip_path).unwrap();
        let mut z = zip::ZipWriter::new(f);
        z.start_file("../escape.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(b"pwned").unwrap();
        z.finish().unwrap();
    }
    let e2 = crate::updater::history::extract_zip(&zip_path, &dest).unwrap_err();
    assert!(
        e2.to_string().contains("不可信条目"),
        ".. 逃逸条目必须被判不可信 ✓：{}",
        e2
    );

    // ③ 符号链接条目：一律不落地 ✓。
    {
        let f = std::fs::File::create(&zip_path).unwrap();
        let mut z = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o120_777);
        z.add_symlink("link-to-outside", "C:/windows/system32", opts)
            .unwrap();
        z.finish().unwrap();
    }
    let e3 = crate::updater::history::extract_zip(&zip_path, &dest).unwrap_err();
    let m3 = e3.to_string();
    assert!(
        m3.contains("符号链接"),
        "符号链接条目必须被点名拒绝 ✓：{m3}"
    );

    // ④ 目标目录外不得留下任何文件 ✓（这是本条测试的真正红线 ✓）。
    let escaped = tmp.join("escape.txt");
    assert!(
        !escaped.exists(),
        "不得借 .. 条目写出目标目录 ✓：{}",
        escaped.display()
    );
    let _ = std::fs::remove_dir_all(&tmp);
}

/// 手动 e2e 辅助（CI 不跑）：把渲染后的 helper 脚本落盘到
/// `target/updater-test/e2e-bat/update.bat`，供在隔离目录里手工驱动
/// bat 验证 robocopy 排除语义（见交接文档 v0.5.0「e2e」节）。
/// 运行：`cargo test -p hermitix-twin updater::tests::materialize_update_bat -- --ignored --nocapture`
#[test]
#[ignore]
fn materialize_update_bat_for_manual_e2e() {
    let dir = test_tmp("e2e-bat");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("update.bat");
    std::fs::write(&path, render_update_bat()).unwrap();
    println!("{}", path.display());
}

// ============================================================ 假服务器 e2e
//
// v0.5.0 自动更新只做过「直连真实 Gitee」的 live_fetch（#[ignore] 手动跑），
// 全链路（拉清单→比版本→预检→下载→校验→解压提升）从未用受控数据闭环过。
// 这里在 127.0.0.1 ephemeral 端口起一个零依赖迷你 HTTP 源，用自制发布 zip
// 把整条链路跑通；下载/解压一律落 target/updater-test（不碰真实数据路径，
// 符合单测落盘纪律）。

/// 迷你的受控 HTTP 源：serve /manifest.json 与 /asset，其余一律 404。
/// 清单体按实际绑定端口现场生成（闭包传入）；Drop 时置停止位并唤醒
/// accept，服务线程随即退出。
struct FakeOrigin {
    port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl FakeOrigin {
    fn start(
        manifest_body: impl FnOnce(&str) -> Vec<u8> + Send + 'static,
        asset_body: Vec<u8>,
    ) -> Self {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地 ephemeral 端口");
        let port = listener.local_addr().expect("取本地监听端口").port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_in_thread = stop.clone();
        let handle = std::thread::spawn(move || {
            // 端口已定：现场生成引用本机 URL 的清单。
            let manifest = manifest_body(&format!("http://127.0.0.1:{port}"));
            for stream in listener.incoming() {
                if stop_in_thread.load(Ordering::SeqCst) {
                    break; // Drop 的唤醒连接：识别停止位后退出
                }
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                // 读请求头（GET 无 body，读到 \r\n\r\n 即够解出请求行）。
                let mut head = Vec::new();
                let mut chunk = [0u8; 1024];
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            head.extend_from_slice(&chunk[..n]);
                            if head.windows(4).any(|w| w == b"\r\n\r\n") || head.len() > 16 * 1024 {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                let request_line = String::from_utf8_lossy(&head);
                let path = request_line
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_string();
                let (status, body): (&str, &[u8]) = match path.as_str() {
                    "/manifest.json" => ("200 OK", manifest.as_slice()),
                    "/asset" => ("200 OK", asset_body.as_slice()),
                    _ => ("404 Not Found", b"not found"),
                };
                // Connection: close：ureq 不保留连接，每个请求一个连接，
                // 服务端计数与 Drop 唤醒逻辑才能保持简单确定。
                let response_head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(response_head.as_bytes());
                let _ = stream.write_all(body);
                let _ = stream.flush();
            }
        });
        Self {
            port,
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
}

impl Drop for FakeOrigin {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;
        self.stop.store(true, Ordering::SeqCst);
        // 唤醒阻塞在 accept 的服务线程（连上即断，由线程识别停止位后退出）。
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// 自制一份与真实发布包同构的 zip：根目录为单层 `hermitix-twin-v{ver}-win64/`，
/// 内含 exe 与 share/ 子目录（供验证解压后的 flatten 提升逻辑）。
fn build_fake_release_zip(version: &str) -> Vec<u8> {
    use std::io::Write as _;
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let root = format!("hermitix-twin-v{version}-win64");
        zip.start_file(format!("{root}/{EXE_NAME}"), options)
            .expect("写入 zip 条目：exe");
        zip.write_all(b"MZ-fake-release-binary")
            .expect("写 exe 内容");
        zip.start_file(format!("{root}/share/readme.txt"), options)
            .expect("写入 zip 条目：share");
        zip.write_all(b"share-note").expect("写 share 内容");
        zip.finish().expect("收尾 zip");
    }
    cursor.into_inner()
}

/// 自动更新全链路 e2e（假 manifest 服务器）：拉清单 → 解析/比版本 →
/// 预检 → 下载（进度回调单调递增）→ SHA-256 通过/篡改拒绝 → 解压+根目录提升。
/// 另覆盖 404 制品直链经真实传输路径的可读原因映射（含发布页出口）。
#[test]
fn e2e_fake_origin_full_update_chain() {
    const NEW_VERSION: &str = "9.9.9";
    let asset_name = format!("hermitix-twin-v{NEW_VERSION}-win64-portable.zip");
    let zip_bytes = build_fake_release_zip(NEW_VERSION);
    let sha = hex_lower(&{
        use sha2::Digest;
        let mut hasher = sha2::Sha256::new();
        hasher.update(&zip_bytes);
        hasher.finalize()
    });
    let manifest_asset_name = asset_name.clone();
    let manifest_sha = sha.clone();
    let zip_len = zip_bytes.len();
    let origin = FakeOrigin::start(
        move |base| {
            format!(
                r#"{{"schema":1,"latest":"{NEW_VERSION}","min_supported":"0.5.0","channel":"stable","notes":"e2e","published_at":"2026-12-02T00:00:00Z","assets":[{{"name":"{manifest_asset_name}","url":"{base}/asset","sha256":"{manifest_sha}","size_bytes":{zip_len}}}]}}"#
            )
            .into_bytes()
        },
        zip_bytes.clone(),
    );

    // 1) 拉清单 + 解析 + 语义化比版本。
    let manifest = Manifest::fetch(&origin.url("/manifest.json")).expect("假源拉取清单");
    assert_eq!(manifest.latest, NEW_VERSION);
    assert!(
        manifest.has_newer_than(env!("CARGO_PKG_VERSION")),
        "{NEW_VERSION} 必须新于当前版本"
    );
    assert!(!manifest.has_newer_than(NEW_VERSION), "同版本不算新");
    let asset = manifest
        .win64_asset()
        .expect("必须命中 win64 便携 zip 资产");
    assert_eq!(asset.name, asset_name);
    assert_eq!(asset.size_bytes, zip_bytes.len() as u64);

    // 2) 预检：可达 Ok；缺失资产 404 → 带发布页出口的可读原因。
    probe_asset(asset).expect("假源预检必须通过");
    let missing = Asset {
        name: "hermitix-twin-v9.9.9-win64-portable.zip".into(),
        url: origin.url("/no-such-asset"),
        sha256: "0".repeat(64),
        size_bytes: 0,
    };
    let err = probe_asset(&missing).unwrap_err().to_string();
    assert!(err.contains("404"), "必须带状态码: {err}");
    assert!(
        err.contains(RELEASES_PAGE_URL),
        "404 必须给发布页出口: {err}"
    );

    // 3) 下载 + 进度回调（节流后仍必须单调不减、完成时已下载=总量）。
    let base = test_tmp("e2e-origin");
    let _ = std::fs::remove_dir_all(&base);
    let dest = base.join(&asset_name);
    let mut progress: Vec<(u64, u64)> = Vec::new();
    download_asset(asset, &dest, |recv, total| progress.push((recv, total))).expect("假源下载");
    assert!(!progress.is_empty(), "进度回调必须有调用");
    for pair in progress.windows(2) {
        assert!(
            pair[0].0 <= pair[1].0,
            "已下载字节必须单调不减: {progress:?}"
        );
    }
    assert_eq!(
        progress.last().unwrap().0,
        zip_bytes.len() as u64,
        "完成时已下载必须等于总量"
    );
    let on_disk = std::fs::read(&dest).expect("读回下载文件");
    assert_eq!(on_disk, zip_bytes, "下载内容必须与源一致");

    // 4) SHA-256：正确哈希通过；篡改（伪造 manifest）拒绝。
    verify_asset(&dest, &sha).expect("正确哈希必须通过");
    let err = verify_asset(&dest, &"f".repeat(64))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("SHA-256 校验失败"),
        "篡改必须在校验步被拒绝: {err}"
    );

    // 5) 解压 + 单层根目录提升（对齐真实发布 zip 形态）。
    let staging = base.join("staging");
    extract_zip(&dest, &staging).expect("解压自制发布 zip");
    assert!(staging.join(EXE_NAME).exists(), "exe 必须提升到暂存根");
    assert!(
        staging.join("share/readme.txt").exists(),
        "share 内容一并提升"
    );
    assert!(
        !staging
            .join(format!("hermitix-twin-v{NEW_VERSION}-win64"))
            .exists(),
        "提升后旧版本目录不得残留"
    );

    let _ = std::fs::remove_dir_all(&base);
    // origin 在此 Drop：停止位 + 唤醒 accept，服务线程退出。
}
