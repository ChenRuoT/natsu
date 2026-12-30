//! Times the main conversation's model output. A turn's duration says little
//! about it: tools, commands and approvals often take most of a turn.
//!
//! A model call's window runs from its first output, thinking included, to its
//! last. Its tokens count only together with that window, and only when the
//! window covers all of them. A provider that does not say when a call wrote
//! what gets no speed rather than a wrong one.
use super::{Kind, Protocol, Value};
use crate::agent::TurnMetrics;

const SHORTEST_MS: u64 = TurnMetrics::SHORTEST_TIMED_MS;
/// Codex reports whole items, and short calls often arrive all at once. Its
/// saved sessions give steady speeds only for windows of a second or more.
const SHORTEST_CODEX_MS: u64 = 1000;

#[derive(Default)]
pub(super) struct Timing {
    /// When the frame being handled arrived, in Unix milliseconds.
    pub at: u64,
    first: Option<u64>,
    call: Option<Call>,
    tokens: u64,
    ms: u64,
}
struct Call {
    from: u64,
    to: u64,
    /// A tool runs now, so nothing later belongs to the window.
    ended: bool,
    /// Some of its output falls outside the window.
    partial: bool,
    thought: bool,
}

impl Timing {
    /// The model has written something.
    pub fn seen(&mut self, at: u64) {
        self.first.get_or_insert(at);
    }
    fn wrote(&mut self, at: u64) -> &mut Call {
        self.seen(at);
        let call = self.call.get_or_insert(Call {
            from: at,
            to: at,
            ended: false,
            partial: false,
            thought: false,
        });
        if !call.ended {
            call.to = call.to.max(at);
        }
        call
    }
    /// The call wrote `tokens`; the next output starts another one.
    fn billed(&mut self, tokens: u64, shortest: u64) {
        if let Some(call) = self.call.take().filter(|call| !call.partial) {
            self.add(tokens, call.to.saturating_sub(call.from), shortest);
        }
    }
    fn add(&mut self, tokens: u64, ms: u64, shortest: u64) {
        if tokens > 0 && ms >= shortest {
            self.tokens += tokens;
            self.ms += ms;
        }
    }
    /// Replace what was timed, for a provider that repeats its messages.
    pub fn set_calls(&mut self, calls: impl Iterator<Item = (u64, u64)>) {
        (self.tokens, self.ms) = (0, 0);
        for (tokens, ms) in calls {
            self.add(tokens, ms, SHORTEST_MS);
        }
    }
    pub fn codex_billed(&mut self, tokens: u64) {
        self.billed(tokens, SHORTEST_CODEX_MS);
    }
}

impl Protocol {
    /// Note what a frame says about the model's output, before it is handled.
    pub(super) fn time_output(&mut self, v: &Value) {
        match self.request.kind {
            Kind::Codex => self.time_codex(v),
            Kind::Claude => self.time_claude(v),
            kind if kind.is_pi() => self.time_pi(v),
            // ACP reports no usage per model call; only the wait is known.
            _ => {}
        }
    }
    /// Complete a reading with what has been timed so far.
    pub(super) fn timed(&self, metrics: &mut TurnMetrics) {
        let sent = self.request.settings.turn_model.as_ref();
        let sent = sent.and_then(|turn| turn.started_at);
        metrics.first_token_ms = self
            .timing
            .first
            .zip(sent)
            .map(|(first, sent)| first.saturating_sub(sent));
        if metrics.timed_output_ms == 0 {
            metrics.timed_output_tokens = self.timing.tokens;
            metrics.timed_output_ms = self.timing.ms;
        }
    }
    fn time_claude(&mut self, v: &Value) {
        if !v["parent_tool_use_id"].is_null() {
            return;
        }
        let at = self.timing.at;
        let event = &v["event"];
        match (v["type"].as_str(), event["type"].as_str()) {
            (Some("stream_event"), Some("message_start")) => self.timing.call = None,
            (Some("stream_event"), Some("content_block_start")) => {
                self.timing.wrote(at);
            }
            (Some("stream_event"), Some("message_delta")) if self.timing.call.is_some() => {
                self.timing.wrote(at);
                let tokens = event["usage"]["output_tokens"].as_u64().unwrap_or(0);
                self.timing.billed(tokens, SHORTEST_MS);
            }
            (Some("assistant"), _) => self.timing.seen(at),
            _ => {}
        }
    }
    /// `thread/tokenUsage/updated` follows the call's tools, so the window ends
    /// when the first of them starts.
    fn time_codex(&mut self, v: &Value) {
        let p = &v["params"];
        let thread = p["threadId"].as_str();
        let turn = p["turnId"].as_str();
        if thread.is_some() && thread != self.request.provider_id.as_deref()
            || turn.is_some() && turn == self.previous_turn.as_deref()
        {
            return;
        }
        let started = match v["method"].as_str() {
            Some("item/started") => true,
            Some("item/completed") => false,
            // The interrupted call is made again.
            Some("error") => {
                self.timing.call = None;
                return;
            }
            _ => return,
        };
        let key = if started {
            "startedAtMs"
        } else {
            "completedAtMs"
        };
        let at = p[key].as_u64().unwrap_or(self.timing.at);
        match p["item"]["type"].as_str().unwrap_or("") {
            "reasoning" | "agentMessage" => {
                self.timing.wrote(at);
            }
            "userMessage" | "contextCompaction" => {}
            kind if started => {
                let call = self.timing.wrote(at);
                call.ended = true;
                // These start while the model still writes them.
                call.partial |= matches!(kind, "fileChange" | "plan" | "webSearch");
            }
            _ => {}
        }
    }
    fn time_pi(&mut self, v: &Value) {
        let at = self.timing.at;
        let assistant = v["message"]["role"] == "assistant";
        match v["type"].as_str() {
            // Announced as soon as the provider answers, before any output.
            Some("message_start") if assistant => self.timing.call = None,
            Some("message_update") => {
                let kind = v["assistantMessageEvent"]["type"].as_str().unwrap_or("");
                if !matches!(kind, "" | "start" | "done" | "error") {
                    self.timing.wrote(at).thought |= kind.starts_with("thinking");
                }
            }
            Some("message_end") if assistant => {
                let usage = &v["message"]["usage"];
                if let Some(call) = &mut self.timing.call {
                    // Thinking that was billed but never shown.
                    call.partial = !call.thought && usage["reasoning"].as_u64().unwrap_or(0) > 0;
                }
                self.timing
                    .billed(usage["output"].as_u64().unwrap_or(0), SHORTEST_MS);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Event, Request};
    use super::*;
    use crate::agent::{Settings, TurnInfo};
    use serde_json::json;

    /// A turn sent at 1000 ms, fed one frame at a time.
    struct Turn(Protocol, Option<TurnMetrics>);
    impl Turn {
        fn new(kind: Kind) -> Self {
            Self(
                Protocol::new(Request {
                    kind,
                    binary: "unused".into(),
                    cwd: "/project".into(),
                    prompt: "hello".into(),
                    provider_id: Some("main".into()),
                    model: None,
                    settings: Settings {
                        turn_model: Some(TurnInfo {
                            started_at: Some(1000),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                }),
                None,
            )
        }
        fn at(&mut self, at: u64, frame: Value) {
            self.0.timing.at = at;
            for event in self.0.frame(frame, &mut Vec::new()).unwrap() {
                if let Event::Metrics(metrics) = event {
                    self.1 = Some(metrics);
                }
            }
        }
        /// First token wait, timed tokens and their milliseconds.
        fn timed(&self) -> (Option<u64>, u64, u64) {
            let metrics = self.1.unwrap();
            (
                metrics.first_token_ms,
                metrics.timed_output_tokens,
                metrics.timed_output_ms,
            )
        }
    }

    #[test]
    fn claude_times_each_call_from_its_first_block_to_its_last_token() {
        let mut turn = Turn::new(Kind::Claude);
        let stream = |event: Value| json!({"type":"stream_event","event":event});
        let block = |kind: &str| {
            stream(
                json!({"type":"content_block_start","index":0,"content_block":{"type":kind,"id":"t","name":"Bash"}}),
            )
        };
        let end =
            |tokens: u64| stream(json!({"type":"message_delta","usage":{"output_tokens":tokens}}));
        turn.at(2500, stream(json!({"type":"message_start"})));
        turn.at(3000, block("thinking"));
        turn.at(3400, block("tool_use"));
        turn.at(5000, end(300));
        // The tool runs for a minute, and its subagent writes meanwhile.
        let mut child = block("text");
        child["parent_tool_use_id"] = json!("t");
        turn.at(6000, child);
        turn.at(65_000, stream(json!({"type":"message_start"})));
        turn.at(66_000, block("text"));
        turn.at(67_000, end(150));
        // An answer in one piece and a call that broke off have no speed.
        turn.at(70_000, stream(json!({"type":"message_start"})));
        turn.at(70_000, block("text"));
        turn.at(70_100, end(80));
        turn.at(80_000, stream(json!({"type":"message_start"})));
        turn.at(80_100, block("text"));
        turn.at(90_000, stream(json!({"type":"message_start"})));
        turn.at(
            90_000,
            json!({"type":"result","result":"ok","usage":{"output_tokens":530}}),
        );
        assert_eq!(turn.timed(), (Some(2000), 450, 3000));
        assert_eq!(turn.1.unwrap().output_speed(), Some(150.));
    }

    #[test]
    fn codex_times_a_call_until_its_first_tool_starts() {
        let mut turn = Turn::new(Kind::Codex);
        turn.at(1000, json!({"id":3,"result":{"turn":{"id":"now"}}}));
        let item = |method: &str, kind: &str, at: u64| {
            let key = if method == "started" {
                "startedAtMs"
            } else {
                "completedAtMs"
            };
            let mut frame = json!({"method":format!("item/{method}"),
                "params":{"threadId":"main","turnId":"now","item":{"id":format!("{kind}{at}"),"type":kind}}});
            frame["params"][key] = json!(at);
            frame
        };
        let mut total = 0;
        let mut usage = |tokens: u64| {
            total += tokens;
            json!({"method":"thread/tokenUsage/updated","params":{"threadId":"main","turnId":"now","tokenUsage":{
                "last":{"outputTokens":tokens,"totalTokens":tokens},"total":{"totalTokens":total}}}})
        };
        // Frames can be handled later than Codex says they happened.
        turn.at(1500, item("started", "userMessage", 1500));
        turn.at(9000, item("started", "reasoning", 2200));
        turn.at(9000, item("completed", "reasoning", 3000));
        turn.at(9000, item("started", "commandExecution", 4200));
        turn.at(50_000, item("completed", "commandExecution", 50_000));
        turn.at(50_000, usage(100));
        assert_eq!(turn.timed(), (Some(1200), 100, 2000));
        // A patch is still being written when its item starts.
        turn.at(51_000, item("started", "reasoning", 51_000));
        turn.at(53_000, item("started", "fileChange", 53_000));
        turn.at(54_000, usage(3000));
        // Too short to tell.
        turn.at(60_000, item("started", "agentMessage", 60_000));
        turn.at(60_900, item("completed", "agentMessage", 60_900));
        turn.at(60_900, usage(700));
        assert_eq!(turn.timed(), (Some(1200), 100, 2000));
        // Another agent's thread is not this conversation.
        let mut child = item("started", "reasoning", 61_000);
        child["params"]["threadId"] = json!("child");
        turn.at(61_000, child);
        turn.at(70_000, item("started", "agentMessage", 70_000));
        turn.at(71_000, item("completed", "agentMessage", 71_000));
        turn.at(71_000, usage(50));
        assert_eq!(turn.timed(), (Some(1200), 150, 3000));
    }

    #[test]
    fn pi_times_what_it_showed_and_acp_only_the_first_token() {
        let mut turn = Turn::new(Kind::Pi);
        let start = json!({"type":"message_start","message":{"role":"assistant"}});
        let update =
            |kind: &str| json!({"type":"message_update","assistantMessageEvent":{"type":kind}});
        let end = |output: u64, reasoning: u64| json!({"type":"message_end","message":{"role":"assistant","usage":{"output":output,"reasoning":reasoning}}});
        turn.at(1500, start.clone());
        turn.at(1500, update("start"));
        turn.at(4000, update("thinking_start"));
        turn.at(5000, update("toolcall_end"));
        turn.at(5200, end(120, 100));
        assert_eq!(turn.timed(), (Some(3000), 120, 1000));
        // Thinking that was billed but not shown took an unknown time.
        turn.at(20_000, start);
        turn.at(29_000, update("text_start"));
        turn.at(30_000, update("text_end"));
        turn.at(30_000, end(900, 800));
        assert_eq!(turn.timed(), (Some(3000), 120, 1000));

        let mut turn = Turn::new(Kind::Devin);
        turn.0.timing.at = 1700;
        let mut events = Vec::new();
        for update in [
            json!({"sessionUpdate":"plan","entries":[]}),
            json!({"sessionUpdate":"agent_thought_chunk","content":{"text":"Hm"}}),
        ] {
            turn.0.acp_update(&update, &mut events);
            turn.0.timing.at += 100;
        }
        let mut metrics = TurnMetrics::default();
        turn.0.timed(&mut metrics);
        assert_eq!(metrics.first_token_ms, Some(800));
        assert_eq!(metrics.output_speed(), None);
    }
}
