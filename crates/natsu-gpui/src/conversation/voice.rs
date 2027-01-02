//! One explicit recording per request, one idle recognizer across chats. Partial text never touches the draft.
use super::*;
use crate::swarm::Tip;
use std::{
    io::{BufRead, BufReader, Write},
    ops::Range,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

#[derive(serde::Deserialize)]
#[serde(tag = "event", rename_all = "lowercase")]
enum Event {
    Runtime,
    Verifying,
    Loading,
    Device,
    Recording {
        seconds: u32,
        level: f32,
        text: String,
    },
    Transcribing,
    Done {
        text: String,
    },
    Error {
        reason: String,
    },
}

struct Worker(Option<Child>);

const KEEP_WARM: Duration = Duration::from_secs(600);

struct Idle {
    worker: Worker,
    rx: async_channel::Receiver<Event>,
    since: Instant,
    mock: bool,
}

// Only successfully finalized runs enter this slot. Taking it transfers
// exclusive ownership, so an eviction can never interrupt a recording.
static IDLE: std::sync::Mutex<Option<Idle>> = std::sync::Mutex::new(None);

fn expired(age: Duration, pressure: Option<u32>) -> bool {
    age >= KEEP_WARM || pressure.is_some_and(|level| level >= 2)
}

fn pressure() -> Option<u32> {
    natsu_core::resources::memory_usage().pressure()
}

impl Idle {
    fn reusable(&self) -> bool {
        !self.rx.is_closed() && self.rx.is_empty() && !expired(self.since.elapsed(), pressure())
    }

    fn park(worker: Worker, rx: async_channel::Receiver<Event>, mock: bool) {
        if worker.0.is_none() {
            return;
        }
        let idle = Self {
            worker,
            rx,
            since: Instant::now(),
            mock,
        };
        if !idle.reusable() {
            return;
        }
        let since = idle.since;
        *IDLE.lock().unwrap() = Some(idle);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(5));
                let mut slot = IDLE.lock().unwrap();
                let Some(current) = slot.as_ref() else { break };
                if current.since != since {
                    break;
                }
                if !current.reusable() {
                    slot.take();
                    break;
                }
            }
        });
    }

    fn take(mock: bool) -> Option<(Worker, async_channel::Receiver<Event>)> {
        let mut idle = IDLE.lock().unwrap().take()?;
        if idle.mock != mock || !idle.reusable() {
            return None;
        }
        let child = idle.worker.0.as_mut()?;
        if child.try_wait().ok()?.is_some() {
            return None;
        }
        child.stdin.as_mut()?.write_all(b"start\n").ok()?;
        Some((idle.worker, idle.rx))
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(child) = self.0.take() {
            natsu_core::process::retire(child);
        }
    }
}

impl Worker {
    fn stop(&mut self) -> bool {
        self.0
            .as_mut()
            .and_then(|c| c.stdin.as_mut())
            .is_some_and(|pipe| pipe.write_all(b"stop\n").is_ok())
    }
    fn start() -> Option<(Self, async_channel::Receiver<Event>)> {
        // Unit tests cannot open an audio device, even in a configured shell.
        if cfg!(test) {
            return Some((Self(None), async_channel::bounded(1).1));
        }
        Idle::take(false).or_else(|| Self::launch(false))
    }

    fn launch(mock: bool) -> Option<(Self, async_channel::Receiver<Event>)> {
        let (python, model) = crate::dictation::paths()?;
        if !python.is_absolute() || !model.is_absolute() {
            return None;
        }
        let mut cmd = Command::new(&python);
        cmd.current_dir(python.parent()?)
            .args([
                "-I",
                "-u",
                "-c",
                include_str!("../../../../scripts/voice/worker.py"),
            ])
            .arg(model)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        cmd.arg(if mock { "--mock" } else { "--microphone" });
        natsu_core::process::isolate(&mut cmd);
        let mut child = natsu_core::process::spawn_outside_worktrees(&mut cmd).ok()?;
        let stdout = child.stdout.take()?;
        let (tx, rx) = async_channel::bounded(16);
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(event) = serde_json::from_str(&line) else {
                    break;
                };
                if tx.send_blocking(event).is_err() {
                    break;
                }
            }
        });
        Some((Self(Some(child)), rx))
    }
}

// Use the same interpreter, embedded worker, Windows job, pipes and parser as
// the composer. This entry point cannot select a real input device.
pub(crate) fn check() -> bool {
    if !check_once(false) {
        return false;
    }
    let retained = IDLE.lock().unwrap().is_some();
    !retained || check_once(true)
}

fn check_once(warm: bool) -> bool {
    println!("{}", if warm { "warm" } else { "cold" });
    let start = Instant::now();
    let attempt = if warm {
        Idle::take(true)
    } else {
        Worker::launch(true)
    };
    let Some((mut worker, rx)) = attempt else {
        return false;
    };
    let mut recording = false;
    let mut stop = false;
    let mut finalizing = false;
    while start.elapsed() < Duration::from_secs(20) {
        let event = match rx.try_recv() {
            Ok(e) => e,
            Err(async_channel::TryRecvError::Closed) => return false,
            Err(_) => {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
        };
        let stage = match event {
            Event::Runtime => "runtime",
            Event::Verifying => "verify",
            Event::Loading => "model",
            Event::Device => "mock device",
            Event::Recording { .. } if !recording => {
                recording = true;
                "ready"
            }
            Event::Recording { .. } if !stop => {
                if !worker.stop() {
                    return false;
                }
                stop = true;
                "stop"
            }
            Event::Recording { .. } => continue,
            Event::Transcribing => {
                finalizing = true;
                "finalizing"
            }
            Event::Done { .. } => {
                println!("{} ms done", start.elapsed().as_millis());
                if !warm && stop && finalizing {
                    Idle::park(worker, rx, true);
                    if IDLE.lock().unwrap().is_none() {
                        println!("Idle model released under memory pressure");
                        return true;
                    }
                }
                return stop && finalizing;
            }
            Event::Error { .. } => return false,
        };
        println!("{} ms {stage}", start.elapsed().as_millis());
    }
    false
}

#[derive(Default)]
struct Draft {
    before: SharedString,
    range: Range<usize>,
}

struct Run {
    terms: async_channel::Receiver<Vec<String>>,
    draft: Draft,
    session: i64,
    worker: Worker,
    _task: gpui::Task<()>,
    _activation: Subscription,
    _closed: Subscription,
    phase: Phase,
    seconds: u32,
    level: f32,
    preview: String,
    started: Instant,
    stage: &'static str,
    last: Instant,
}
#[derive(PartialEq)]
enum Phase {
    Preparing,
    Recording,
    Transcribing,
}

pub(super) struct State {
    pub(super) enabled: bool,
    run: Option<Run>,
    // Keep swallowing auto-repeated Enter until key-up, even if ASR
    // finishes before the user lifts the key.
    keys: Option<Subscription>,
    enter_down: bool,
    raw: Option<String>,
    undo: Option<(SharedString, Draft)>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            enabled: crate::dictation::available(),
            run: None,
            keys: None,
            enter_down: false,
            raw: None,
            undo: None,
        }
    }
}
impl State {
    pub(super) fn run_reset(&mut self) {
        self.enter_down = false;
        self.keys = None;
        self.run = None;
    }
    fn finish(&mut self) -> Option<Run> {
        if !self.enter_down {
            self.keys = None;
        }
        self.run.take()
    }
    pub(super) fn active(&self) -> bool {
        self.run.is_some()
    }
    pub(super) fn draft_changed(&mut self, content: &SharedString, cx: &mut Context<Conversation>) {
        if self
            .undo
            .as_ref()
            .is_some_and(|(after, _)| after != content)
        {
            self.raw = None;
            self.undo = None;
            cx.notify();
        }
        if self
            .run
            .as_ref()
            .is_some_and(|r| r.draft.before != *content)
        {
            self.finish();
            cx.notify();
        }
    }
}

fn spaced(draft: &Draft, words: &str) -> String {
    let words = words.trim();
    let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    let mut result = String::new();
    if word(draft.before[..draft.range.start].chars().next_back()) && word(words.chars().next()) {
        result.push(' ');
    }
    result.push_str(words);
    if word(draft.before[draft.range.end..].chars().next()) && word(words.chars().next_back()) {
        result.push(' ');
    }
    result
}

impl Conversation {
    pub(super) fn cancel_voice(&mut self, cx: &mut Context<Self>) {
        self.voice.finish();
        cx.notify();
    }
    pub(super) fn voice_release(
        &mut self,
        e: &gpui::KeyUpEvent,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        if e.keystroke.key == "enter" {
            self.voice.enter_down = false;
            if !self.voice.active() {
                self.voice.keys = None;
            }
        }
    }
    pub(super) fn voice_key(
        &mut self,
        e: &gpui::KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.input.focus_handle(cx).is_focused(w) {
            return;
        }
        let key = e.keystroke.unparse();
        let custom = cx
            .try_global::<crate::settings::Preferences>()
            .and_then(|p| p.keybindings.get("Chat: Toggle dictation"));
        if custom.map_or(Some("ctrl-shift-m"), |v| v.as_deref()) == Some(key.as_str()) {
            cx.stop_propagation();
            if !e.is_held {
                self.toggle_voice(w, cx);
            }
        } else if key == "ctrl-z" && self.voice.undo.is_some() && !self.voice.active() {
            cx.stop_propagation();
            self.undo_voice(w, cx);
        }
    }
    fn restore_raw(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(raw) = self.voice.raw.as_ref()
            && let Some((after, draft)) = self.voice.undo.as_mut()
            && self.input.read(cx).content == *after
            && self.input.read(cx).dictation_selection().is_some()
        {
            let words = spaced(draft, raw);
            let retained = draft.before.len() - draft.range.len();
            if retained + words.len() > input::MAX_BYTES {
                self.show_notice(tr("Dictation failed. Your draft is unchanged."), cx);
                return;
            }
            let range = draft.range.start..draft.range.start + (after.len() - retained);
            *after = self.input.update(cx, |i, cx| {
                i.replace_completion(range, &words, w, cx);
                i.content.clone()
            });
            self.voice.raw = None;
            w.focus(&self.input.focus_handle(cx), cx);
            cx.notify();
        }
    }
    fn undo_voice(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.voice.raw = None;
        if let Some((after, draft)) = self.voice.undo.take() {
            self.input.update(cx, |i, cx| {
                if i.content == after && i.dictation_selection().is_some() {
                    i.set_text(draft.before.to_string(), cx);
                    i.select_range(draft.range, cx);
                }
            });
            w.focus(&self.input.focus_handle(cx), cx);
            cx.notify();
        }
    }
    fn toggle_voice(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(run) = &mut self.voice.run {
            match run.phase {
                Phase::Preparing => self.cancel_voice(cx),
                Phase::Recording => {
                    run.phase = Phase::Transcribing;
                    if !run.worker.stop() && !cfg!(test) {
                        self.cancel_voice(cx);
                        self.show_notice(tr("Dictation failed. Your draft is unchanged."), cx);
                    }
                    cx.notify();
                }
                Phase::Transcribing => {}
            }
            return;
        }
        let input = self.input.read(cx);
        let Some(range) = input.dictation_selection() else {
            return;
        };
        let draft = Draft {
            before: input.content.clone(),
            range,
        };
        let focus = self.input.focus_handle(cx);
        w.focus(&focus, cx);
        let started = Instant::now();
        let Some((worker, rx)) = Worker::start() else {
            self.show_notice(tr("Check the local dictation runtime and model paths."), cx);
            return;
        };
        let weak = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, w, cx| {
            if !focus.is_focused(w) {
                return;
            }
            let key = event.keystroke.key.as_str();
            if matches!(key, "escape" | "enter") {
                cx.stop_propagation();
                let _ = weak.update(cx, |this, cx| {
                    if key == "escape" {
                        this.cancel_voice(cx);
                    } else if this.voice.active() {
                        this.voice.enter_down = true;
                        this.toggle_voice(w, cx);
                    }
                });
            }
        });
        let activation = cx.observe_window_activation(w, |this, w, cx| {
            if !w.is_window_active() {
                this.voice.run_reset();
                cx.notify();
            }
        });
        let id = w.window_handle().window_id();
        let weak = cx.weak_entity();
        let closed = cx.on_window_closed(move |cx, closed| {
            if id == closed {
                let _ = weak.update(cx, |this, cx| this.cancel_voice(cx));
            }
        });
        let task = cx.spawn_in(w, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                if !this
                    .update_in(cx, |this, w, cx| this.poll_voice(&rx, w, cx))
                    .unwrap_or(false)
                {
                    break;
                }
            }
        });
        self.voice.keys = Some(keys);
        let (tx, terms) = async_channel::bounded(1);
        if cx
            .try_global::<crate::settings::Preferences>()
            .is_some_and(|p| p.dictation.extract)
            && !self.is_remote()
        {
            let cwd = self.summary.cwd.clone();
            cx.background_executor()
                .spawn(async move {
                    let _ = tx.try_send(crate::dictation::discover(&cwd));
                })
                .detach();
        }
        self.voice.run = Some(Run {
            terms,
            draft,
            session: self.summary.id,
            worker,
            _task: task,

            _activation: activation,
            _closed: closed,
            phase: Phase::Preparing,
            seconds: 0,
            level: 0.,
            preview: String::new(),
            started,
            stage: "Starting dictation",
            last: Instant::now(),
        });
        cx.notify();
    }

    fn poll_voice(
        &mut self,
        rx: &async_channel::Receiver<Event>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(run) = &mut self.voice.run else {
            return false;
        };
        if self.summary.id != run.session
            || !w.is_window_active()
            || !w.is_visible()
            || !self.input.focus_handle(cx).is_focused(w)
            || !w.context_stack().iter().any(|c| c.contains("Composer"))
        {
            self.cancel_voice(cx);
            return false;
        }
        self.drain_voice(rx, w, cx)
    }
    fn drain_voice(
        &mut self,
        rx: &async_channel::Receiver<Event>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(run) = &mut self.voice.run else {
            return false;
        };
        while let Ok(event) = rx.try_recv() {
            run.last = Instant::now();
            match event {
                Event::Runtime => run.stage = "Loading speech libraries",
                Event::Verifying => run.stage = "Checking speech model",
                Event::Loading => run.stage = "Loading speech model",
                Event::Device => run.stage = "Opening microphone",
                Event::Recording {
                    seconds,
                    level,
                    text,
                } => {
                    if run.phase != Phase::Transcribing {
                        run.phase = Phase::Recording;
                    }
                    run.seconds = seconds;
                    run.level = level;
                    run.preview = text;
                }
                Event::Transcribing => run.phase = Phase::Transcribing,
                Event::Done { text } => {
                    let finished = self.voice.finish().unwrap();
                    Idle::park(finished.worker, rx.clone(), false);
                    let terms = finished.terms.try_recv().unwrap_or_default();
                    let corrected = cx
                        .try_global::<crate::settings::Preferences>()
                        .map(|p| p.dictation.apply(&self.summary.cwd, &text, &terms))
                        .unwrap_or_else(|| text.clone());
                    if self.insert_voice(finished.draft, &corrected, w, cx) && corrected != text {
                        self.voice.raw = Some(text);
                    }
                    return false;
                }
                Event::Error { reason } => {
                    self.cancel_voice(cx);
                    let message = match reason.as_str() {
                        "runtime" => tr("Check the local dictation runtime and model paths."),
                        "model" => {
                            tr("Check the dictation runtime and reimport the verified model.")
                        }
                        "device" => tr(
                            "Check the default microphone, Windows microphone access and other audio apps.",
                        ),
                        _ => tr("Dictation failed. Your draft is unchanged."),
                    };
                    self.show_notice(message, cx);
                    return false;
                }
            }
            cx.notify();
        }
        if run.phase == Phase::Preparing {
            let elapsed = run.started.elapsed().as_secs() as u32;
            if elapsed >= 15 {
                let stage = tr(run.stage);
                self.cancel_voice(cx);
                self.show_notice(
                    format!(
                        "{} · {}",
                        stage,
                        tr("Timed out. Click the microphone to retry.")
                    ),
                    cx,
                );
                return false;
            }
            if run.seconds != elapsed {
                run.seconds = elapsed;
                cx.notify();
            }
        }
        if (rx.is_closed() && rx.is_empty()) || run.last.elapsed() > Duration::from_secs(10) {
            self.cancel_voice(cx);
            self.show_notice(tr("Dictation failed. Your draft is unchanged."), cx);
            return false;
        }
        true
    }

    fn insert_voice(
        &mut self,
        draft: Draft,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let input = self.input.read(cx);
        if text.trim().is_empty() {
            self.show_notice(tr("No speech detected."), cx);
        } else if input.content == draft.before
            && input.dictation_selection() == Some(draft.range.clone())
        {
            let words = spaced(&draft, text);
            // The regular edit path truncates at the byte limit. Never erase
            // selected text in exchange for an incomplete utterance.
            if draft.before.len() - draft.range.len() + words.len() > input::MAX_BYTES {
                self.show_notice(tr("Dictation failed. Your draft is unchanged."), cx);
                return false;
            }
            let after = self.input.update(cx, |i, cx| {
                i.replace_completion(draft.range.clone(), &words, w, cx);
                i.content.clone()
            });
            self.voice.raw = None;
            self.voice.undo = Some((after, draft));
            cx.notify();
            return true;
        } else {
            self.show_notice(tr("Draft or selection changed. Dictation cancelled."), cx);
        }
        cx.notify();
        false
    }

    pub(super) fn voice_buttons(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.voice.enabled {
            return None;
        }
        let mut tip = tr("Start local dictation").to_string();
        if let Some(key) = cx
            .try_global::<crate::settings::Preferences>()
            .and_then(|p| crate::settings::command_shortcut(p, "Chat: Toggle dictation"))
        {
            tip.push_str(&format!(" ({key})"));
        }
        Some(
            div()
                .flex()
                .gap_1()
                .when(self.voice.raw.is_some(), |d| {
                    d.child(
                        tool_pill("voice-original", tr("Restore original dictation"))
                            .tip(tr("Restore original dictation"))
                            .child(icon("rotate-ccw", 14.))
                            .on_click(cx.listener(|this, _, w, cx| this.restore_raw(w, cx))),
                    )
                })
                .when(self.voice.undo.is_some(), |d| {
                    d.child(
                        tool_pill("voice-undo", tr("Undo dictation"))
                            .tip(tr("Undo dictation"))
                            .child(icon("undo", 14.))
                            .on_click(cx.listener(|this, _, w, cx| this.undo_voice(w, cx))),
                    )
                })
                .child(
                    tool_pill("voice-start", tr("Start local dictation"))
                        .tip(tip)
                        .debug_selector(|| "voice-start".into())
                        .child(icon("voice-mic", 16.).text_color(content(0.85)))
                        .on_click(cx.listener(|this, _, w, cx| this.toggle_voice(w, cx))),
                )
                .into_any_element(),
        )
    }
    pub(super) fn voice_bar(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let run = self.voice.run.as_ref()?;
        let label = match run.phase {
            Phase::Preparing => tr(run.stage),
            Phase::Recording => tr("Recording"),
            Phase::Transcribing => tr("Transcribing"),
        };
        let preview: String = run
            .preview
            .chars()
            .rev()
            .take(70)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .px_2()
                .pb_2()
                .text_size(px(12.))
                .when(!preview.is_empty(), |d| {
                    d.child(div().text_color(content(0.75)).child(preview))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icon("voice-mic", 16.).text_color(accent_color()))
                        .child(format!(
                            "{label} {:02}:{:02}",
                            run.seconds / 60,
                            run.seconds % 60
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(4.))
                                .rounded_full()
                                .bg(content(0.12))
                                .child(
                                    div()
                                        .h_full()
                                        .rounded_full()
                                        .bg(accent_color())
                                        .w(gpui::relative(run.level.clamp(0., 1.))),
                                ),
                        )
                        .child(
                            tool_pill("voice-cancel", tr("Cancel"))
                                .child(tr("Cancel"))
                                .on_click(cx.listener(|this, _, _, cx| this.cancel_voice(cx))),
                        )
                        .when(run.phase == Phase::Recording, |d| {
                            d.child(
                                tool_pill("voice-stop", tr("Done"))
                                    .child(tr("Done"))
                                    .on_click(
                                        cx.listener(|this, _, w, cx| this.toggle_voice(w, cx)),
                                    ),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[test]
    fn idle_expiry_uses_time_or_system_memory_pressure() {
        assert!(!expired(KEEP_WARM - Duration::from_secs(1), Some(1)));
        assert!(expired(KEEP_WARM, None));
        assert!(expired(Duration::ZERO, Some(2)));
        assert!(expired(Duration::ZERO, Some(4)));
    }

    #[test]
    fn spaces_only_between_ascii_words() {
        for (before, offset, words, want) in [
            ("开始结束", 6, " 测试 ", "测试"),
            ("请。", 3, "API", "API"),
            ("ab", 1, "code", " code "),
            ("ab", 1, "汉字", "汉字"),
            ("a!", 1, "test", " test"),
        ] {
            let draft = Draft {
                before: before.into(),
                range: offset..offset,
            };
            assert_eq!(spaced(&draft, words), want);
        }
    }

    #[gpui::test]
    fn final_only_replacements_keep_raw_and_original_selection(cx: &mut TestAppContext) {
        let window = super::super::menu_tests::conversation(cx);
        cx.update(|cx| cx.set_global(crate::settings::Preferences::default()));
        window
            .update(cx, |chat, w, cx| {
                chat.input.update(cx, |i, cx| {
                    i.set_text("查这个。".into(), cx);
                    i.select_range(3..9, cx);
                });
                chat.toggle_voice(w, cx);
                let (tx, rx) = async_channel::bounded(2);
                tx.try_send(Event::Done {
                    text: "s q light".into(),
                })
                .unwrap();
                chat.drain_voice(&rx, w, cx);
                assert_eq!(chat.input.read(cx).content.as_ref(), "查SQLite。");
                chat.restore_raw(w, cx);
                assert_eq!(chat.input.read(cx).content.as_ref(), "查s q light。");
                chat.undo_voice(w, cx);
                assert_eq!(chat.input.read(cx).content.as_ref(), "查这个。");
                assert_eq!(chat.input.read(cx).dictation_selection(), Some(3..9));
            })
            .unwrap();
    }

    #[gpui::test]
    fn streaming_replaces_selection_once_and_undo_restores_it(cx: &mut TestAppContext) {
        let window = super::super::menu_tests::conversation(cx);
        window
            .update(cx, |chat, w, cx| {
                chat.voice.enabled = true;
                chat.input.update(cx, |i, cx| {
                    i.set_text("请改这里。".into(), cx);
                    i.select_range(3..12, cx);
                });
                chat.toggle_voice(w, cx);
                let (tx, rx) = async_channel::bounded(4);
                tx.try_send(
                    serde_json::from_str(
                        r#"{"event":"recording","seconds":3,"level":0.7,"text":"预览"}"#,
                    )
                    .unwrap(),
                )
                .unwrap();
                assert!(chat.drain_voice(&rx, w, cx));
                assert_eq!(chat.input.read(cx).content.as_ref(), "请改这里。");
                assert_eq!(chat.voice.run.as_ref().unwrap().preview, "预览");
                chat.toggle_voice(w, cx);
                assert!(matches!(
                    chat.voice.run.as_ref().unwrap().phase,
                    Phase::Transcribing
                ));
                tx.try_send(Event::Done {
                    text: "检查 API".into(),
                })
                .unwrap();
                assert!(!chat.drain_voice(&rx, w, cx));
                assert_eq!(chat.input.read(cx).content.as_ref(), "请检查 API。");
                assert!(!chat.busy);
                chat.undo_voice(w, cx);
                assert_eq!(chat.input.read(cx).content.as_ref(), "请改这里。");
                assert_eq!(chat.input.read(cx).dictation_selection(), Some(3..12));
            })
            .unwrap();
    }

    #[gpui::test]
    fn cancellation_errors_and_late_results_preserve_draft(cx: &mut TestAppContext) {
        let window = super::super::menu_tests::conversation(cx);
        window
            .update(cx, |chat, w, cx| {
                chat.input
                    .update(cx, |i, cx| i.set_text("draft".into(), cx));
                chat.toggle_voice(w, cx);
                chat.cancel_voice(cx);
                let (tx, rx) = async_channel::bounded(1);
                tx.try_send(Event::Done {
                    text: "late".into(),
                })
                .unwrap();
                assert!(!chat.drain_voice(&rx, w, cx));
                chat.toggle_voice(w, cx);
                chat.input.update(cx, |i, cx| i.select_range(0..5, cx));
                assert!(!chat.drain_voice(&rx, w, cx));
                for event in [
                    Event::Error {
                        reason: "device".into(),
                    },
                    Event::Done { text: " ".into() },
                    Event::Done {
                        text: "字".repeat(input::MAX_BYTES),
                    },
                ] {
                    chat.toggle_voice(w, cx);
                    tx.try_send(event).unwrap();
                    assert!(!chat.drain_voice(&rx, w, cx));
                }
                assert_eq!(chat.input.read(cx).content.as_ref(), "draft");
                assert!(!chat.busy);
            })
            .unwrap();
    }

    #[gpui::test]
    fn finish_key_and_blur_preserve_draft(cx: &mut TestAppContext) {
        let window = super::super::menu_tests::conversation(cx);
        // GPUI intentionally suppresses focus paths in inactive windows.
        window.update(cx, |_, w, _| w.activate_window()).unwrap();
        cx.run_until_parked();
        cx.refresh().unwrap();
        window
            .update(cx, |chat, w, cx| {
                chat.voice.enabled = true;
                chat.input
                    .update(cx, |i, cx| i.set_text("private".into(), cx));
                chat.toggle_voice(w, cx);
                chat.voice.run.as_mut().unwrap().phase = Phase::Recording;
            })
            .unwrap();
        cx.refresh().unwrap();
        cx.simulate_keystrokes(window.into(), "enter");
        window
            .update(cx, |chat, w, cx| {
                assert!(matches!(
                    chat.voice.run.as_ref().unwrap().phase,
                    Phase::Transcribing
                ));
                assert!(w.is_window_active());
                assert!(w.context_stack().iter().any(|c| c.contains("Composer")));
                w.blur(cx);
            })
            .unwrap();
        cx.refresh().unwrap();
        cx.run_until_parked();
        window
            .update(cx, |chat, _, cx| {
                assert!(!chat.voice.active());
                assert_eq!(chat.input.read(cx).content.as_ref(), "private");
                assert!(!chat.busy);
            })
            .unwrap();
    }

    #[gpui::test]
    fn preparation_timeout_cancel_and_retry(cx: &mut TestAppContext) {
        let window = super::super::menu_tests::conversation(cx);
        window
            .update(cx, |chat, w, cx| {
                chat.input
                    .update(cx, |i, cx| i.set_text("untouched".into(), cx));
                chat.toggle_voice(w, cx);
                let (tx, rx) = async_channel::bounded(8);
                for stage in ["runtime", "verifying", "loading", "device"] {
                    tx.try_send(
                        serde_json::from_value(serde_json::json!({"event": stage})).unwrap(),
                    )
                    .unwrap();
                    assert!(chat.drain_voice(&rx, w, cx));
                }
                let run = chat.voice.run.as_mut().unwrap();
                assert_eq!(run.stage, "Opening microphone");
                run.started -= Duration::from_secs(16);
                assert!(!chat.drain_voice(&rx, w, cx));
                assert!(!chat.voice.active());
                chat.toggle_voice(w, cx);
                assert!(chat.voice.active());
                chat.toggle_voice(w, cx);
                assert!(!chat.voice.active());
                chat.toggle_voice(w, cx);
                tx.try_send(Event::Recording {
                    seconds: 0,
                    level: 0.,
                    text: String::new(),
                })
                .unwrap();
                assert!(chat.drain_voice(&rx, w, cx));
                assert!(matches!(
                    chat.voice.run.as_ref().unwrap().phase,
                    Phase::Recording
                ));
                drop(tx);
                assert!(!chat.drain_voice(&rx, w, cx));
                assert!(!chat.voice.active());
                assert_eq!(chat.input.read(cx).content.as_ref(), "untouched");
            })
            .unwrap();
    }

    #[gpui::test]
    fn custom_binding_and_disabled_binding(cx: &mut TestAppContext) {
        let window = super::super::menu_tests::conversation(cx);
        let configure = |key: Option<&str>, cx: &mut TestAppContext| {
            let mut preferences = crate::settings::Preferences::default();
            preferences
                .keybindings
                .insert("Chat: Toggle dictation".into(), key.map(str::to_owned));
            cx.update(|cx| cx.set_global(preferences));
            window
                .update(cx, |chat, _, cx| {
                    chat.voice.enabled = true;
                    cx.notify();
                })
                .unwrap();
            cx.refresh().unwrap();
        };
        configure(Some("ctrl-shift-y"), cx);
        cx.simulate_keystrokes(window.into(), "ctrl-shift-m");
        window
            .update(cx, |chat, _, _| assert!(!chat.voice.active()))
            .unwrap();
        cx.simulate_keystrokes(window.into(), "ctrl-shift-y");
        window
            .update(cx, |chat, _, _| assert!(chat.voice.active()))
            .unwrap();
        cx.simulate_keystrokes(window.into(), "escape");
        configure(None, cx);
        cx.simulate_keystrokes(window.into(), "ctrl-shift-y ctrl-shift-m");
        window
            .update(cx, |chat, _, _| assert!(!chat.voice.active()))
            .unwrap();
    }

    #[gpui::test]
    fn shortcut_and_escape_do_not_send(cx: &mut TestAppContext) {
        let window = super::super::menu_tests::conversation(cx);
        window
            .update(cx, |chat, _, cx| {
                chat.voice.enabled = true;
                chat.input
                    .update(cx, |i, cx| i.set_text("private".into(), cx));
                cx.notify();
            })
            .unwrap();
        cx.refresh().unwrap();
        cx.simulate_keystrokes(window.into(), "ctrl-shift-m");
        window
            .update(cx, |chat, _, _| assert!(chat.voice.active()))
            .unwrap();
        cx.simulate_keystrokes(window.into(), "escape");
        window
            .update(cx, |chat, _, cx| {
                assert!(!chat.voice.active());
                assert_eq!(chat.input.read(cx).content.as_ref(), "private");
                assert!(!chat.busy);
            })
            .unwrap();
    }
}
