//! StatisticsPage.tsx's place in Settings. The page itself is its own view
//! (`settings::usage_stats`), made the first time the section opens.
use crate::settings::{SettingsView, usage_stats::UsageStats};
use gpui::{AnyElement, Context, prelude::*};

impl SettingsView {
    pub(super) fn statistics_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let view = self
            .usage_stats
            .get_or_insert_with(|| cx.new(UsageStats::new))
            .clone();
        vec![view.into_any_element()]
    }
}
