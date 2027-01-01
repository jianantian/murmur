use super::{
    glass_back, library,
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

/// The page for a route: native system header on iOS/Android, Liquid Glass back bar
/// on desktops/web, and the content below it.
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
        .header_back_title(crate::i18n::s("common.back"))
        .header(bar(state, serial, title))
        .header_style_with(|s| s.bg(PAPER).text_color(INK).tint_color(ACCENT))
        .status_bar(crate::status_bar())
        .on_dismiss(move || state.leave(serial))
        .child(body)
}

/// The header the app draws on desktops and the web: Liquid Glass back pill + centered title.
fn bar(state: Capture, serial: u64, title: Reactive<SharedString>) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .px_4()
        .py_2()
        .bg(PAPER)
        .child(glass_back(move || state.leave(serial)))
        .child(
            text(title)
                .flex_1()
                .min_w_0()
                .text_center()
                .truncate()
                .text_size(px(16.0))
                .font_weight(FontWeight(600))
                .text_color(INK),
        )
        .child(view().w(px(72.0)))
}
