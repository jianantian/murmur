//! Sync status formatting and timeline pagination footer.
use super::{
    action,
    theme::{ACCENT, ON_ACCENT},
};
use crate::store::Capture;
use murmur_core::Loading;
use nsh_core::prelude::*;
use unicode_segmentation::UnicodeSegmentation;

pub(super) fn name(state: Capture, guest: &str) -> String {
    if !state.signed_in.get() {
        return guest.to_owned();
    }
    state
        .display_name
        .get()
        .unwrap_or_else(|| "我的空间".into())
}

fn initial(name: Option<&str>) -> String {
    name.and_then(|name| name.trim().graphemes(true).next())
        .unwrap_or("M")
        .to_uppercase()
}

pub(super) fn avatar(state: Capture, size: f32, font: f32) -> impl IntoElement {
    view()
        .w(px(size))
        .min_w(px(size))
        .h(px(size))
        .rounded_full()
        .bg(ACCENT)
        .items_center()
        .justify_center()
        .child(
            text(move || {
                if state.signed_in.get() {
                    state.display_name.with(|name| initial(name.as_deref()))
                } else {
                    "?".to_owned()
                }
            })
            .text_size(px(font))
            .font_weight(FontWeight(600))
            .text_color(ON_ACCENT),
        )
}

pub(super) fn status(state: Capture) -> String {
    if state.busy.get() {
        return "正在连接…".into();
    }
    if state.waiting.get() {
        return "等待授权".into();
    }
    if !state.notice.get().is_empty() {
        return "账号提示".into();
    }
    state.snapshot.with(|s| {
        let n = s.entries.len();
        if !state.signed_in.get() {
            return if n == 0 {
                "仅存本机".into()
            } else {
                format!("{n} 条 · 仅存本机")
            };
        }
        if s.needs_login {
            return "登录已过期".into();
        }
        if s.page_error.is_some() || s.storage_error {
            return "同步失败".into();
        }
        if s.loading.is_some() {
            return "同步中…".into();
        }
        if s.has_mutation_errors() {
            return "部分记录同步异常".into();
        }
        let pending = s.pending_count();
        if pending > 0 {
            return format!("{pending} 条待同步");
        }
        format!("{n} 条 · 云端已同步")
    })
}

pub(super) fn more(state: Capture) -> impl IntoElement {
    view().px_4().py_4().child(when(
        move || state.signed_in.get() && state.snapshot.with(|s| s.has_more && !s.needs_login),
        move || {
            action(
                "加载更早记录",
                move || state.snapshot.with(|s| s.loading.is_some()),
                move || state.sync(Loading::More),
            )
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::initial;

    #[test]
    fn avatar_uses_a_whole_grapheme() {
        assert_eq!(initial(Some(" 林小雨")), "林");
        assert_eq!(initial(Some("emile")), "E");
        assert_eq!(initial(Some("e\u{301}mile")), "E\u{301}");
        assert_eq!(initial(Some("👩🏽‍💻开发")), "👩🏽‍💻");
        assert_eq!(initial(Some(" ")), "M");
        assert_eq!(initial(None), "M");
    }
}
