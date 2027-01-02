//! Presentation lock. Device credentials stay in LocalAuthentication.
use crate::{
    store::Capture,
    ui::{
        caption, icons, motion,
        settings::{glass_switch, settings_divider, settings_row_button},
        theme::*,
    },
};
use nsh_base::button;
use nsh_core::{platform::Lifecycle, prelude::*};
use std::path::PathBuf;

#[derive(Clone, Copy)]
pub struct Privacy {
    pub enabled: Signal<bool>,
    pub locked: Signal<bool>,
    pub unlocking: Signal<bool>,
    pub busy: Signal<bool>,
    pub notice: Signal<&'static str>,
    pub shake_seq: Signal<u64>,
    gate_mounted: Stored<bool>,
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
            unlocking: signal(false),
            busy: signal(false),
            notice: signal(""),
            shake_seq: signal(0),
            gate_mounted: stored(false),
            epoch: stored(0),
        }
    }
    pub fn lock(self) {
        if self.enabled.get_untracked() {
            dismiss_keyboard();
            self.unlocking.set(false);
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
        if self.busy.get_untracked()
            || self.unlocking.get_untracked()
            || toggle == self.locked.get_untracked()
        {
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
            self.notice.set("privacy.auth_incomplete");
            if !toggle && self.locked.get_untracked() {
                self.shake_seq.update(|n| *n += 1);
            }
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
                self.notice.set("privacy.save_lock_failed")
            }
        } else if reduce_motion() || !self.gate_mounted.get() {
            self.unlocking.set(false);
            self.locked.set(false);
        } else {
            self.unlocking.set(true);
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
        let reason_cstr = std::ffi::CString::new(crate::i18n::tr("privacy.auth_reason"))
            .unwrap_or_else(|_| std::ffi::CString::new("Authenticate").unwrap());
        let reason: *mut AnyObject =
            msg_send![class!(NSString),stringWithUTF8String:reason_cstr.as_ptr()];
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
    let host_owner = Owner::current();
    lock.gate_mounted.replace(true);
    cleanup(move || {
        lock.gate_mounted.replace(false);
    });

    // 4-beat Apple Liquid Glass motion choreography (strictly reusing existing Murmur elements):
    // 1. Staggered enter: brand_mark -> titles -> compact Liquid Glass unlock capsule
    // 2. Verifying breath directly on `brand_mark`
    // 3. Damped horizontal micro-shake on auth cancel/failure (non-jumping error slot)
    // 4. Soft curtain lift on successful unlock straight into the untouched main app
    let gate_motion = nsh_core::prelude::motion();
    let hero_motion = nsh_core::prelude::motion();
    let mark_motion = nsh_core::prelude::motion().entering(motion::lock_mark_enter());
    let titles_motion = nsh_core::prelude::motion().entering(motion::stagger_enter(60.0));
    let action_motion = nsh_core::prelude::motion().entering(motion::stagger_enter(110.0));
    let pill_motion = nsh_core::prelude::motion();

    // Beat 2: Calm brand_mark breathing while LocalAuthentication is in progress
    // (keep running during Lifecycle::Inactive while Face ID / Touch ID sheet is visible;
    // pause on Lifecycle::Background or when reduce_motion() is enabled).
    let was_busy = stored(false);
    effect(move || {
        let busy = lock.busy.get();
        let allowed = !reduce_motion() && nsh_core::element::lifecycle() != Lifecycle::Background;
        if busy && allowed {
            was_busy.replace(true);
            let _ = mark_motion
                .animation(motion::lock_verifying_breath())
                .looped(None)
                .start();
        } else if was_busy.get() {
            was_busy.replace(false);
            mark_motion.stop();
            if !lock.unlocking.get_untracked() {
                let _ = mark_motion.play(motion::lock_rest_settle());
            }
        }
    });

    // Beat 3: iOS-style damped horizontal micro-shake + error haptic on cancel/failure.
    let seen_shake = stored(lock.shake_seq.get_untracked());
    effect(move || {
        let seq = lock.shake_seq.get();
        if seq > seen_shake.get() {
            seen_shake.replace(seq);
            haptic(Haptic::Notification(HapticNotification::Error));
            let _ = pill_motion.play(motion::auth_shake());
        }
    });

    // Beat 4: Coordinated curtain-lift reveal directly into the untouched main app.
    // If re-locked mid-exit (e.g. backgrounded during the 300ms fade), restore every layer to rest.
    let was_unlocking = stored(false);
    effect(move || {
        if lock.unlocking.get() {
            was_unlocking.replace(true);
            mark_motion.stop();
            let _ = hero_motion.play(motion::lock_hero_exit());
            let _ = action_motion.play(motion::lock_action_exit());
            let done = gate_motion.play(motion::lock_gate_exit());
            host_owner.run(move || {
                spawn(async move {
                    let _ = done.await;
                    if lock.unlocking.get_untracked() {
                        lock.unlocking.set(false);
                        lock.locked.set(false);
                    }
                });
            });
        } else if was_unlocking.get() {
            was_unlocking.replace(false);
            if lock.locked.get_untracked() {
                gate_motion.reset();
                hero_motion.reset();
                action_motion.reset();
                mark_motion.reset();
            }
        }
    });

    // Desktop ergonomics: press Enter or Space on the lock screen to trigger Touch ID.
    let trigger_unlock = move || state.owner.run(|| lock.verify(false));
    on_key_with(
        "enter",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| trigger_unlock(),
    );
    on_key_with(
        "space",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| trigger_unlock(),
    );

    let unlock_disabled = move || lock.busy.get() || lock.unlocking.get();
    let unlock_capsule = move || {
        view().bind_motion(&pill_motion).window_drag(false).child(
            glass_pill(press_button(
                button()
                    .test_id(crate::test_ids::PRIVACY_UNLOCK)
                    .accessibility_label(crate::i18n::a11y("privacy.unlock"))
                    .disabled(unlock_disabled)
                    .on_press(trigger_unlock)
                    .min_w(move || {
                        if is_desktop_wide() {
                            px(128.0)
                        } else {
                            px(144.0)
                        }
                    })
                    .h(move || {
                        if is_desktop_wide() {
                            px(40.0)
                        } else {
                            px(46.0)
                        }
                    })
                    .px(move || {
                        if is_desktop_wide() {
                            px(28.0)
                        } else {
                            px(36.0)
                        }
                    })
                    .rounded_full()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(hover_wash()))
                    .disabled_style(|s| s.opacity(0.60))
                    .focus_visible(|s| s.outline(px(2.0)).outline_color(RING)),
                0.93,
            ))
            .child(
                text(move || {
                    crate::i18n::tr(if lock.busy.get() {
                        "privacy.verifying"
                    } else {
                        "privacy.unlock"
                    })
                })
                .text_size(px(14.5))
                .font_weight(FontWeight(500))
                .text_color(INK),
            ),
        )
    };

    let hero_block = move || {
        view()
            .bind_motion(&hero_motion)
            .items_center()
            .justify_center()
            .gap_4()
            .child(
                view().bind_motion(&mark_motion).child(
                    when(is_desktop_wide, || icons::brand_mark(44.0))
                        .otherwise(|| icons::brand_mark(48.0)),
                ),
            )
            .child(
                view()
                    .bind_motion(&titles_motion)
                    .items_center()
                    .gap(px(6.0))
                    .pt_1()
                    .child(
                        text(crate::i18n::s("privacy.locked_title"))
                            .font_family(editorial_serif())
                            .font_weight(FontWeight(600))
                            .text_color(INK)
                            .text_size(px(22.0))
                            .text_center(),
                    )
                    .child(
                        text(crate::i18n::s("privacy.locked_subtitle"))
                            .text_size(px(13.5))
                            .text_color(MUTED)
                            .text_center(),
                    ),
            )
    };

    let action_block = move || {
        view()
            .bind_motion(&action_motion)
            .w_full()
            .items_center()
            .gap(px(10.0))
            .child(unlock_capsule())
            .child(
                view()
                    .min_h(px(20.0))
                    .px_4()
                    .items_center()
                    .justify_center()
                    .child(when(
                        move || !lock.notice.get().is_empty(),
                        move || {
                            let enter =
                                nsh_core::prelude::motion().entering(motion::streaming_settle());
                            text(move || crate::i18n::tr(lock.notice.get()))
                                .bind_motion(&enter)
                                .text_size(px(12.5))
                                .text_color(ERROR)
                                .text_center()
                        },
                    )),
            )
    };

    view()
        .test_id(crate::test_ids::PRIVACY_GATE)
        .bind_motion(&gate_motion)
        .flex_1()
        .bg(PAPER)
        .window_drag(true)
        .p_safe_area()
        .items_center()
        .child(
            view().flex_1().w_full().px(px(28.0)).items_center().child(
                when(is_desktop_wide, move || {
                    view()
                        .flex_1()
                        .w_full()
                        .items_center()
                        .justify_center()
                        .gap(px(28.0))
                        .pb_8()
                        .child(hero_block())
                        .child(action_block())
                })
                .otherwise(move || {
                    view()
                        .flex_1()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .pt_4()
                        .pb_8()
                        .child(
                            view()
                                .flex_1()
                                .items_center()
                                .justify_center()
                                .pb_6()
                                .child(hero_block()),
                        )
                        .child(action_block())
                }),
            ),
        )
}

pub fn has_settings_rows() -> bool {
    cfg!(target_vendor = "apple")
        || cfg!(any(
            target_os = "ios",
            target_os = "macos",
            target_os = "windows",
            target_os = "linux"
        ))
}

/// Unified inset-grouped Settings rows for Privacy Lock and Export (no bespoke pill buttons):
/// - Privacy Lock uses the same `glass_switch` row as every other boolean preference, and when
///   enabled smoothly reveals a standard "Lock Now" action row directly beneath it.
/// - Export uses the same full-row chevron action style as Advanced Data / Reconcile History.
pub fn settings_rows(state: Capture) -> impl IntoElement {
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
    let lock_enabled = move || lock.enabled.get();

    view()
        .child(when(
            move || show_lock,
            move || {
                view()
                    .child(
                        when(lock_enabled, move || {
                            settings_row_button(
                                crate::test_ids::PRIVACY_DISABLE_LOCK,
                                "privacy.lock_title",
                                disabled,
                                move || state.owner.run(|| lock.verify(true)),
                            )
                            .selected(lock_enabled)
                            .child(
                                view()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.0))
                                    .child(
                                        text(crate::i18n::s("privacy.lock_title"))
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight(500))
                                            .text_color(INK),
                                    )
                                    .child(caption(crate::i18n::s("privacy.lock_subtitle")))
                                    .child(when(
                                        move || !lock.notice.get().is_empty(),
                                        move || {
                                            text(move || crate::i18n::tr(lock.notice.get()))
                                                .text_size(px(12.5))
                                                .text_color(ERROR)
                                        },
                                    )),
                            )
                            .child(glass_switch(lock_enabled))
                        })
                        .otherwise(move || {
                            settings_row_button(
                                crate::test_ids::PRIVACY_ENABLE_LOCK,
                                "privacy.lock_title",
                                disabled,
                                move || state.owner.run(|| lock.verify(true)),
                            )
                            .selected(lock_enabled)
                            .child(
                                view()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.0))
                                    .child(
                                        text(crate::i18n::s("privacy.lock_title"))
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight(500))
                                            .text_color(INK),
                                    )
                                    .child(caption(crate::i18n::s("privacy.lock_subtitle")))
                                    .child(when(
                                        move || !lock.notice.get().is_empty(),
                                        move || {
                                            text(move || crate::i18n::tr(lock.notice.get()))
                                                .text_size(px(12.5))
                                                .text_color(ERROR)
                                        },
                                    )),
                            )
                            .child(glass_switch(lock_enabled))
                        }),
                    )
                    .child(when(lock_enabled, move || {
                        view().child(settings_divider()).child(
                            settings_row_button(
                                crate::test_ids::PRIVACY_LOCK_NOW,
                                "privacy.lock_now",
                                disabled,
                                move || lock.lock(),
                            )
                            .child(
                                text(crate::i18n::s("privacy.lock_now"))
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight(500))
                                    .text_color(INK),
                            )
                            .child(icons::lock(MUTED)),
                        )
                    }))
            },
        ))
        .child(when(move || show_lock && show_export, settings_divider))
        .child(when(
            move || show_export,
            move || {
                settings_row_button(
                    crate::test_ids::PRIVACY_EXPORT,
                    "privacy.export_title",
                    disabled,
                    move || export.start(state),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.0))
                        .child(
                            text(crate::i18n::s("privacy.export_title"))
                                .text_size(px(14.5))
                                .font_weight(FontWeight(500))
                                .text_color(INK),
                        )
                        .child(caption(crate::i18n::s("privacy.export_subtitle")))
                        .child(when(
                            move || !export.message.get().is_empty(),
                            move || caption(move || export.message.get()),
                        )),
                )
                .child(icons::chevron_right(MUTED))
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
