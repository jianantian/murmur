//! The record a quote was taken from, in full, with the quote marked.
use super::{action, caption, frame, moment};
use crate::{spines::Excerpt, store::Capture, ui::theme::*};
use murmur_core::spines::Evidence;
use nsh_core::prelude::*;

pub(in crate::ui) fn content(state: Capture, excerpt: Excerpt) -> impl IntoElement {
    let stamp = moment(&excerpt.evidence().created_at, "%Y 年 %-m 月 %-d 日 %H:%M");
    // What is before the quote, the quote itself, and what is after it. The
    // quote is marked only where the record still says what it said.
    fn parts(excerpt: &Excerpt, evidence: &Evidence) -> (String, String, String) {
        let source = excerpt.source.get();
        let Some(source) = source.as_ref().as_ref() else {
            return Default::default();
        };
        let full = &source.content;
        let at = |n: usize| {
            full.char_indices()
                .map(|(i, _)| i)
                .chain([full.len()])
                .nth(n)
        };
        let whole = (full.clone(), String::new(), String::new());
        if source.quote(evidence).is_none() {
            return whole;
        }
        match (at(evidence.start), at(evidence.end)) {
            (Some(from), Some(to)) if from < to => (
                full[..from].to_owned(),
                full[from..to].to_owned(),
                full[to..].to_owned(),
            ),
            _ => whole,
        }
    }
    // Each span reads the record in a binding of its own.
    let before = move || parts(&excerpt, &excerpt.evidence()).0;
    let quote = move || parts(&excerpt, &excerpt.evidence()).1;
    let after = move || parts(&excerpt, &excerpt.evidence()).2;
    frame(
        scroll()
            .flex_1()
            .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
            .child(
                view()
                    .p_5()
                    .gap_4()
                    .child(caption(stamp))
                    .child(when(
                        move || excerpt.source.with(|s| s.is_some()),
                        move || {
                            text("")
                                .text_size(px(16.))
                                .text_color(INK)
                                .line_height(nsh_core::LineHeight::Multiple(1.5))
                                .children([
                                    text(before).key("before"),
                                    text(quote).key("quote").bg(QUOTE),
                                    text(after).key("after"),
                                ])
                        },
                    ))
                    .child(when(
                        move || excerpt.loading.get(),
                        || {
                            view()
                                .py_2()
                                .gap_2()
                                .opacity(0.55)
                                .child(
                                    view()
                                        .w(px(140.0))
                                        .h(px(10.0))
                                        .rounded_full()
                                        .bg(ACCENT_SOFT),
                                )
                                .child(
                                    view()
                                        .w(px(220.0))
                                        .h(px(10.0))
                                        .rounded_full()
                                        .bg(ACCENT_SOFT),
                                )
                        },
                    ))
                    .child(when(
                        move || excerpt.error.get(),
                        move || {
                            view()
                                .gap_2()
                                .child(caption("来源已撤回或暂时无法读取。"))
                                .child(action("重试", || false, move || excerpt.load(state)))
                        },
                    )),
            ),
    )
}
