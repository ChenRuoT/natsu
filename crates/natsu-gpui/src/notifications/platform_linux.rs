//! Freedesktop notifications over D-Bus (notify-rust). Each shown notification
//! keeps a background thread that waits for its click, close, or dismissal.
use natsu_core::i18n::tr;
use std::{
    collections::VecDeque,
    pin::pin,
    sync::{Arc, Mutex, mpsc::Receiver},
    task::{Context, Poll, Wake, Waker},
};

use notify_rust::{Hint, NotificationResponse};

use super::{Notification, Permission, Target, spawned};

/// Matches the packaged `natsu.desktop` and its icon.
const DESKTOP_ENTRY: &str = "natsu";
const SHOW: &str = "show";

/// Notifications still listened to. Some servers (GNOME) keep notifications in
/// their tray without ever reporting a close, so older listeners age out.
const KEPT_LISTENERS: usize = 64;

static CLICKS: Mutex<VecDeque<Target>> = Mutex::new(VecDeque::new());
/// Stop senders for listened notifications, oldest first, by tag. `true` also
/// closes the notification; `false` only stops listening.
static OPEN: Mutex<VecDeque<(String, async_channel::Sender<bool>)>> = Mutex::new(VecDeque::new());

pub fn initialize() -> bool {
    true
}

/// Freedesktop servers have no permission model; without a server, nothing shows.
pub fn permission() -> Receiver<Permission> {
    spawned(|| match notify_rust::get_server_information() {
        Ok(_) => Permission::Granted,
        Err(_) => Permission::Unsupported,
    })
}

pub fn request_permission() -> Receiver<Permission> {
    permission()
}

pub fn show(notification: Notification) -> Receiver<Result<(), String>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut native = notify_rust::Notification::new();
        native
            .appname(natsu_core::app_update::APP_NAME)
            .summary(&notification.subtitle)
            .body(&escape_markup(&notification.body))
            .icon(DESKTOP_ENTRY)
            .hint(Hint::DesktopEntry(DESKTOP_ENTRY.into()))
            .action("default", tr("Show"))
            .action(SHOW, tr("Show"));
        native.hint(if notification.sound {
            Hint::SoundName("message-new-instant".into())
        } else {
            Hint::SuppressSound(true)
        });
        let handle = match native.show() {
            Ok(handle) => handle,
            Err(error) => {
                let _ = sender.send(Err(error.to_string()));
                return;
            }
        };
        let _ = sender.send(Ok(()));
        let (stop, stopped) = async_channel::bounded(1);
        if let Ok(mut open) = OPEN.lock() {
            // A newer notification with the same tag replaces the older one.
            if let Some(index) = open.iter().position(|(tag, _)| *tag == notification.tag)
                && let Some((_, previous)) = open.remove(index)
            {
                let _ = previous.try_send(true);
            }
            // The oldest stays on screen; only its listener goes.
            if open.len() >= KEPT_LISTENERS
                && let Some((_, oldest)) = open.pop_front()
            {
                let _ = oldest.try_send(false);
            }
            open.push_back((notification.tag.clone(), stop.clone()));
        }
        let target = Target::from_tag(&notification.tag);
        // None once the server reports a click or a close for this notification;
        // otherwise whether the stop asked to close it.
        let stop_reason = block_on(async {
            let mut wait = pin!(handle.wait_for_action_async(|response| {
                if let Some(target) = target
                    && match response {
                        NotificationResponse::Default => true,
                        NotificationResponse::Action(action) => action == SHOW,
                        _ => false,
                    }
                    && let Ok(mut queue) = CLICKS.lock()
                {
                    queue.push_back(target);
                }
            }));
            let mut stopped = pin!(stopped.recv());
            std::future::poll_fn(|cx| {
                if wait.as_mut().poll(cx).is_ready() {
                    Poll::Ready(None)
                } else if let Poll::Ready(close) = stopped.as_mut().poll(cx) {
                    Poll::Ready(Some(close.unwrap_or(false)))
                } else {
                    Poll::Pending
                }
            })
            .await
        });
        if stop_reason == Some(true) {
            block_on(handle.close_async());
        }
        if let Ok(mut open) = OPEN.lock() {
            open.retain(|(_, sender)| !sender.same_channel(&stop));
        }
    });
    receiver
}

/// Freedesktop servers with body markup parse `&`, `<` and `>`.
fn escape_markup(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

/// Drives a future on the current thread; notify-rust's zbus futures wake
/// through their own I/O thread.
fn block_on<T>(future: impl Future<Output = T>) -> T {
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let mut future = pin!(future);
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut cx) {
            return value;
        }
        std::thread::park();
    }
}

pub fn drain_clicks() -> Vec<Target> {
    CLICKS
        .lock()
        .map(|mut queue| queue.drain(..).collect())
        .unwrap_or_default()
}

/// Freedesktop has no app badge; the in-app counts carry it.
pub fn set_dock_badge(_: usize) {}

pub fn dismiss(tag: &str) {
    let sender = OPEN.lock().ok().and_then(|mut open| {
        let index = open.iter().position(|(open_tag, _)| open_tag == tag)?;
        open.remove(index).map(|(_, sender)| sender)
    });
    if let Some(sender) = sender {
        let _ = sender.try_send(true);
    }
}

pub fn open_settings() -> Result<(), String> {
    Err(tr("Notification settings are unavailable on this platform").into())
}
