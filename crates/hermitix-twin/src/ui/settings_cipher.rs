//! 设置页分节：加密算法（按规则 22 从 `ui.rs` 拆出：单文件 ≤800 行）。
//!
//! 分节只做两件事：搭建本节控件、登记本节的**采集闭包**（控件 → 配置值）。
//! 保存由 `settings_save.rs` 统一执行各节闭包（先全部校验、再落盘）。

use super::*;
use gtk4::prelude::*;

pub(crate) fn sec_cipher(
    app: &AppRef,
    form: gtk4::Box,
    scroll: gtk4::ScrolledWindow,
    general_card: gtk4::Box,
    general_box: gtk4::Box,
    collectors: &mut Vec<SettingCollector>,
) {
    // ---- v0.14.0 加密算法（R5）----
    // 两端必须一致，否则解密必然失败。因此这里是「本端策略」：主机按它与对端
    // 能力位协商，客户端上报自己支持的位。无共同算法时连接被明确拒绝，
    // **绝不降级明文**——加密是安全边界。
    // 本节需要配置快照（借条只在本节内有效，避免与后续 borrow_mut 重叠）。
    let cfg = app.config.borrow();
    let cipher_combo = ComboBoxText::new();
    cipher_combo.append(Some("auto"), &tr!("opt.cipher.cipher.auto"));
    cipher_combo.append(Some("aes"), &tr!("opt.cipher.cipher.aes"));
    cipher_combo.append(Some("chacha"), &tr!("opt.cipher.cipher.chacha"));
    cipher_combo.set_active_id(Some(match cfg.cipher_choice {
        hermitix_core::CipherChoice::Auto => "auto",
        hermitix_core::CipherChoice::Aes256Gcm => "aes",
        hermitix_core::CipherChoice::ChaCha20Poly1305 => "chacha",
    }));
    setting_row(&general_box, "加密算法", &cipher_combo);
    block_scroll_warp(&cipher_combo, &scroll);
    let cipher_hint = Label::new(None);
    cipher_hint.set_xalign(0.0);
    cipher_hint.set_wrap(true);
    cipher_hint.set_css_classes(&["muted"]);
    cipher_hint.set_text(
    "自动档在本机有 AES 硬件加速时选 AES-256-GCM（更快），否则 ChaCha20-Poly1305。强制档若对端不支持会拒绝连接，不会悄悄换成别的算法，也不会降级成不加密。"
);
    general_box.append(&cipher_hint);
    drop(cfg);
    form.append(&general_card);

    // R-22：本节采集闭包（加密算法：只写配置，握手时由两端协商）。
    collectors.push(std::boxed::Box::new({
        let cipher_combo = cipher_combo.clone();
        move |cfg: &mut Config| {
            cfg.cipher_choice = match cipher_combo.active_id().as_deref() {
                Some("aes") => hermitix_core::CipherChoice::Aes256Gcm,
                Some("chacha") => hermitix_core::CipherChoice::ChaCha20Poly1305,
                _ => hermitix_core::CipherChoice::Auto,
            };
            Ok(())
        }
    }));
}
