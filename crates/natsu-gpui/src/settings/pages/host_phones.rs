//! The phone access section under each machine on the Connections page: phones
//! that connect to that host directly (Natsu Mesh), without this desktop.
use super::{
    connections::paragraph,
    mobile::{EMERALD, Qr, countdown, now, qr, qr_canvas, short_fingerprint},
};
use crate::{
    input::{self, Input},
    settings::{
        SettingsEvent, SettingsView,
        widgets::{icon_action, primary_button, red, secondary_button},
    },
    theme::*,
};
use gpui::{
    AnyElement, ClipboardItem, Context, Div, Entity, FontWeight, Role, SharedString, Subscription,
    Task, div, prelude::*, px, rgb,
};
use natsu_core::i18n::{tr, tr_fmt};
use natsu_core::mobile::tailscale;
use natsu_core::remote::{
    Connections, Machine,
    phones::{CAPABILITY, PhoneAccess},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv6Addr},
    sync::Arc,
    time::Duration,
};

/// How often a host is asked who paired while its code is showing.
const INVITE_POLL: Duration = Duration::from_secs(2);

/// What a check of a host learned about phone access on it.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Report {
    Offline,
    /// The host is from before phones could connect to it.
    Outdated,
    Access(Box<PhoneAccess>),
    Failed(String),
}

#[derive(Default)]
pub(super) struct HostPhones {
    machines: HashMap<String, HostState>,
    /// Bumped on leaving the page, so late replies no longer touch it.
    epoch: u64,
}
#[derive(Default)]
struct HostState {
    open: bool,
    report: Option<Report>,
    /// Bumped by each change, so a check that began before it is dropped.
    revision: u64,
    busy: bool,
    error: String,
    notice: String,
    choice: Choice,
    field: Option<(Entity<Input>, Subscription)>,
    /// The address to turn on, while the phones it cuts off are shown.
    confirming: Option<String>,
    /// The phone whose removal waits for confirmation.
    removing: Option<String>,
    invite: Option<HostInvite>,
    poll: Option<Task<()>>,
}
/// Which address phones will use: the first offered until one is picked.
#[derive(Clone, Debug, Default, PartialEq)]
enum Choice {
    #[default]
    First,
    Offered(String),
    Typed,
}
struct HostInvite {
    url: String,
    expires: u64,
    qr: Option<Arc<Qr>>,
    /// Phones paired before it was made; another one used the code.
    known: HashSet<String>,
    copied: bool,
    lease: InviteLease,
}

/// A code nobody can see should not stay usable, however Settings closes.
struct InviteLease {
    remote: Arc<Connections>,
    machine: Option<String>,
}
impl Drop for InviteLease {
    fn drop(&mut self) {
        if let Some(machine) = self.machine.take() {
            let remote = self.remote.clone();
            std::thread::spawn(move || {
                let _ = remote.request(&machine, "mobile.cancelInvite", json!({}));
            });
        }
    }
}

/// Reads a host's phone access, given its description or why there is none.
pub(super) fn read_report(
    remote: &Connections,
    machine: &str,
    host: &Result<Value, String>,
) -> Report {
    let Ok(host) = host else {
        return Report::Offline;
    };
    if !super::connections::supports(host, CAPABILITY) {
        return Report::Outdated;
    }
    remote
        .request(machine, "mobile.status", json!({}))
        .and_then(PhoneAccess::parse)
        .map_or_else(Report::Failed, |access| Report::Access(Box::new(access)))
}

/// An IP address of the host as `mobile.enable` takes it, with its port.
fn listen_address(value: &str) -> Result<String, String> {
    let invalid =
        || tr("Enter one of this machine’s IP addresses, with a port if needed.").to_owned();
    let value = value.trim();
    // A bare IPv6 address, which only has room for a port in brackets.
    if value.parse::<Ipv6Addr>().is_ok() {
        return Ok(format!("[{value}]"));
    }
    let address = natsu_core::mobile::Address::parse(value).map_err(|_| invalid())?;
    address.host.parse::<IpAddr>().map_err(|_| invalid())?;
    Ok(value.to_owned())
}

/// What to tell about Tailscale on the host, when it cannot be used there.
fn tailscale_hint(state: &str) -> Option<&'static str> {
    match state {
        "missing" => Some(tr(
            "Tailscale isn’t installed on this machine. It gives your phone a private address that reaches the machine from anywhere, without opening a port. Install it on both, then check again.",
        )),
        "stopped" => Some(tr(
            "Tailscale is stopped on this machine. It gives your phone a private address that reaches the machine from anywhere, without opening a port. Start it there, then check again.",
        )),
        "signedOut" => Some(tr(
            "Tailscale is signed out on this machine. It gives your phone a private address that reaches the machine from anywhere, without opening a port. Sign in there, then check again.",
        )),
        _ => None,
    }
}

/// What to run there on Linux. Natsu only shows it: another machine is not
/// changed from here.
fn tailscale_command(state: &str) -> Option<&'static str> {
    match state {
        "missing" => Some(tailscale::LINUX_INSTALL),
        "stopped" | "signedOut" => Some(tailscale::LINUX_CONNECT),
        _ => None,
    }
}

impl HostState {
    fn access(&self) -> Option<&PhoneAccess> {
        match &self.report {
            Some(Report::Access(access)) => Some(access),
            _ => None,
        }
    }

    /// Takes a newer status; a phone that paired uses up the code.
    fn update(&mut self, access: PhoneAccess) {
        let paired = self.invite.as_ref().and_then(|invite| {
            access
                .devices
                .iter()
                .find(|phone| !invite.known.contains(&phone.id))
                .map(|phone| phone.name.clone())
        });
        if let Some(name) = paired {
            self.close_invite();
            self.notice = tr_fmt("{name} is paired.", &[("name", &name)]);
        }
        self.report = Some(Report::Access(Box::new(access)));
    }

    /// Forgets the code without cancelling it on the host.
    fn close_invite(&mut self) {
        if let Some(mut invite) = self.invite.take() {
            invite.lease.machine = None;
        }
    }
}

impl HostPhones {
    /// The state a check starts from, to tell later whether it still counts.
    pub(super) fn revisions(&self) -> HashMap<String, u64> {
        self.machines
            .iter()
            .map(|(id, host)| (id.clone(), host.revision))
            .collect()
    }

    pub(super) fn checked(&mut self, id: String, report: Report, began: &HashMap<String, u64>) {
        let revision = began.get(&id).copied().unwrap_or_default();
        let host = self.machines.entry(id).or_default();
        if host.busy || host.revision != revision {
            return;
        }
        match report {
            Report::Access(access) => host.update(*access),
            report => host.report = Some(report),
        }
    }

    /// Closes codes and questions; what is open stays open for a return.
    pub(super) fn leave(&mut self) {
        self.epoch += 1;
        for host in self.machines.values_mut() {
            host.invite = None;
            host.confirming = None;
            host.removing = None;
            host.busy = false;
            host.error.clear();
            host.notice.clear();
        }
    }

    pub(super) fn showing_invite(&self) -> bool {
        self.machines.values().any(|host| host.invite.is_some())
    }
}

impl SettingsView {
    fn host_phones(&mut self, id: &str) -> &mut HostState {
        self.connections
            .phones
            .machines
            .entry(id.to_owned())
            .or_default()
    }

    /// Escape closes a code, then a question.
    pub(super) fn dismiss_host_phones(&mut self, cx: &mut Context<Self>) -> bool {
        let invited = self
            .connections
            .phones
            .machines
            .iter()
            .find(|(_, host)| host.invite.is_some())
            .map(|(id, _)| id.clone());
        if let Some(id) = invited {
            self.close_host_invite(id, cx);
            return true;
        }
        let asked = self
            .connections
            .phones
            .machines
            .values_mut()
            .any(|host| host.confirming.take().is_some() || host.removing.take().is_some());
        if asked {
            cx.notify();
        }
        asked
    }

    /// Sends one request to a host and hands its reply to `done`.
    fn ask_host(
        &mut self,
        id: String,
        method: &'static str,
        params: Value,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut HostState, Value) -> Result<(), String> + 'static,
    ) {
        let Some(remote) = self.ctx.remote.clone() else {
            return;
        };
        let epoch = self.connections.phones.epoch;
        let host = self.host_phones(&id);
        if host.busy {
            return;
        }
        host.busy = true;
        host.error.clear();
        host.notice.clear();
        let machine = id.clone();
        let work = cx
            .background_executor()
            .spawn(async move { remote.request(&machine, method, params) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                // What phones see here follows from whether it is on there.
                if matches!(method, "mobile.enable" | "mobile.disable") {
                    cx.emit(SettingsEvent::DirectAccessChanged);
                }
                if epoch != this.connections.phones.epoch {
                    return;
                }
                let host = this.host_phones(&id);
                host.busy = false;
                host.revision += 1;
                if let Err(error) = result.and_then(|reply| done(host, reply)) {
                    host.error = error;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The address picked for a host, ready to send.
    fn host_listen(&self, id: &str, cx: &Context<Self>) -> Result<String, String> {
        let host = self.connections.phones.machines.get(id);
        let choices = host
            .and_then(HostState::access)
            .map(PhoneAccess::choices)
            .unwrap_or_default();
        let offered = match host.map(|host| &host.choice) {
            Some(Choice::Offered(address)) => choices
                .iter()
                .find(|choice| choice.host == *address)
                .or(choices.first()),
            Some(Choice::Typed) => None,
            _ => choices.first(),
        };
        let typed = || {
            host.and_then(|host| host.field.as_ref())
                .map(|(field, _)| field.read(cx).content.to_string())
                .unwrap_or_default()
        };
        listen_address(&offered.map_or_else(typed, |choice| choice.host.clone()))
    }

    /// Turns access on, or first shows which phones that would cut off.
    fn enable_host_phones(&mut self, id: String, confirmed: bool, cx: &mut Context<Self>) {
        let listen = match self.host_listen(&id, cx) {
            Ok(listen) => listen,
            Err(error) => {
                self.host_phones(&id).error = error;
                cx.notify();
                return;
            }
        };
        let phones = self.ctx.mobile.clone().map(|status| status.devices);
        let host = self.host_phones(&id);
        let affected = host
            .access()
            .is_some_and(|access| !access.affected(&phones.unwrap_or_default()).is_empty());
        if affected && !confirmed {
            host.error.clear();
            host.confirming = Some(listen);
            cx.notify();
            return;
        }
        // What was confirmed, even if the field changed since.
        let listen = host.confirming.take().unwrap_or(listen);
        self.ask_host(
            id,
            "mobile.enable",
            json!({"listen": listen}),
            cx,
            |host, reply| {
                host.update(PhoneAccess::parse(reply)?);
                Ok(())
            },
        );
    }

    fn disable_host_phones(&mut self, id: String, cx: &mut Context<Self>) {
        self.ask_host(id, "mobile.disable", json!({}), cx, |host, reply| {
            host.close_invite();
            host.update(PhoneAccess::parse(reply)?);
            Ok(())
        });
    }

    fn invite_to_host(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(remote) = self.ctx.remote.clone() else {
            return;
        };
        let machine = id.clone();
        self.ask_host(
            id.clone(),
            "mobile.invite",
            json!({}),
            cx,
            move |host, reply| {
                let (Some(url), Some(expires)) = (reply["url"].as_str(), reply["expires"].as_u64())
                else {
                    return Err("Host returned an invalid pairing code".into());
                };
                let known = host
                    .access()
                    .map(|access| {
                        access
                            .devices
                            .iter()
                            .map(|phone| phone.id.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                // The new code replaced the last on the host already.
                host.close_invite();
                host.invite = Some(HostInvite {
                    url: url.to_owned(),
                    expires,
                    qr: qr(url).map(Arc::new),
                    known,
                    copied: false,
                    lease: InviteLease {
                        remote,
                        machine: Some(machine),
                    },
                });
                Ok(())
            },
        );
        self.poll_host_invite(id, cx);
    }

    /// Watches for the phone that uses the code, until it is gone.
    fn poll_host_invite(&mut self, id: String, cx: &mut Context<Self>) {
        let host = id.clone();
        let Some(remote) = self.ctx.remote.clone() else {
            return;
        };
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(INVITE_POLL).await;
                // Ends with the code; a request under way may still bring one.
                let waiting = this.update(cx, |this, _| {
                    let host = this.host_phones(&id);
                    (host.busy, host.invite.as_ref().map(|i| i.expires > now()))
                });
                let revision = match waiting {
                    Ok((true, _)) => continue,
                    Ok((false, Some(true))) => {
                        let Ok(revision) =
                            this.update(cx, |this, _| this.host_phones(&id).revision)
                        else {
                            break;
                        };
                        revision
                    }
                    _ => break,
                };
                let (asked, machine) = (remote.clone(), id.clone());
                let status = cx
                    .background_executor()
                    .spawn(async move { asked.request(&machine, "mobile.status", json!({})) })
                    .await
                    .and_then(PhoneAccess::parse);
                let _ = this.update(cx, |this, cx| {
                    let host = this.host_phones(&id);
                    if let Ok(status) = status
                        && !host.busy
                        && host.revision == revision
                    {
                        host.update(status);
                        cx.notify();
                    }
                });
            }
        });
        self.host_phones(&host).poll = Some(poll);
    }

    fn close_host_invite(&mut self, id: String, cx: &mut Context<Self>) {
        self.host_phones(&id).close_invite();
        // Through a request, so that a code made next is not cancelled by it.
        self.ask_host(id, "mobile.cancelInvite", json!({}), cx, |_, _| Ok(()));
    }

    fn copy_host_invite(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(invite) = &mut self.host_phones(&id).invite else {
            return;
        };
        invite.copied = true;
        let url = invite.url.clone();
        cx.write_to_clipboard(ClipboardItem::new_string(url));
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(invite) = &mut this.host_phones(&id).invite {
                    invite.copied = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn revoke_host_phone(
        &mut self,
        id: String,
        phone: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        self.ask_host(
            id,
            "mobile.revoke",
            json!({"id": phone}),
            cx,
            move |host, reply| {
                host.removing = None;
                host.update(PhoneAccess::parse(reply)?);
                host.notice = tr_fmt("{name} was removed.", &[("name", &name)]);
                Ok(())
            },
        );
    }

    fn host_address_field(&mut self, id: &str, cx: &mut Context<Self>) -> Entity<Input> {
        if let Some((field, _)) = &self.host_phones(id).field {
            return field.clone();
        }
        let field = cx.new(|cx| {
            let mut input = Input::field(tr("IP address"), "192.168.1.20", content(0.35), cx);
            input.set_font_size(12.);
            input
        });
        let events = cx.subscribe(&field, |_, _, _: &input::Changed, cx| cx.notify());
        self.host_phones(id).field = Some((field.clone(), events));
        field
    }

    // MARK: drawing

    pub(super) fn host_phones_section(
        &mut self,
        machine: &Machine,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = machine.id.clone();
        let direct = self
            .ctx
            .remote
            .as_ref()
            .is_some_and(|remote| remote.direct_phone_access(&machine.environment_id));
        let host = self.host_phones(&id);
        let open = host.open;
        let report = host.report.clone();
        let summary = match &report {
            Some(Report::Access(access)) if access.enabled && access.relay.running => tr("On"),
            Some(Report::Access(access)) if access.enabled => tr("Not accepting connections"),
            Some(Report::Access(access)) if !access.available => tr("Unavailable"),
            Some(Report::Access(_)) => tr("Off"),
            Some(Report::Outdated) => tr("Host update needed"),
            Some(Report::Offline) => tr("Machine offline"),
            Some(Report::Failed(_)) => tr("Unavailable"),
            None => tr("Checking…"),
        };
        let toggle = id.clone();
        let mut section = div()
            .border_t_1()
            .border_color(content(0.05))
            .px_4()
            .py_3()
            .child(
                div()
                    .id(SharedString::from(format!("host-phones-{id}")))
                    .debug_selector(|| "host-phones".into())
                    .role(Role::Button)
                    .aria_label(tr_fmt(
                        "Phone access on {machine}",
                        &[("machine", &machine.name)],
                    ))
                    .aria_expanded(open)
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(12.))
                    .text_color(content(0.55))
                    .cursor_pointer()
                    .child(if open {
                        tr("▾ Phone access")
                    } else {
                        tr("▸ Phone access")
                    })
                    .child(div().text_color(content(0.4)).child(summary))
                    .tab_index(0)
                    .focus_visible(crate::theme::focus_ring)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let host = this.host_phones(&toggle);
                        host.open = !host.open;
                        cx.notify();
                    })),
            );
        if !open {
            return section.into_any_element();
        }
        let mut body = div().mt_3().flex().flex_col().gap_3();
        match report {
            None => body = body.child(paragraph(tr("Checking this machine…"))),
            Some(Report::Offline) => {
                body = body.child(paragraph(tr(
                    "This machine is offline. Reconnect to it to manage its phones.",
                )));
                if direct {
                    body = body.child(paragraph(tr(
                        "Phones were connecting to it directly when it was last seen, so this desktop doesn’t show them its projects.",
                    )));
                }
            }
            Some(Report::Outdated) => {
                body = body.child(paragraph(tr(
                    "The Natsu host on this machine is too old for phones to connect to it. Update the host to use phone access. Until then your phones reach its projects through this desktop.",
                )));
            }
            Some(Report::Failed(error)) => {
                body = body
                    .child(paragraph(tr(
                        "Could not read phone access from this machine.",
                    )))
                    .child(alert(error));
            }
            Some(Report::Access(access)) if !access.available && !access.enabled => {
                body = body.child(paragraph(tr(
                    "The program phones connect through is missing on this machine. Update or reinstall the Natsu host there, then try again.",
                )));
                if let Some(reason) = access.reason {
                    body = body.child(paragraph(reason));
                }
            }
            Some(Report::Access(access)) => {
                body = self.host_access_body(body, &id, &access, cx);
            }
        }
        let host = self.host_phones(&id);
        if !host.error.is_empty() {
            body = body.child(alert(host.error.clone()));
        }
        if !host.notice.is_empty() {
            body = body.child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(EMERALD))
                    .child(host.notice.clone()),
            );
        }
        section = section.child(body);
        section.into_any_element()
    }

    fn host_access_body(
        &mut self,
        mut body: Div,
        id: &str,
        access: &PhoneAccess,
        cx: &mut Context<Self>,
    ) -> Div {
        let host = self.host_phones(id);
        let busy = host.busy;
        let inviting = host.invite.is_some();
        body = body.child(paragraph(tr(
            "Phones paired here connect straight to this machine, also when this desktop is off. While it is on, phones paired with this desktop no longer see this machine’s projects through it.",
        )));
        if let Some(hint) = tailscale_hint(&access.tailscale.state) {
            body = body.child(
                div()
                    .rounded_lg()
                    .bg(content(0.04))
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(paragraph(hint))
                    .when(access.tailscale.state == "missing", |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("host-tailscale-{id}")))
                                .role(Role::Link)
                                .aria_label(tr("Open Tailscale’s download page"))
                                .text_size(px(12.))
                                .text_color(content(0.7))
                                .underline()
                                .cursor_pointer()
                                .hover(|s| s.text_color(content(1.)))
                                .child(tr("Open Tailscale’s download page"))
                                .on_click(|_, _, cx| cx.open_url(tailscale::PAGE)),
                        )
                    })
                    .children(tailscale_command(&access.tailscale.state).map(|command| {
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(px(12.))
                                    .text_color(content(0.55))
                                    .child(tr_fmt(
                                        "On Linux, run this on the machine: {command}",
                                        &[("command", &command)],
                                    )),
                            )
                            .child(
                                icon_action(
                                    SharedString::from(format!("host-tailscale-copy-{id}")),
                                    tr("Copy command"),
                                    "copy",
                                    28.,
                                    14.,
                                    0.4,
                                    false,
                                )
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(command.into()))
                                }),
                            )
                    })),
            );
        }
        if access.enabled {
            let addresses = access
                .addresses
                .iter()
                .map(|address| match address.host.contains(':') {
                    true => format!("[{}]:{}", address.host, address.port),
                    false => format!("{}:{}", address.host, address.port),
                })
                .collect::<Vec<_>>()
                .join(", ");
            body = body.child(paragraph(if access.relay.running {
                tr_fmt(
                    "Phones connect at {addresses}.",
                    &[("addresses", &addresses)],
                )
            } else {
                tr("Phone access is on, but this machine isn’t accepting connections right now.")
                    .into()
            }));
            if let Some(error) = access.relay.error.clone().or(access.reason.clone()) {
                body = body.child(alert(error));
            }
            if let Some(fingerprint) = &access.fingerprint {
                body = body.child(paragraph(tr_fmt(
                    "Fingerprint: {fingerprint}",
                    &[("fingerprint", &short_fingerprint(fingerprint))],
                )));
            }
            let (pair, off) = (id.to_owned(), id.to_owned());
            let cannot_pair = busy || inviting || !access.relay.running;
            body = body.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        secondary_button(
                            SharedString::from(format!("host-pair-{id}")),
                            tr("Pair phone"),
                            false,
                            cannot_pair,
                        )
                        .child(icon("plus", 14.))
                        .child(tr("Pair phone"))
                        .when(!cannot_pair, |d| {
                            d.on_click(cx.listener(move |this, _, _, cx| {
                                this.invite_to_host(pair.clone(), cx)
                            }))
                        }),
                    )
                    .child(
                        secondary_button(
                            SharedString::from(format!("host-off-{id}")),
                            tr("Turn off phone access"),
                            false,
                            busy,
                        )
                        .child(tr("Turn off phone access"))
                        .when(!busy, |d| {
                            d.on_click(cx.listener(move |this, _, _, cx| {
                                this.disable_host_phones(off.clone(), cx)
                            }))
                        }),
                    ),
            );
            body = body.children(self.host_invite(id, cx));
        } else {
            body = self.host_addresses(body, id, access, cx);
        }
        body.children(self.host_devices(id, access, cx))
    }

    /// The addresses to choose from, and turning access on with one.
    fn host_addresses(
        &mut self,
        mut body: Div,
        id: &str,
        access: &PhoneAccess,
        cx: &mut Context<Self>,
    ) -> Div {
        let choices = access.choices();
        let host = self.host_phones(id);
        let busy = host.busy;
        let confirming = host.confirming.is_some();
        let picked = match &host.choice {
            Choice::Offered(address) if choices.iter().any(|c| c.host == *address) => {
                Some(address.clone())
            }
            Choice::Typed => None,
            _ => choices.first().map(|choice| choice.host.clone()),
        };
        let typed = picked.is_none();
        body = body.child(
            div()
                .text_size(px(12.))
                .text_color(content(0.65))
                .child(tr("Address phones connect to")),
        );
        let mut list = div()
            .id(SharedString::from(format!("host-addresses-{id}")))
            .role(Role::RadioGroup)
            .aria_label(tr("Address phones connect to"))
            .flex()
            .flex_col()
            .gap_1();
        for choice in &choices {
            // An address only; it says nothing about who else is on Tailscale.
            let kind = if choice.kind == "tailscale" {
                tr("Tailscale · works away from home")
            } else {
                tr("Local network · same Wi-Fi only")
            };
            let label = match &choice.name {
                Some(name) if !name.is_empty() => format!("{} · {name}", choice.host),
                _ => choice.host.clone(),
            };
            list = list.child(self.host_address_row(
                id,
                label,
                kind,
                picked.as_deref() == Some(choice.host.as_str()),
                Choice::Offered(choice.host.clone()),
                cx,
            ));
        }
        list = list.child(self.host_address_row(
            id,
            tr("Another address").to_owned(),
            tr("An IP address this machine has, such as a VPN’s"),
            typed,
            Choice::Typed,
            cx,
        ));
        body = body.child(list);
        if typed {
            let field = self.host_address_field(id, cx);
            body = body.child(
                div()
                    .h(px(32.))
                    .max_w(px(280.))
                    .rounded_md()
                    .border_1()
                    .border_color(content(0.1))
                    .px_2()
                    .flex()
                    .items_center()
                    .child(field),
            );
        }
        if confirming {
            return body.child(self.host_confirmation(id, access, cx));
        }
        let on = id.to_owned();
        body.child(
            div().flex().child(
                primary_button(
                    SharedString::from(format!("host-on-{id}")),
                    tr("Turn on phone access"),
                    busy,
                )
                .child(tr("Turn on phone access"))
                .when(!busy, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        this.enable_host_phones(on.clone(), false, cx)
                    }))
                }),
            ),
        )
    }

    fn host_address_row(
        &self,
        id: &str,
        label: String,
        kind: &'static str,
        picked: bool,
        choice: Choice,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let machine = id.to_owned();
        div()
            .id(SharedString::from(format!("host-address-{id}-{label}")))
            .role(Role::RadioButton)
            .aria_label(label.clone())
            .aria_selected(picked)
            .rounded_md()
            .px_2()
            .py(px(6.))
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .when(picked, |d| d.bg(content(0.06)))
            .hover(|s| s.bg(content(0.08)))
            .child(
                div()
                    .size(px(12.))
                    .flex_shrink_0()
                    .rounded_full()
                    .border_1()
                    .border_color(content(0.4))
                    .when(picked, |d| d.border_4().border_color(content(0.9))),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(content(0.8))
                    .child(label),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(content(0.4))
                    .child(kind),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let host = this.host_phones(&machine);
                if !host.busy {
                    host.choice = choice.clone();
                    // Confirmed for one address, not for the next.
                    host.confirming = None;
                    host.error.clear();
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    /// The phones that would no longer reach this host, before cutting them off.
    fn host_confirmation(
        &mut self,
        id: &str,
        access: &PhoneAccess,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let phones = self
            .ctx
            .mobile
            .as_ref()
            .map(|status| status.devices.clone())
            .unwrap_or_default();
        let names: Vec<String> = access
            .affected(&phones)
            .iter()
            .map(|phone| phone.name.clone())
            .collect();
        let busy = self.host_phones(id).busy;
        let (yes, no) = (id.to_owned(), id.to_owned());
        div()
            .id(SharedString::from(format!("host-confirm-{id}")))
            .debug_selector(|| "host-phones-confirm".into())
            .role(Role::Group)
            .aria_label(tr("Confirm turning on phone access"))
            .rounded_lg()
            .border_1()
            .border_color(content(0.1))
            .bg(content(0.03))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("These phones will lose this machine’s projects")),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .text_size(px(12.))
                    .children(names.into_iter().map(|name| {
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon("smart-phone", 14.).text_color(content(0.45)))
                            .child(name)
                    })),
            )
            .child(paragraph(tr(
                "They use them through this desktop today and are not paired with the machine itself. Pair each one with it afterwards to get its projects back. Their other projects here stay.",
            )))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        secondary_button(
                            "host-phones-confirm-on",
                            tr("Turn on phone access"),
                            false,
                            busy,
                        )
                        .child(tr("Turn on phone access"))
                        .when(!busy, |d| {
                            d.on_click(cx.listener(move |this, _, _, cx| {
                                this.enable_host_phones(yes.clone(), true, cx)
                            }))
                        }),
                    )
                    .child(
                        secondary_button("host-phones-confirm-cancel", tr("Cancel"), false, false)
                            .child(tr("Cancel"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.host_phones(&no).confirming = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn host_invite(&mut self, id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let host = self.host_phones(id);
        let busy = host.busy;
        let invite = host.invite.as_ref()?;
        let left = invite.expires.saturating_sub(now());
        let expired = left == 0;
        let copied = invite.copied;
        let code = invite.qr.clone();
        let (copy, renew, close) = (id.to_owned(), id.to_owned(), id.to_owned());
        Some(
            div()
                .debug_selector(|| "host-phones-invite".into())
                .rounded_lg()
                .border_1()
                .border_color(content(0.1))
                .p_4()
                .flex()
                .flex_wrap()
                .gap_4()
                .child(
                    div()
                        .id(SharedString::from(format!("host-code-{id}")))
                        .role(Role::Image)
                        .aria_label(tr("Scan this one-use pairing code in the Natsu mobile app"))
                        .size(px(220.))
                        .flex_shrink_0()
                        .rounded_xl()
                        .bg(rgb(0xffffff))
                        .p(px(10.))
                        .when_some(code, |d, code| {
                            d.child(
                                div()
                                    .size_full()
                                    // Too faint to scan once it is no use.
                                    .when(expired, |d| d.opacity(0.08))
                                    .child(qr_canvas(code)),
                            )
                        }),
                )
                .child(
                    div()
                        .min_w(px(180.))
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(paragraph(tr(
                            "Scan this in Natsu on your phone, or copy the link and open it there. The code works once.",
                        )))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(content(0.6))
                                .child(countdown(left)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    secondary_button(
                                        "host-invite-copy",
                                        tr("Copy pairing link"),
                                        false,
                                        expired,
                                    )
                                    .child(if copied {
                                        tr("Copied pairing link")
                                    } else {
                                        tr("Copy pairing link")
                                    })
                                    .when(!expired, |d| {
                                        d.on_click(cx.listener(move |this, _, _, cx| {
                                            this.copy_host_invite(copy.clone(), cx)
                                        }))
                                    }),
                                )
                                .child(
                                    secondary_button(
                                        "host-invite-new",
                                        tr("New code"),
                                        false,
                                        busy,
                                    )
                                    .child(tr("New code"))
                                    .when(!busy, |d| {
                                        d.on_click(cx.listener(move |this, _, _, cx| {
                                            this.invite_to_host(renew.clone(), cx)
                                        }))
                                    }),
                                )
                                .child(
                                    secondary_button(
                                        "host-invite-close",
                                        tr("Done"),
                                        false,
                                        busy,
                                    )
                                    .child(tr("Done"))
                                    .when(!busy, |d| {
                                        d.on_click(cx.listener(move |this, _, _, cx| {
                                            this.close_host_invite(close.clone(), cx)
                                        }))
                                    }),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The phones paired with the host itself, kept while access is off.
    fn host_devices(
        &mut self,
        id: &str,
        access: &PhoneAccess,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if access.devices.is_empty() {
            return None;
        }
        let host = self.host_phones(id);
        let busy = host.busy;
        let removing = host.removing.clone();
        let mut list = div()
            .rounded_lg()
            .border_1()
            .border_color(content(0.1))
            .overflow_hidden();
        for (ix, phone) in access.devices.iter().enumerate() {
            let confirming = removing.as_deref() == Some(phone.id.as_str());
            let (ask, phone_id) = (id.to_owned(), phone.id.clone());
            let mut row = div()
                .when(ix > 0, |d| d.border_t_1().border_color(content(0.1)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .child(icon("smart-phone", 16.).text_color(content(0.45)))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_size(px(12.))
                                .child(phone.name.clone()),
                        )
                        .child(
                            icon_action(
                                SharedString::from(format!("host-remove-{id}-{}", phone.id)),
                                tr_fmt("Remove {name}", &[("name", &phone.name)]),
                                "trash",
                                28.,
                                14.,
                                0.4,
                                busy,
                            )
                            .when(!busy, |d| {
                                d.tab_index(0)
                                    .focus_visible(crate::theme::focus_ring)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.host_phones(&ask).removing = Some(phone_id.clone());
                                        cx.notify();
                                    }))
                            }),
                        ),
                );
            if confirming {
                let (yes, no) = (id.to_owned(), id.to_owned());
                let (phone_id, name) = (phone.id.clone(), phone.name.clone());
                row = row.child(
                    div()
                        .id(SharedString::from(format!("host-remove-confirm-{id}")))
                        .role(Role::Group)
                        .aria_label(tr_fmt("Confirm removing {name}", &[("name", &phone.name)]))
                        .border_t_1()
                        .border_color(content(0.1))
                        .bg(content(0.03))
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(paragraph(tr(
                            "It disconnects right away and can’t reach this machine again until you pair it with a new code.",
                        )))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(
                                    secondary_button(
                                        "host-remove-phone",
                                        tr("Remove phone"),
                                        true,
                                        busy,
                                    )
                                    .child(tr("Remove phone"))
                                    .when(!busy, |d| {
                                        d.on_click(cx.listener(move |this, _, _, cx| {
                                            this.revoke_host_phone(
                                                yes.clone(),
                                                phone_id.clone(),
                                                name.clone(),
                                                cx,
                                            )
                                        }))
                                    }),
                                )
                                .child(
                                    secondary_button(
                                        "host-remove-cancel",
                                        tr("Cancel"),
                                        false,
                                        false,
                                    )
                                    .child(tr("Cancel"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.host_phones(&no).removing = None;
                                        cx.notify();
                                    })),
                                ),
                        ),
                );
            }
            list = list.child(row);
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(content(0.65))
                        .child(tr("Phones paired with this machine")),
                )
                .child(list)
                .into_any_element(),
        )
    }
}

fn alert(text: impl Into<SharedString>) -> Div {
    div()
        .rounded_lg()
        .bg(red(0.05))
        .p_3()
        .text_size(px(12.))
        .line_height(px(19.5))
        .text_color(red(1.))
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("natsu-host-phones-{}", natsu_core::mono::new_id()))
    }

    fn access(phones: &[&str]) -> PhoneAccess {
        let devices: Vec<Value> = phones
            .iter()
            .map(|id| json!({"id": id, "name": id, "fingerprint": id}))
            .collect();
        PhoneAccess::parse(json!({"available": true, "enabled": true, "devices": devices})).unwrap()
    }

    #[test]
    fn hosts_that_are_offline_or_too_old_are_not_asked_for_phone_access() {
        let remote = Connections::new(directory());
        assert_eq!(
            read_report(&remote, "m", &Err("Machine is unreachable".into())),
            Report::Offline
        );
        let old = json!({"environmentId": "env", "capabilities": ["workspace.run"]});
        assert_eq!(read_report(&remote, "m", &Ok(old)), Report::Outdated);
        let new = json!({"environmentId": "env", "capabilities": [CAPABILITY]});
        assert!(matches!(
            read_report(&remote, "m", &Ok(new)),
            Report::Failed(_)
        ));
    }

    #[test]
    fn typed_addresses_must_be_ip_addresses_and_ipv6_is_bracketed() {
        assert_eq!(listen_address(" 192.168.1.20 ").unwrap(), "192.168.1.20");
        assert_eq!(listen_address("10.0.0.2:4000").unwrap(), "10.0.0.2:4000");
        assert_eq!(listen_address("fd7a::1").unwrap(), "[fd7a::1]");
        assert_eq!(listen_address("[fd7a::1]:4000").unwrap(), "[fd7a::1]:4000");
        for value in ["", "server.local", "10.0.0.2:0", "http://10.0.0.2"] {
            assert!(listen_address(value).is_err(), "{value}");
        }
    }

    #[test]
    fn a_check_from_before_a_change_is_dropped_and_a_new_phone_uses_up_the_code() {
        let mut phones = HostPhones::default();
        let began = phones.revisions();
        phones.checked("m".into(), Report::Access(Box::new(access(&["a"]))), &began);
        phones.machines.get_mut("m").unwrap().revision += 1;
        phones.checked("m".into(), Report::Offline, &began);
        let host = phones.machines.get_mut("m").unwrap();
        assert!(host.access().is_some());
        host.invite = Some(HostInvite {
            url: "natsu://pair".into(),
            expires: 1,
            qr: None,
            known: ["a".to_owned()].into(),
            copied: false,
            lease: InviteLease {
                remote: Arc::new(Connections::new(directory())),
                machine: None,
            },
        });
        host.update(access(&["a"]));
        assert!(host.invite.is_some());
        host.update(access(&["a", "b"]));
        assert!(host.invite.is_none());
        assert!(host.notice.contains('b'));
    }

    #[gpui::test]
    fn every_state_draws_and_unpaired_phones_are_named_before_access_turns_on(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::settings::{Preferences, Section, SettingsContext};
        let phone = natsu_core::mobile::Device {
            id: "1".into(),
            name: "Pixel".into(),
            fingerprint: "pixel".into(),
            push: None,
        };
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|cx| {
                    let context = SettingsContext {
                        mobile: Some(natsu_core::mobile::Status {
                            devices: vec![phone],
                            ..Default::default()
                        }),
                        ..Default::default()
                    };
                    let preferences = Preferences {
                        notifications: false,
                        ..Default::default()
                    };
                    let mut view =
                        SettingsView::new(Section::Connections, preferences, context, cx);
                    view.connections.machines = vec![Machine {
                        id: "m".into(),
                        name: "Server".into(),
                        endpoint: "http://127.0.0.1:1".into(),
                        environment_id: "env".into(),
                        ssh: None,
                    }];
                    view.host_phones("m").open = true;
                    view
                })
            })
            .unwrap()
        });
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        let status = |enabled: bool, paired: &str, tailscale: &str| {
            Report::Access(Box::new(
                PhoneAccess::parse(json!({
                    "available": true, "enabled": enabled,
                    "addresses": [{"host": "fd7a::1", "port": 38416}],
                    "relay": {"running": enabled, "error": "port in use"},
                    "fingerprint": "abc",
                    "devices": [{"id": "1", "name": "Pixel", "fingerprint": paired}],
                    "candidates": [{"host": "192.168.1.4", "kind": "lan"},
                        {"host": "100.64.0.2", "kind": "tailscale", "name": "server"}],
                    "tailscale": {"state": tailscale},
                }))
                .unwrap(),
            ))
        };
        for report in [
            Report::Offline,
            Report::Outdated,
            Report::Failed("refused".into()),
            Report::Access(Box::default()),
            status(true, "pixel", "running"),
            status(false, "other", "missing"),
        ] {
            window
                .update(visual, |view, _, cx| {
                    view.host_phones("m").report = Some(report);
                    cx.notify();
                })
                .unwrap();
            visual.refresh().unwrap();
            assert!(visual.debug_bounds("host-phones").is_some());
        }

        // Tailscale is the address offered first.
        window
            .update(visual, |view, _, cx| {
                assert_eq!(view.host_listen("m", cx).unwrap(), "100.64.0.2");
                view.enable_host_phones("m".into(), false, cx);
            })
            .unwrap();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("host-phones-confirm").is_some());
        window
            .update(visual, |view, _, cx| {
                assert!(view.dismiss_host_phones(cx));
                // Paired with the host already, so nothing is lost.
                view.host_phones("m").report = Some(status(false, "pixel", "running"));
                view.enable_host_phones("m".into(), false, cx);
                assert!(view.host_phones("m").confirming.is_none());
                let host = view.host_phones("m");
                host.report = Some(status(true, "pixel", "running"));
                host.invite = Some(HostInvite {
                    url: "natsu://pair?i=x".into(),
                    expires: now() + 60,
                    qr: qr("natsu://pair?i=x").map(Arc::new),
                    known: HashSet::new(),
                    copied: false,
                    lease: InviteLease {
                        remote: Arc::new(Connections::new(directory())),
                        machine: None,
                    },
                });
                cx.notify();
            })
            .unwrap();
        visual.refresh().unwrap();
        assert!(visual.debug_bounds("host-phones-invite").is_some());
    }
}
