// ui 的input段（按规则 22 从 ui.rs 拆出）。

use super::*;

pub(crate) fn gdk_button_to_proto(button: u32) -> Option<u8> {
    match button {
        1 => Some(0),
        2 => Some(2),
        3 => Some(1),
        8 => Some(3),
        9 => Some(4),
        _ => None,
    }
}
/// 键鼠回传采集（观看页生效；与画面同一加密通道回传注入）。
pub(crate) fn attach_input(app: &AppRef, win: &ApplicationWindow) {
    let normalize = |app: &AppRef, x: f64, y: f64| -> (f32, f32) {
        let cw = app.watch_picture.width() as f64;
        let ch = app.watch_picture.height() as f64;
        // R6 P2（v0.11）：复制模式下画面铺满（content_fit=FILL），坐标映射
        // 必须同步切铺满算法——否则渲染矩形与映射假想矩形错位=鼠标漂移。
        if app.mirror_fill.get() {
            return map_to_frame_fill(x, y, cw, ch);
        }
        let (fw, fh) = app.frame_size.get();
        map_to_frame(x, y, cw, ch, fw as f64, fh as f64)
    };
    let send = |app: &AppRef, ev: hermitix_core::InputEvent| {
        if app.page.get() != PAGE_WATCH {
            return;
        }
        let target = app.input_target.borrow().clone();
        if let Some(rt) = app.runtime.borrow().as_ref() {
            if let Err(e) = rt.send_input(ev, &target) {
                tracing::debug!("输入回传失败（未连接时可忽略）: {e}");
            }
        }
    };
    let click = GestureClick::new();
    {
        let app = app.clone();
        let press = click.clone();
        let press_state = press.clone();
        press.connect_pressed(move |_, _n, x, y| {
            // R3 P1：触摸源由 GestureDrag→Touch 通道全权处理，此处只响应
            // 鼠标（触摸事件再走 Mouse 路径会双发：点按变双击）。
            if press_state
                .current_event()
                .and_then(|e| e.device())
                .is_some_and(|d| d.source() == gtk4::gdk::InputSource::Touchscreen)
            {
                return;
            }
            let Some(b) = gdk_button_to_proto(press_state.current_button()) else {
                // 侧键 8/9 之外的按钮（含滚轮 4/5）不映射——不再把未知键
                // 折叠成左键（v0.43.2 修复：侧键曾被当左键发出去）。
                return;
            };
            let (nx, ny) = normalize(&app, x, y);
            send(&app, hermitix_core::InputEvent::MouseMove { nx, ny });
            send(
                &app,
                hermitix_core::InputEvent::MouseButton {
                    button: b,
                    down: true,
                },
            );
        });
    }
    {
        let app = app.clone();
        let release = click.clone();
        let release_state = release.clone();
        release.connect_released(move |_, _n, x, y| {
            // R3 P1：同 pressed——触摸源短路，防双发。
            if release_state
                .current_event()
                .and_then(|e| e.device())
                .is_some_and(|d| d.source() == gtk4::gdk::InputSource::Touchscreen)
            {
                return;
            }
            let Some(b) = gdk_button_to_proto(release_state.current_button()) else {
                return;
            };
            let (nx, ny) = normalize(&app, x, y);
            send(&app, hermitix_core::InputEvent::MouseMove { nx, ny });
            send(
                &app,
                hermitix_core::InputEvent::MouseButton {
                    button: b,
                    down: false,
                },
            );
        });
    }
    app.watch_picture.add_controller(click);
    let motion = EventControllerMotion::new();
    {
        let app = app.clone();
        motion.connect_motion(move |_, x, y| {
            // 沉浸态：鼠标一动就重新显示浮动退出条并重启淡出计时（4s 后自动藏）。
            if app.immersive.get().is_immersive() && !app.immersive_hint.is_visible() {
                app.immersive_hint.set_visible(true);
                app.schedule_immersive_hint_fade();
            }
            // P4 组合工具条：沉浸态随同一 motion 唤起，静止后与退出条同节律
            // 淡出（Q2 拍板「不引入新全局悬浮层」；常规态本来就常显，不受影响）。
            if app.immersive.get().is_immersive() && !app.combo_overlay.is_visible() {
                app.combo_overlay.set_visible(true);
                app.schedule_immersive_hint_fade();
            }
            let (nx, ny) = normalize(&app, x, y);
            send(&app, hermitix_core::InputEvent::MouseMove { nx, ny });
        });
    }
    app.watch_picture.add_controller(motion);
    let scroll = EventControllerScroll::new(
        gtk4::EventControllerScrollFlags::VERTICAL | gtk4::EventControllerScrollFlags::HORIZONTAL,
    );
    {
        let app = app.clone();
        scroll.connect_scroll(move |_, dx, dy| {
            let vx = if dx >= 0.0 { dx.ceil() } else { dx.floor() };
            let vy = if dy >= 0.0 { dy.ceil() } else { dy.floor() };
            if vx != 0.0 || vy != 0.0 {
                send(
                    &app,
                    hermitix_core::InputEvent::Scroll {
                        dx: vx as i32,
                        dy: vy as i32,
                    },
                );
            }
            glib::Propagation::Proceed
        });
    }
    app.watch_picture.add_controller(scroll);

    // R3 P1（v0.6）：触摸点按/拖动采集（GestureDrag，仅触摸源）→ Touch 事件
    // 回传（Down/Move/Up），主机端单指→鼠标移动+左键注入（策略表）。
    // 触摸不再走 GestureClick（其回调过滤触摸源，防同一操作双发）；鼠标行为
    // 完全不回归（本控制器对鼠标源事件短路）。双指手势/长按右键属 P2（v0.7）。
    let drag = GestureDrag::new();
    // 三闭包共享的拖动态（Rc<Cell>，控制器闭包要求 'static）。
    let touch_dragging = std::rc::Rc::new(std::cell::Cell::new(false));
    let touch_begin = std::rc::Rc::new(std::cell::Cell::new((0.0f64, 0.0f64)));
    {
        let app = app.clone();
        let drag_probe = drag.clone();
        let dragging = touch_dragging.clone();
        let begin_pos = touch_begin.clone();
        drag.connect_drag_begin(move |_, x, y| {
            // 仅触摸源生效；鼠标按下由 GestureClick 处理。
            let touch = drag_probe
                .current_event()
                .and_then(|e| e.device())
                .is_some_and(|d| d.source() == gtk4::gdk::InputSource::Touchscreen);
            if !touch || dragging.get() {
                // 已在拖动中又来新序列（第二指按下）→ 本序列忽略（v0.6 单指语义）。
                return;
            }
            dragging.set(true);
            begin_pos.set((x, y));
            let (nx, ny) = normalize(&app, x, y);
            send(
                &app,
                hermitix_core::InputEvent::Touch {
                    id: 0,
                    phase: hermitix_core::TouchPhase::Down,
                    nx,
                    ny,
                    pressure: 1.0,
                },
            );
        });
    }
    {
        let app = app.clone();
        let dragging = touch_dragging.clone();
        let begin_pos = touch_begin.clone();
        drag.connect_drag_update(move |_, dx, dy| {
            if !dragging.get() {
                return;
            }
            let (bx, by) = begin_pos.get();
            let (x, y) = (bx + dx, by + dy);
            let (nx, ny) = normalize(&app, x, y);
            send(
                &app,
                hermitix_core::InputEvent::Touch {
                    id: 0,
                    phase: hermitix_core::TouchPhase::Move,
                    nx,
                    ny,
                    pressure: 1.0,
                },
            );
        });
    }
    {
        let app = app.clone();
        let dragging = touch_dragging.clone();
        let begin_pos = touch_begin.clone();
        drag.connect_drag_end(move |_, dx, dy| {
            if !dragging.get() {
                return;
            }
            dragging.set(false);
            let (bx, by) = begin_pos.get();
            let (x, y) = (bx + dx, by + dy);
            let (nx, ny) = normalize(&app, x, y);
            send(
                &app,
                hermitix_core::InputEvent::Touch {
                    id: 0,
                    phase: hermitix_core::TouchPhase::Up,
                    nx,
                    ny,
                    pressure: 1.0,
                },
            );
        });
    }
    app.watch_picture.add_controller(drag);

    // 键盘：窗口级采集，仅在观看页回传（PIN 框输入不受影响——非观看页直接短路）。
    // P2 三层归一：L0 本地层拦截（KEY_LOCAL_RESERVED）→ 组合路径 Chord（协议 v2，
    // 修 A2 修饰丢失）→ 存量 Key 直通（P3 起映射经结构化 KeyBinding 表解析，
    // 单键改名语义由 from=单键 条目自然表达，零回归）。修饰态由
    // Core 层 ModState 状态机维护（按下入集/松开出集/失焦清空）。
    let mod_state = std::rc::Rc::new(std::cell::RefCell::new(ModState::new()));
    // 组合按下时刻的修饰快照（协议键名 → 发送 Chord 时用的 mods）：释放时必须
    // 用同一快照发对称 Up（用户先松修饰后松主键时，实时快照已丢修饰，主机侧
    // 修饰键会卡住不放——组合原子原则要求 Down/Up 成对同修饰）。
    let combo_mods: std::rc::Rc<std::cell::RefCell<BTreeMap<String, Mods>>> =
        std::rc::Rc::new(std::cell::RefCell::new(BTreeMap::new()));
    {
        // 窗口失焦清空修饰集（防「按住 Ctrl 切走再回来」粘滞）。
        let mod_state = mod_state.clone();
        win.connect_is_active_notify(move |w| {
            if !w.is_active() {
                mod_state.borrow_mut().clear();
            }
        });
    }
    let key = EventControllerKey::new();
    {
        let app = app.clone();
        let mod_state = mod_state.clone();
        let combo_mods = combo_mods.clone();
        key.connect_key_pressed(move |_, k, _code, _mods| {
            let Some(name) = key_name(&k) else {
                return glib::Propagation::Proceed;
            };
            let immersive = app.immersive.get().is_immersive();
            // L0 本地层：命中即本地消费（沉浸态 ESC 另需触发退出动作）。
            if is_local_reserved(mod_state.borrow().snapshot(), &name, immersive) {
                if name == "esc" && immersive {
                    app.set_immersive(ImmersiveMode::Windowed);
                }
                return glib::Propagation::Stop;
            }
            // 修饰键：进状态机（重复键入幂等），不下发远端——组合内修饰随
            // 非修饰键按下时刻的快照以 Chord 一次性送达（组合原子原则）。
            if hermitix_core::modifier_for_key(&name).is_some() {
                mod_state.borrow_mut().press(&name);
                return glib::Propagation::Proceed;
            }
            let bindings = app.config.borrow().keybindings.clone();
            match plan_key_event(&name, mod_state.borrow().snapshot(), false, &bindings) {
                Some(KeyFlow::Consume) | None => {}
                Some(KeyFlow::Passthrough { mapped }) => {
                    send(
                        &app,
                        hermitix_core::InputEvent::Key {
                            key: mapped,
                            down: true,
                        },
                    );
                }
                Some(KeyFlow::Combo { mods, mapped }) => {
                    combo_mods.borrow_mut().insert(name.clone(), mods);
                    send(
                        &app,
                        hermitix_core::InputEvent::Chord {
                            mods,
                            key: Some(mapped),
                            phase: hermitix_core::Phase::Down,
                        },
                    );
                }
            }
            glib::Propagation::Proceed
        });
    }
    {
        let app = app.clone();
        let mod_state = mod_state.clone();
        let combo_mods = combo_mods.clone();
        key.connect_key_released(move |_, k, _code, _mods| {
            let Some(name) = key_name(&k) else {
                return;
            };
            let immersive = app.immersive.get().is_immersive();
            // L0：本地消费的键（F11 / 沉浸态 ESC）不产生远端事件。
            if is_local_reserved(hermitix_core::Mods::default(), &name, immersive) {
                return;
            }
            // 修饰键：出集（不影响已发出的组合——快照在按下时刻已固化）。
            if hermitix_core::modifier_for_key(&name).is_some() {
                mod_state.borrow_mut().release(&name);
                return;
            }
            let bindings = app.config.borrow().keybindings.clone();
            // 释放侧取按下时刻登记的修饰快照（先松修饰后松主键也不丢修饰）。
            let press_mods = combo_mods.borrow_mut().remove(&name);
            match plan_key_event(&name, hermitix_core::Mods::default(), false, &bindings) {
                Some(KeyFlow::Passthrough { mapped }) => {
                    send(
                        &app,
                        hermitix_core::InputEvent::Key {
                            key: mapped,
                            down: false,
                        },
                    );
                }
                Some(KeyFlow::Combo { mapped, .. }) => {
                    let mods = press_mods.unwrap_or_default();
                    send(
                        &app,
                        hermitix_core::InputEvent::Chord {
                            mods,
                            key: Some(mapped),
                            phase: hermitix_core::Phase::Up,
                        },
                    );
                }
                Some(KeyFlow::Consume) | None => {}
            }
        });
    }
    win.add_controller(key);
}

/// gdk 键值 → 注入器键名（对齐 hermitix_input::key_from_name）。
pub(crate) fn key_name(key: &gtk4::gdk::Key) -> Option<String> {
    use gtk4::gdk::Key;
    if let Some(c) = key.to_unicode() {
        if c.is_ascii_alphanumeric() {
            return Some(c.to_ascii_lowercase().to_string());
        }
        // Ctrl+A..Z 的 Unicode 是 U+0001..U+001A，而不是字母本身。
        let code = c as u32;
        if (1..=26).contains(&code) {
            return Some((b'a' + code as u8 - 1).to_string());
        }
    }
    let name = if *key == Key::Return || *key == Key::KP_Enter {
        "enter"
    } else if *key == Key::space {
        "space"
    } else if *key == Key::Escape {
        "esc"
    } else if *key == Key::Tab {
        "tab"
    } else if *key == Key::BackSpace {
        "backspace"
    } else if *key == Key::Shift_L || *key == Key::Shift_R {
        "shift"
    } else if *key == Key::Control_L || *key == Key::Control_R {
        "ctrl"
    } else if *key == Key::Alt_L || *key == Key::Alt_R {
        "alt"
    } else if *key == Key::Super_L || *key == Key::Super_R {
        "win"
    } else if *key == Key::Up {
        "up"
    } else if *key == Key::Down {
        "down"
    } else if *key == Key::Left {
        "left"
    } else if *key == Key::Right {
        "right"
    } else if *key == Key::F1 {
        "f1"
    } else if *key == Key::F2 {
        "f2"
    } else if *key == Key::F3 {
        "f3"
    } else if *key == Key::F4 {
        "f4"
    } else if *key == Key::F5 {
        "f5"
    } else if *key == Key::F6 {
        "f6"
    } else if *key == Key::F7 {
        "f7"
    } else if *key == Key::F8 {
        "f8"
    } else if *key == Key::F9 {
        "f9"
    } else if *key == Key::F10 {
        "f10"
    } else if *key == Key::F11 {
        "f11"
    } else if *key == Key::F12 {
        "f12"
    } else if *key == Key::Home {
        "home"
    } else if *key == Key::End {
        "end"
    } else if *key == Key::Page_Up {
        "pageup"
    } else if *key == Key::Page_Down {
        "pagedown"
    } else if *key == Key::Insert {
        "insert"
    } else if *key == Key::Delete {
        "delete"
    } else if *key == Key::KP_0 {
        "kp_0"
    } else if *key == Key::KP_1 {
        "kp_1"
    } else if *key == Key::KP_2 {
        "kp_2"
    } else if *key == Key::KP_3 {
        "kp_3"
    } else if *key == Key::KP_4 {
        "kp_4"
    } else if *key == Key::KP_5 {
        "kp_5"
    } else if *key == Key::KP_6 {
        "kp_6"
    } else if *key == Key::KP_7 {
        "kp_7"
    } else if *key == Key::KP_8 {
        "kp_8"
    } else if *key == Key::KP_9 {
        "kp_9"
    } else {
        return None;
    };
    Some(name.to_string())
}
