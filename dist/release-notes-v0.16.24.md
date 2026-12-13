# v0.16.24 发布说明（2026-12-14）

## 修复设置页一大片空白（用户实测反馈）

旧实现 build_settings_page 与 sec_header **各建了一份**脚手架（error_label + ScrolledWindow + form），
页面上挂着两个 vexpand=true 的滚动区，第二个是空的却把页面高度对半吃掉 ——
设置项全部挤在上半屏，下半屏大片空白，页首标题跑到页面底部。

本版起脚手架只由 sec_header 创建一份，build_settings_page 直接取用（save / form / error_label / scroll 四个句柄）。

## 随版修复（发布链）

- UI验收清单.md 母件超 15,360 B → 按规则 22 拆出 v0.16.14~v0.16.18 段到专题件

## 质量门禁

- cargo test 单线程 428 passed / 0 failed / 2 ignored；clippy 0 warning；fmt exit 0
