//! Settings › Plan limits page. The view itself (`settings::plan_limits`) is
//! created lazily the first time the section opens, mirroring `statistics.rs`.
use crate::settings::{
    Section, SettingsEvent, SettingsView,
    plan_limits::{PlanLimits, PlanLimitsEvent},
};
use gpui::{AnyElement, Context, prelude::*};

impl SettingsView {
    pub(super) fn limits_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let show_remaining = self.prefs.show_remaining_usage;
        let mask_emails = self.prefs.mask_emails;
        let auto_failover_account = self.prefs.auto_failover_account;
        let project = self.ctx.cwd.clone();
        let view = if let Some(existing) = &self.plan_limits {
            existing.update(cx, |page, _| {
                page.sync_prefs(show_remaining, mask_emails, &project);
                page.set_auto_failover_account(auto_failover_account);
            });
            existing.clone()
        } else {
            let entity = cx.new(|cx| {
                let mut page = PlanLimits::new(show_remaining, mask_emails, project, cx);
                page.set_auto_failover_account(auto_failover_account);
                page
            });
            let sub = cx.subscribe(
                &entity,
                |this, _, event: &PlanLimitsEvent, cx| match event {
                    PlanLimitsEvent::OpenStatistics => {
                        this.select_section(Section::Statistics, cx);
                        cx.emit(SettingsEvent::Section(Section::Statistics));
                    }
                    PlanLimitsEvent::SetShowRemaining(on) => {
                        let on = *on;
                        this.update(cx, |p| p.show_remaining_usage = on);
                    }
                    PlanLimitsEvent::SetMaskEmails(on) => {
                        let on = *on;
                        this.update(cx, |p| p.mask_emails = on);
                    }
                    PlanLimitsEvent::SetAutoFailoverAccount(on) => {
                        let on = *on;
                        this.update(cx, |p| p.auto_failover_account = on);
                    }
                },
            );
            self._subscriptions.push(sub);
            self.plan_limits = Some(entity.clone());
            entity
        };
        vec![view.into_any_element()]
    }
}
