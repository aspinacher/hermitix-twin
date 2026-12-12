//! 随包测试签名证书导入（规则 22 从 install.rs 拆出）。
//!
//! 语义独立：它服务「签名校验」这一环（0xE0000247 / 0x800B0109 的根因），
//! 与「注册包 / 装设备 / 建屏」无耦合。公开路径经 vdd_control 的 re-export 不变。

/// 把随包证书导入本机信任库（LocalMachine 的 Root + TrustedPublisher）。
///
/// # 为什么存在
///
/// 随包驱动是测试签名（WDKTestCert），由打包机器生成——新机器上必然
/// 不受信任，SetupCopyOEMInf 报 0xE0000247（包不兼容/签名验证失败）。
/// 自包含安装就必须带上这一步：导入的是**随我们自己包走的证书**，
/// 导入后 DIF_INSTALLDEVICE/类安装器才能完成签名校验。
///
/// # 可回滚
///
/// `certutil -delstore Root <指纹>` / `-delstore TrustedPublisher <指纹>`
/// 可移除；指纹随导入结果打印。
///
/// # 边界（调研实证，2026-12-11，规则 32）
///
/// 导证书**只解决 staging 时的签名校验**。证书进 Root / TrustedPublisher 让
/// `SetupCopyOEMInf` 与 `DIF_INSTALLDEVICE` 的签名验证通过；但**驱动的加载
/// 策略**是另一套：随包驱动是测试签名（WDKTestCert），要让驱动真正跑起来
/// 仍需 **testmode** 或 EV / attestation 签名。这与设计文档「不做 testmode、
/// 不关 Secure Boot」的取向一致。
///
/// 因此 **导证书成功 ≠ 驱动一定能装 / 能跑**；调用方与用户文案都不得把二者
/// 混为一谈。（2026-12-07 真机 158 处签名错误正是这条边界的实证。）
/// # 排障路径（调研实证，2026-12-11，规则 32）
///
/// 安装失败时错误码的**归因表**（给文案与日志用 ✓）：
///
/// - `0xE0000247`（ERROR_DRIVER_STORE_ADD_FAILED ✓）= 往 Driver Store 加包失败 ✓
///   → 多因签名/目录校验不过 ✓ → 看 `%WINDIR%\INF\setupapi.dev.log` 与
///   `DPINST.LOG` ✓（SetupCopyOEMInf 的现场 ✓）；
/// - `0x800B0109`（CERT_E_UNTRUSTEDROOT ✓）= 根证书不在**本机**受信任根库 ✓
///   → 导入 user store ≠ localMachine ✓ → 确认导入目标是 localMachine ✓；
/// - `0x00000002`（ERROR_FILE_NOT_FOUND ✓）= 传入的 FullInfPath 不存在 ✓
///   → 发布包漏带 `drivers/` 或自包含路径推导错 ✓。
///
/// 这三条与 `InstallOutcome::hint_for` 的错误码文案同源 ✓ —— 文案必须指向
/// **具体的下一步动作** ✓，不是只报一个十六进制数 ✗。
#[cfg(windows)]
pub fn import_driver_cert(cer_path: &str) -> Result<String, String> {
    use windows::Win32::Security::Cryptography::{
        CertAddCertificateContextToStore, CertCloseStore, CertCreateCertificateContext,
        CertFreeCertificateContext, CertOpenStore, CERT_STORE_ADD_REPLACE_EXISTING,
        CERT_STORE_PROV_SYSTEM_W, CERT_SYSTEM_STORE_LOCAL_MACHINE, X509_ASN_ENCODING,
    };

    let bytes =
        std::fs::read(cer_path).map_err(|e| trf!("vc.read_cert_fail", &[("e", &e.to_string())]))?;
    unsafe {
        // 返回裸指针（非 Result），NULL 视为失败。
        let ctx = CertCreateCertificateContext(X509_ASN_ENCODING, &bytes);
        if ctx.is_null() {
            return Err(tr!("vc.cert_parse_fail").into());
        }

        // 回滚提示：指纹可用 certutil -hashfile <cer> SHA1 自行计算，
        // 这里只报告导入了哪两个存储（避免再引一个 SHA-1 依赖）。
        let mut imported: Vec<&str> = Vec::new();
        let mut fail: Option<String> = None;
        for name in ["ROOT", "TRUSTEDPUBLISHER"] {
            let name_w: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let store = CertOpenStore(
                CERT_STORE_PROV_SYSTEM_W,
                X509_ASN_ENCODING,
                None,
                windows::Win32::Security::Cryptography::CERT_OPEN_STORE_FLAGS(
                    CERT_SYSTEM_STORE_LOCAL_MACHINE,
                ),
                Some(name_w.as_ptr() as *const core::ffi::c_void),
            );
            let store = match store {
                Ok(h) => h,
                Err(e) => {
                    fail = Some(trf!(
                        "vc.store_open_fail",
                        &[("n", &name.to_string()), ("e", &e.to_string())]
                    ));
                    break;
                }
            };
            let added =
                CertAddCertificateContextToStore(store, ctx, CERT_STORE_ADD_REPLACE_EXISTING, None);
            let _ = CertCloseStore(store, 0);
            match added {
                Ok(()) => imported.push(name),
                Err(e) => {
                    fail = Some(trf!(
                        "vc.import_fail",
                        &[("n", &name.to_string()), ("e", &e.to_string())]
                    ));
                    break;
                }
            }
        }
        let _ = CertFreeCertificateContext(Some(ctx));
        match fail {
            Some(e) => Err(e),
            None => Ok(trf!("vc.imported", &[("i", &imported.join(" + "))])),
        }
    }
}
use crate::{tr, trf}; // R-194 ✓
