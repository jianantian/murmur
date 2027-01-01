//! Stable semantic `test_id` constants shared between UI views and headless tests.
//!
//! Keep these locale-independent so UI copy changes and i18n translations never break
//! test selectors. Every constant here expands to both `test_ids::<NAME>` (bare id for
//! `.test_id(...)`) and `test_ids::sel::<NAME>` (`"id:<name>"` for `nsh_testing`).

macro_rules! define_ids {
    ($($name:ident = $val:literal;)*) => {
        $(pub const $name: &str = $val;)*

        /// Pre-prefixed `"id:<name>"` selectors for `nsh_testing`.
        pub mod sel {
            $(pub const $name: &str = concat!("id:", $val);)*
        }
    };
}

define_ids! {
    // Primary navigation & shell chrome
    NAV_TIMELINE = "nav-timeline";
    NAV_SPINES = "nav-spines";
    NAV_REVIEW = "nav-review";
    NAV_AFTERTHOUGHTS = "nav-afterthoughts";
    NAV_BACK = "nav-back";
    USER_MENU = "user-menu";
    USER_MENU_SYNC = "user-menu-sync";
    USER_MENU_SETTINGS = "user-menu-settings";
    USER_MENU_LOGIN = "user-menu-login";
    USER_MENU_LOGOUT = "user-menu-logout";
    SIDEBAR_COLLAPSE = "sidebar-collapse";
    SIDEBAR_EXPAND = "sidebar-expand";

    // Capture capsule & composer
    CAPTURE_CAPSULE = "capture-capsule";
    CAPTURE_OPEN = "capture-open";
    CAPTURE_HOLD_ZONE = "capture-hold-zone";
    CAPTURE_HOLD_HINT = "capture-hold-hint";
    CAPTURE_PHOTO = "capture-photo";
    CAPTURE_VOICE = "capture-voice";
    COMPOSER_INPUT = "composer-input";
    COMPOSER_SAVE = "composer-save";
    COMPOSER_COLLAPSE = "composer-collapse";
    COMPOSER_VOICE = "composer-voice";
    COMPOSER_CONTINUOUS = "composer-continuous";
    COMPOSER_STATUS = "composer-status";

    // Timeline, search & filters
    TIMELINE_LIST = "timeline-list";
    TIMELINE_EMPTY = "timeline-empty";
    TIMELINE_LOAD_MORE = "timeline-load-more";
    SEARCH_OPEN = "search-open";
    SEARCH_INPUT = "search-input";
    SEARCH_CLEAR = "search-clear";
    SEARCH_CANCEL = "search-cancel";
    SEARCH_EMPTY = "search-empty";
    SEARCH_EMPTY_TITLE = "search-empty-title";
    SEARCH_ALL_HISTORY = "search-all-history";
    SEARCH_RETRY = "search-retry";
    SEARCH_VIEW_ALL = "search-view-all";
    SEARCH_BROWSE_TOPICS = "search-browse-topics";
    FILTER_OPEN = "filter-open";
    FILTER_CLEAR = "filter-clear";
    FILTER_CLOSE = "filter-close";
    FILTER_TOPICS = "filter-topics";
    FILTER_MEDIA_ALL = "filter-media-all";
    FILTER_MEDIA_IMAGES = "filter-media-images";
    FILTER_MEDIA_VOICE = "filter-media-voice";
    FILTER_SHORTCUT_IMAGES = "filter-shortcut-images";
    FILTER_CAL_PREV = "filter-cal-prev";
    FILTER_CAL_NEXT = "filter-cal-next";
    FILTER_RESET = "filter-reset";
    FILTER_APPLY = "filter-apply";

    // Record card & context menu
    RECORD_EXPAND = "record-expand";
    RECORD_COLLAPSE = "record-collapse";
    CARD_MENU_EDIT = "card-menu-edit";
    CARD_MENU_COPY = "card-menu-copy";
    CARD_MENU_DELETE = "card-menu-delete";
    CARD_DELETE_CANCEL = "card-delete-cancel";
    CARD_DELETE_CONFIRM = "card-delete-confirm";

    // Record detail & inspector
    DETAIL_HEADER = "detail-header";
    DETAIL_CLOSE = "detail-close";
    DETAIL_EDITOR = "detail-editor";
    DETAIL_SAVE = "detail-save";
    DETAIL_SAVED_BADGE = "detail-saved-badge";
    DETAIL_MORE = "detail-more";
    DETAIL_LOCATE = "detail-locate";
    DETAIL_REVERT = "detail-revert";
    DETAIL_REVERT_CONFIRM = "detail-revert-confirm";
    DETAIL_REVERT_CANCEL = "detail-revert-cancel";
    DETAIL_SPINE_PARTICIPATION = "detail-spine-participation";
    DETAIL_DELETE = "detail-delete";
    DETAIL_DELETE_CANCEL = "detail-delete-cancel";
    DETAIL_DELETE_CONFIRM = "detail-delete-confirm";
    DETAIL_RETRY_DELETE = "detail-retry-delete";
    DETAIL_CANCEL_DELETE = "detail-cancel-delete";
    DETAIL_RETRY_SYNC = "detail-retry-sync";
    DETAIL_SAVE_AS_NEW = "detail-save-as-new";
    DETAIL_DISCARD_LOCAL = "detail-discard-local";
    DETAIL_ACCEPT_DELETE = "detail-accept-delete";
    DETAIL_USE_LOCAL = "detail-use-local";
    DETAIL_USE_CLOUD = "detail-use-cloud";
    DETAIL_VOICE = "detail-voice";

    // Media & Lightbox
    PHOTO_VIEW_SINGLE = "photo-view";
    DRAFT_PHOTO_MOVE_PREV = "draft-photo-move-prev";
    DRAFT_PHOTO_REMOVE = "draft-photo-remove";
    DRAFT_PHOTO_ADD_MORE = "draft-photo-add-more";
    LIGHTBOX_PHOTO = "lightbox-photo";
    LIGHTBOX_CLOSE = "lightbox-close";
    LIGHTBOX_PREV = "lightbox-prev";
    LIGHTBOX_NEXT = "lightbox-next";

    // Afterthoughts / Trash & Toast
    TOAST = "capture-toast";
    TOAST_UNDO = "toast-undo";
    AFTERTHOUGHTS_EMPTY = "afterthoughts-empty";
    AFTERTHOUGHTS_RELOAD = "afterthoughts-reload";
    AFTERTHOUGHTS_RETRY = "afterthoughts-retry";
    AFTERTHOUGHTS_RESTORE = "afterthoughts-restore";
    AFTERTHOUGHTS_DELETE = "afterthoughts-delete";
    AFTERTHOUGHTS_DELETE_CONFIRM = "afterthoughts-delete-confirm";
    AFTERTHOUGHTS_DELETE_CANCEL = "afterthoughts-delete-cancel";

    // Settings, Login & Privacy
    SETTINGS_CLOSE = "settings-close";
    SETTINGS_TAB_ACCOUNT = "settings-tab-account";
    SETTINGS_TAB_APPEARANCE = "settings-tab-appearance";
    SETTINGS_TAB_VOICE = "settings-tab-voice";
    SETTINGS_TAB_PRIVACY = "settings-tab-privacy";
    SETTINGS_TAB_ABOUT = "settings-tab-about";
    SETTINGS_SYNC = "settings-sync";
    SETTINGS_LOGIN = "settings-login";
    SETTINGS_CANCEL_LOGIN = "settings-cancel-login";
    SETTINGS_RETRY_RESTORE = "settings-retry-restore";
    SETTINGS_LOGOUT = "settings-logout";
    SETTINGS_CONTINUOUS = "settings-continuous";
    SETTINGS_LIVE_VOICE = "settings-live-voice";
    SETTINGS_VOICE_BACKFLOW = "settings-voice-backflow";
    SETTINGS_SHOW_HIDDEN_SPINES = "settings-show-hidden-spines";
    SETTINGS_ADVANCED_DATA = "settings-advanced-data";
    SETTINGS_RECONCILE_HISTORY = "settings-reconcile-history";
    SETTINGS_THEME_AUTO = "settings-theme-auto";
    SETTINGS_THEME_LIGHT = "settings-theme-light";
    SETTINGS_THEME_DARK = "settings-theme-dark";
    SETTINGS_LANG_AUTO = "settings-lang-auto";
    SETTINGS_LANG_ZH = "settings-lang-zh";
    SETTINGS_LANG_EN = "settings-lang-en";
    PRIVACY_GATE = "privacy-gate";
    PRIVACY_UNLOCK = "privacy-unlock";
    PRIVACY_LOCK_NOW = "privacy-lock-now";
    PRIVACY_DISABLE_LOCK = "privacy-disable-lock";
    PRIVACY_ENABLE_LOCK = "privacy-enable-lock";
    PRIVACY_EXPORT = "privacy-export";
    LOGIN_PROMPT_LATER = "login-prompt-later";
    LOGIN_PROMPT_CONFIRM = "login-prompt-confirm";
    GUEST_LOGIN_CTA = "guest-login-cta";

    // Review & Topics
    LIBRARY_RELOGIN = "library-relogin";
    LIBRARY_RETRY = "library-retry";
    LIBRARY_LOAD_MORE = "library-load-more";
    TOPIC_REFRESH = "topic-refresh";
    REVIEW_SYNC_OLDER = "review-sync-older";
    REVIEW_RHYTHM_CARD = "review-rhythm-card";
    REVIEW_OPEN_DAY = "review-open-day";
    REVIEW_OPEN_PERIOD = "review-open-period";
    REVIEW_PERIOD_TOGGLE = "review-period-toggle";
    REVIEW_MORE_RECORDS = "review-more-records";

    // Spines
    SPINES_REFRESH = "spines-refresh";
    SPINES_RETRY = "spines-retry";
    SPINES_EMPTY = "spines-empty";
    SPINES_LINKS_TOGGLE = "spines-links-toggle";
    SPINE_MANAGE = "spine-manage";
    SPINE_RENAME_INPUT = "spine-rename-input";
    SPINE_RENAME_SAVE = "spine-rename-save";
    SPINE_HIDE = "spine-hide";
    SPINE_RESTORE = "spine-restore";
    SPINE_SUCCESSOR = "spine-successor";
    SPINE_PREDECESSOR = "spine-predecessor";
    SPINE_ASSERTION_EVIDENCE = "spine-assertion-evidence";
    SPINE_ASSERTION_DENY = "spine-assertion-deny";
    SPINE_EARLIER = "spine-earlier";
    SPINE_DETAIL_TIMELINE = "spine-detail-timeline";
    SPINE_ADJUST_TOGGLE = "spine-adjust-toggle";
    SPINE_ADJUST_BACK_CHAT = "spine-adjust-back-chat";
    SPINE_CHAT_INPUT = "spine-chat-input";
    SPINE_ADJUST_INPUT = "spine-adjust-input";
    SPINE_CHAT_SEND = "spine-chat-send";
    SPINE_ADJUST_SUBMIT = "spine-adjust-submit";
    SPINE_ADJUST_CONTINUE = "spine-adjust-continue";
    SPINE_PROPOSALS_TOGGLE = "spine-proposals-toggle";
    SPINE_PROPOSAL_EVIDENCE = "spine-proposal-evidence";
    SPINE_PROPOSAL_KEEP = "spine-proposal-keep";
    SPINE_PROPOSAL_CONFIRM = "spine-proposal-confirm";
    SPINE_DETAIL_RETRY = "spine-detail-retry";
    SPINE_SOURCE_RETRY = "spine-source-retry";

    // Voice HUD & controls
    VOICE_CANCEL = "voice-cancel";
    VOICE_FINISH = "voice-finish";
    VOICE_CONFIRM_UPLOAD = "voice-confirm-upload";
    VOICE_HUD_CANCEL_BADGE = "voice-hud-cancel-badge";
    VOICE_TEST_TOGGLE_CANCEL = "voice-test-toggle-cancel";
    VOICE_TEST_APPEND = "voice-test-append";
}

/// Dynamic `test_id` for a multi-photo grid cell (1-based index).
pub fn photo_view(index_one_based: usize) -> String {
    format!("photo-view-{index_one_based}")
}

/// Selector for [`photo_view`].
pub fn sel_photo_view(index_one_based: usize) -> String {
    format!("id:photo-view-{index_one_based}")
}

/// Dynamic `test_id` for a 21-day acoustic rhythm bar (0-based index).
pub fn rhythm_day(index: usize) -> String {
    format!("rhythm-{index}")
}

/// Selector for [`rhythm_day`].
pub fn sel_rhythm_day(index: usize) -> String {
    format!("id:rhythm-{index}")
}

/// Dynamic `test_id` for a 21-day acoustic rhythm pressable day button (0-based index).
pub fn rhythm_day_btn(index: usize) -> String {
    format!("rhythm-btn-{index}")
}

/// Selector for [`rhythm_day_btn`].
pub fn sel_rhythm_day_btn(index: usize) -> String {
    format!("id:rhythm-btn-{index}")
}

/// Dynamic `test_id` for a calendar filter day cell (`YYYY-MM-DD`).
pub fn calendar_day(date: chrono::NaiveDate) -> String {
    date.format("cal-day-%Y-%m-%d").to_string()
}

/// Selector for [`calendar_day`].
pub fn sel_calendar_day(date: chrono::NaiveDate) -> String {
    date.format("id:cal-day-%Y-%m-%d").to_string()
}
