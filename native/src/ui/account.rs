//! Sync status formatting and timeline pagination footer.
use super::{
    action, icons,
    theme::{ACCENT, INK, ON_ACCENT},
};
use crate::store::Capture;
use murmur_core::Loading;
use nsh_core::prelude::*;
use unicode_segmentation::UnicodeSegmentation;

pub(super) fn name(state: Capture, guest_key: &str) -> String {
    if !state.signed_in.get() {
        return crate::i18n::tr(guest_key);
    }
    state
        .display_name
        .get()
        .unwrap_or_else(|| crate::i18n::tr("account.my_space"))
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

/// Lightweight floating monogram / user glyph placed directly inside the top-left `glass_orb`
/// (eliminates the heavy double-ring bullseye and balances symmetrically with the search orb).
pub(super) fn orb_glyph(state: Capture) -> impl IntoElement {
    when(state.signed_in, move || {
        text(move || state.display_name.with(|name| initial(name.as_deref())))
            .text_size(px(15.5))
            .font_weight(FontWeight(600))
            .text_color(INK)
    })
    .otherwise(|| icons::user(INK))
}

pub(super) fn status(state: Capture) -> String {
    if state.busy.get() {
        return crate::i18n::tr("account.status.connecting");
    }
    if state.waiting.get() {
        return crate::i18n::tr("account.status.waiting_auth");
    }
    if !state.notice.get().is_empty() {
        return crate::i18n::tr("account.status.notice");
    }
    state.snapshot.with(|s| {
        let n = s.entries.len();
        if !state.signed_in.get() {
            return if n == 0 {
                crate::i18n::tr("account.status.local_only")
            } else {
                crate::i18n::tr_args("account.status.local_count", &[("count", &n)])
            };
        }
        if s.needs_login {
            return crate::i18n::tr("account.status.expired");
        }
        if s.page_error.is_some() || s.storage_error {
            return crate::i18n::tr("account.status.sync_failed");
        }
        if s.loading.is_some() {
            return crate::i18n::tr("account.status.syncing");
        }
        if s.has_mutation_errors() {
            return crate::i18n::tr("account.status.mutation_errors");
        }
        let pending = s.pending_count();
        if pending > 0 {
            return crate::i18n::tr_args("account.status.pending_count", &[("count", &pending)]);
        }
        crate::i18n::tr_args("account.status.synced_count", &[("count", &n)])
    })
}

pub(super) fn more(state: Capture) -> impl IntoElement {
    view().px_4().py_4().child(when(
        move || state.signed_in.get() && state.snapshot.with(|s| s.has_more && !s.needs_login),
        move || {
            action(
                "timeline.load_older",
                move || state.snapshot.with(|s| s.loading.is_some()),
                move || state.sync(Loading::More),
            )
            .test_id(crate::test_ids::TIMELINE_LOAD_MORE)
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
