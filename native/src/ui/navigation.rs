use super::{
    TOP_BAR_PB, TOP_BAR_PT, glass_orb, icons, library,
    spines::{detail, source},
    theme::*,
};
use crate::{
    spines::{Detail, Excerpt},
    store::{Capture, Page, Route},
};
use nsh_base::nav_page;
use nsh_core::prelude::*;
use std::rc::Rc;

/// The page for a pushed route on mobile / narrow windows: shares the exact same safe-area shell,
/// `TOP_BAR_PT`/`TOP_BAR_PB` vertical rhythm, `44×44pt` Liquid Glass control orb, and centered
/// `editorial_serif` masthead as the main screen's `top_bar`.
pub(crate) fn page(state: Capture, route: Route) -> impl IntoElement + use<> {
    let serial = route.serial;
    let (title, body): (Reactive<SharedString>, AnyElement) = match &route.page {
        Page::Record { local_id, confirm } => (
            crate::i18n::reactive("nav.record"),
            library::record(state, serial, *local_id, *confirm).into_element(),
        ),
        Page::Topics => (crate::i18n::reactive("nav.topics"), library::threads(state)),
        Page::Thread(id) => (
            crate::i18n::reactive("nav.topic_detail"),
            library::thread(state, id).into_element(),
        ),
        Page::Afterthoughts => (
            crate::i18n::reactive("nav.afterthoughts"),
            super::afterthoughts::page(state).into_element(),
        ),
        Page::Spine(id) => {
            let detail = Detail::new(state, id);
            let title = Reactive::Bound(Rc::new(move || -> SharedString {
                detail
                    .spine
                    .with(|s| s.as_ref().as_ref().map(|d| d.spine.title.clone()))
                    .unwrap_or_else(|| crate::i18n::tr("nav.spines"))
                    .into()
            }));
            (
                title.clone(),
                detail::content(state, serial, detail).into_element(),
            )
        }
        Page::Source(evidence) => (
            crate::i18n::reactive("nav.full_record"),
            source::content(state, Excerpt::new(state, evidence)).into_element(),
        ),
    };
    nav_page()
        .key(format!("page:{serial}"))
        .title(title.clone())
        .header_visible(false)
        .pop_on_swipe(true)
        .status_bar(crate::status_bar())
        .on_dismiss(move || state.leave(serial))
        .child(
            view()
                .flex_1()
                .bg(PAPER)
                .overflow_hidden()
                .pt_safe_area()
                .px_safe_area()
                .pb(move || px(keyboard_height().0.max(safe_area().bottom.0)))
                .items_center()
                .child(
                    view()
                        .w_full()
                        .max_w(px(620.0))
                        .flex_1()
                        .child(header_bar(state, serial, title))
                        .child(view().flex_1().min_h_0().child(body)),
                ),
        )
}

/// Unified Liquid Glass secondary header: 44×44pt circular back orb aligned to the exact same
/// `x`/`y` coordinates as the main screen's top-left user orb + centered editorial serif title.
fn header_bar(state: Capture, serial: u64, title: Reactive<SharedString>) -> impl IntoElement {
    view().px_4().pt(px(TOP_BAR_PT)).pb(px(TOP_BAR_PB)).child(
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                glass_orb(
                    "common.back",
                    || false,
                    move || state.leave(serial),
                    // Nudge left chevron 1.5pt left for optical centering inside the circular orb.
                    view().pr(px(1.5)).child(icons::back(INK)),
                )
                .test_id(crate::test_ids::NAV_BACK),
            )
            .child(
                text(title)
                    .flex_1()
                    .min_w_0()
                    .px_2()
                    .text_center()
                    .truncate()
                    .font_family(editorial_serif())
                    .text_size(px(18.0))
                    .font_weight(FontWeight(600))
                    .text_color(INK),
            )
            .child(view().w(control_height).h(control_height)),
    )
}
