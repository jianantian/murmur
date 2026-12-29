//! Presentation lock. Device credentials stay in LocalAuthentication.
use crate::{
    store::Capture,
    ui::{caption, theme::*},
};
use nsh_core::{platform::Lifecycle, prelude::*};
use std::path::PathBuf;

#[derive(Clone, Copy)]
pub struct Privacy {
    pub enabled: Signal<bool>,
    pub locked: Signal<bool>,
    pub busy: Signal<bool>,
    pub notice: Signal<&'static str>,
    epoch: Stored<u64>,
}
fn marker() -> Option<PathBuf> {
    data_dir().map(|p| p.join("privacy-lock"))
}

impl Privacy {
    pub fn new() -> Self {
        let enabled = cfg!(target_vendor = "apple")
            && marker().is_some_and(|p| {
                p.try_exists().unwrap_or_else(|error| {
                    // A non-directory cannot contain a marker or database. Let startup
                    // show its storage error. For access failures keep the gate closed.
                    error.kind() != std::io::ErrorKind::NotADirectory
                })
            });
        Self {
            enabled: signal(enabled),
            locked: signal(enabled),
            busy: signal(false),
            notice: signal(""),
            epoch: stored(0),
        }
    }
    pub fn lock(self) {
        if self.enabled.get_untracked() {
            dismiss_keyboard();
            self.locked.set(true);
        }
    }
    pub fn observe(self) {
        effect(move || {
            let phase = nsh_core::element::lifecycle();
            if phase == Lifecycle::Background {
                self.epoch.replace(self.epoch.get() + 1);
                self.lock();
            } else if phase == Lifecycle::Inactive && !self.busy.get_untracked() {
                self.lock();
            }
        });
    }
    pub fn verify(self, toggle: bool) {
        if self.busy.get_untracked() || toggle == self.locked.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.notice.set("");
        let epoch = self.epoch.get();
        spawn(async move {
            let success = authenticate().await;
            self.finish(toggle, epoch, success);
        });
    }
    fn finish(self, toggle: bool, epoch: u64, success: bool) {
        self.busy.set(false);
        if !success || epoch != self.epoch.get() {
            if nsh_core::element::lifecycle() != Lifecycle::Active {
                self.lock();
            }
            self.notice.set("验证未完成，请重试");
            return;
        }
        if toggle {
            let enable = !self.enabled.get_untracked();
            let saved = marker().is_some_and(|p| {
                if enable {
                    std::fs::write(p, b"1")
                } else {
                    std::fs::remove_file(p)
                }
                .is_ok()
            });
            if saved {
                self.enabled.set(enable)
            } else {
                self.notice.set("无法保存锁定设置")
            }
        } else {
            self.locked.set(false);
        }
    }
}

#[cfg(target_vendor = "apple")]
#[link(name = "LocalAuthentication", kind = "framework")]
unsafe extern "C" {}

#[cfg(target_vendor = "apple")]
async fn authenticate() -> bool {
    use objc2::{
        class, msg_send,
        rc::Retained,
        runtime::{AnyObject, Bool},
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    let sender = std::sync::Mutex::new(Some(tx));
    let reply = block2::RcBlock::new(move |ok: Bool, _error: *mut AnyObject| {
        if let Some(tx) = sender.lock().unwrap().take() {
            let _ = tx.send(ok.as_bool());
        }
    });
    // LAPolicyDeviceOwnerAuthentication includes the device passcode fallback.
    let context: Retained<AnyObject> = unsafe { msg_send![class!(LAContext), new] };
    unsafe {
        let reason: *mut AnyObject = msg_send![class!(NSString),stringWithUTF8String:c"验证身份以访问念念或更改隐私锁".as_ptr()];
        let _: () = msg_send![&*context,evaluatePolicy:2isize,localizedReason:reason,reply:&*reply];
    }
    rx.await.unwrap_or(false)
}

#[cfg(not(target_vendor = "apple"))]
async fn authenticate() -> bool {
    false
}

pub fn gate(state: Capture) -> impl IntoElement {
    let lock = state.privacy;
    view()
        .flex_1()
        .bg(PAPER)
        .items_center()
        .justify_center()
        .gap_3()
        .child(
            text("念念已锁定")
                .font_family(editorial_serif())
                .font_weight(FontWeight(600))
                .text_color(INK)
                .text_size(px(22.)),
        )
        .child(crate::ui::action_centered(
            "解锁念念",
            move || lock.busy.get(),
            move || state.owner.run(|| lock.verify(false)),
        ))
        .child(when(
            move || !lock.notice.get().is_empty(),
            move || caption(move || lock.notice.get()),
        ))
}

fn compact_action(
    label: &'static str,
    disabled: impl Fn() -> bool + 'static,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    glass_pill(crate::ui::theme::press_button(
        nsh_base::button()
            .accessibility_label(label)
            .on_press(run)
            .disabled(disabled)
            .h(move || {
                if is_desktop_wide() {
                    px(32.0)
                } else {
                    px(40.0)
                }
            })
            .px_3()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_1()
            .border_color(glass_hairline)
            .hover(|s| s.bg(hover_wash()))
            .focus_visible(|s| s.outline(px(2.0)).outline_color(RING))
            .disabled_style(|s| s.opacity(0.45)),
        0.96,
    ))
    .child(
        text(label)
            .text_size(px(13.0))
            .font_weight(FontWeight(500))
            .text_color(INK),
    )
}

pub fn settings(state: Capture) -> impl IntoElement {
    let export = state.export;
    let lock = state.privacy;
    let disabled =
        move || state.busy.get() || export.busy.get() || lock.busy.get() || !state.ready.get();
    let show_lock = cfg!(target_vendor = "apple");
    let show_export = cfg!(any(
        target_os = "ios",
        target_os = "macos",
        target_os = "windows",
        target_os = "linux"
    ));
    view()
        .rounded(card_radius)
        .border_curve(BorderCurve::Continuous)
        .bg(SURFACE)
        .border_1()
        .border_color(RULE)
        .child(when(
            move || show_lock,
            move || {
                view()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                view()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.0))
                                    .child(
                                        text("隐私锁")
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight(500))
                                            .text_color(INK),
                                    )
                                    .child(caption("离开后自动锁定")),
                            )
                            .child(
                                when(lock.enabled, move || {
                                    view()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .child(compact_action(
                                            "立即锁定",
                                            disabled,
                                            move || lock.lock(),
                                        ))
                                        .child(compact_action(
                                            "关闭隐私锁",
                                            disabled,
                                            move || state.owner.run(|| lock.verify(true)),
                                        ))
                                })
                                .otherwise(move || {
                                    compact_action("开启隐私锁", disabled, move || {
                                        state.owner.run(|| lock.verify(true))
                                    })
                                }),
                            ),
                    )
                    .child(when(
                        move || !lock.notice.get().is_empty(),
                        move || caption(move || lock.notice.get()),
                    ))
            },
        ))
        .child(when(
            move || show_lock && show_export,
            || view().mx_4().h(px(1.0)).bg(RULE),
        ))
        .child(when(
            move || show_export,
            move || {
                view()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                view()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.0))
                                    .child(
                                        text("导出记录")
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight(500))
                                            .text_color(INK),
                                    )
                                    .child(caption("未加密 ZIP 备份")),
                            )
                            .child(compact_action("导出记录", disabled, move || {
                                export.start(state)
                            })),
                    )
                    .child(when(
                        move || !export.message.get().is_empty(),
                        move || caption(move || export.message.get()),
                    ))
            },
        ))
}

#[cfg(all(test, target_vendor = "apple"))]
mod tests {
    use super::*;
    use nsh_engine::{EngineConfig, Root};
    use nsh_testing::Headless;
    #[component]
    fn AuthResults() -> impl IntoElement {
        let lock = Privacy::new();
        lock.finish(true, 0, false);
        assert!(!lock.enabled.get_untracked());
        lock.finish(true, 0, true);
        lock.lock();
        lock.finish(false, 0, false);
        assert!(lock.locked.get_untracked());
        lock.epoch.replace(1);
        lock.finish(false, 0, true);
        assert!(lock.locked.get_untracked());
        lock.finish(false, 1, true);
        assert!(!lock.locked.get_untracked());
        lock.finish(true, 1, false);
        assert!(lock.enabled.get_untracked());
        lock.finish(true, 1, true);
        assert!(!lock.enabled.get_untracked());
        text("验证完成")
    }
    #[test]
    fn authentication_rejects_stale_and_cancelled_results() -> Result<(), String> {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EngineConfig::new(Root::of::<AuthResults>());
        cfg.data_dir = Some(dir.path().to_owned());
        let mut app = Headless::start(cfg).unwrap();
        app.wait_for("验证完成")?;
        assert!(!dir.path().join("privacy-lock").exists());
        Ok(())
    }
}
