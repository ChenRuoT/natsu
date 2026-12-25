//! Notifications for paired phones, sent through Expo's push service so they
//! arrive while the app is closed. The desktop sends them itself; there is no
//! server of ours in between.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Read;

const ENDPOINT: &str = "https://exp.host/--/api/v2/push/send";
/// Expo takes at most this many messages per request.
const MAX_BATCH: usize = 100;
const MAX_RESPONSE_BYTES: u64 = 1 << 20;
/// The phone's Android channel for session alerts.
const CHANNEL: &str = "sessions";

/// What a push says happened. It crosses Expo's and the phone maker's servers
/// and shows on a lock screen, so on its own it names no project, session,
/// path or command. The host's `mobile-push.ts` words them the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Question,
    Approval,
    Finished,
    Failed,
    Mono,
}
impl Kind {
    fn text(self, locale: Locale) -> &'static str {
        match (locale, self) {
            (Locale::En, Self::Question) => "An agent has a question for you",
            (Locale::En, Self::Approval) => "An agent needs your approval",
            (Locale::En, Self::Finished) => "An agent finished",
            (Locale::En, Self::Failed) => "An agent stopped with an error",
            (Locale::En, Self::Mono) => "A Mono sent you a message",
            (Locale::ZhCn, Self::Question) => "有 Agent 向你提问",
            (Locale::ZhCn, Self::Approval) => "有 Agent 需要你批准",
            (Locale::ZhCn, Self::Finished) => "有 Agent 已完成",
            (Locale::ZhCn, Self::Failed) => "有 Agent 因错误停止",
            (Locale::ZhCn, Self::Mono) => "有 Mono 给你发了消息",
        }
    }
}

/// The language a phone's app is in, which its notifications follow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Locale {
    /// Also for a language there is no text in, and an app that names none.
    #[default]
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh-CN")]
    ZhCn,
}

/// A phone to notify.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipient {
    pub token: String,
    pub locale: Locale,
}

/// What the desktop's own notification says, for a user who chose to have it
/// on the phone too.
#[derive(Clone, Debug, PartialEq)]
pub struct Details {
    pub title: String,
    /// Under the title on iOS, as the project a session is in.
    pub subtitle: Option<String>,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub kind: Kind,
    pub details: Option<Details>,
    /// Which conversation it is about. The phone asks this desktop, over their
    /// own link, where that is: a project's ID is its path.
    pub reference: String,
    /// This desktop's fingerprint, for a phone paired with several computers.
    pub node: Option<String>,
}

/// Sends `notice` to each phone. Returns the tokens Expo says no longer reach
/// one, to forget.
pub fn send(recipients: &[Recipient], notice: &Notice) -> Result<Vec<String>, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(15))
        .build();
    let mut gone = Vec::new();
    for batch in recipients.chunks(MAX_BATCH) {
        let messages: Vec<Value> = batch.iter().map(|to| message(to, notice)).collect();
        let response = agent
            .post(ENDPOINT)
            .set("Accept", "application/json")
            .set("Content-Type", "application/json")
            .send_string(&Value::from(messages).to_string());
        let response = match response {
            Ok(response) | Err(ureq::Error::Status(_, response)) => response,
            Err(error) => return Err(format!("Could not reach Expo push: {error}")),
        };
        let status = response.status();
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(MAX_RESPONSE_BYTES)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        let value: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        if status != 200 {
            return Err(format!("Expo push returned HTTP {status}: {value}"));
        }
        gone.extend(unregistered(batch, &value));
    }
    Ok(gone)
}

fn message(to: &Recipient, notice: &Notice) -> Value {
    let mut message = json!({
        "to": to.token,
        "title": "Natsu",
        "body": notice.kind.text(to.locale),
        "data": {"ref": notice.reference},
        "sound": "default",
        "priority": "high",
        "channelId": CHANNEL,
    });
    if let Some(node) = &notice.node {
        message["data"]["node"] = json!(node);
    }
    if let Some(details) = &notice.details {
        message["title"] = json!(details.title);
        if !details.body.is_empty() {
            message["body"] = json!(details.body);
        }
        if let Some(subtitle) = &details.subtitle {
            message["subtitle"] = json!(subtitle);
        }
    }
    message
}

/// Expo answers each message in order with a ticket; `DeviceNotRegistered`
/// means the app is gone from that phone.
fn unregistered(recipients: &[Recipient], response: &Value) -> Vec<String> {
    let Some(tickets) = response["data"].as_array() else {
        return Vec::new();
    };
    recipients
        .iter()
        .zip(tickets)
        .filter(|(_, ticket)| ticket["details"]["error"] == "DeviceNotRegistered")
        .map(|(to, _)| to.token.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_name_nothing_unless_details_are_on() {
        let phone = |token: &str, locale| Recipient {
            token: token.into(),
            locale,
        };
        let mut notice = Notice {
            kind: Kind::Finished,
            details: None,
            reference: "s".into(),
            node: Some("desktop".into()),
        };
        // The whole of it, so that anything added has to be weighed here.
        assert_eq!(
            message(&phone("ExponentPushToken[a]", Locale::En), &notice),
            json!({
                "to": "ExponentPushToken[a]", "title": "Natsu", "body": "An agent finished",
                "data": {"ref": "s", "node": "desktop"},
                "sound": "default", "priority": "high", "channelId": "sessions",
            })
        );
        let chinese = phone("ExponentPushToken[b]", Locale::ZhCn);
        assert_eq!(message(&chinese, &notice)["body"], "有 Agent 已完成");
        notice.details = Some(Details {
            title: "Fix the build".into(),
            subtitle: Some("natsu".into()),
            body: "All green".into(),
        });
        let detailed = message(&chinese, &notice);
        assert_eq!(detailed["title"], "Fix the build");
        assert_eq!(detailed["subtitle"], "natsu");
        assert_eq!(detailed["body"], "All green");
        assert_eq!(detailed["data"], json!({"ref": "s", "node": "desktop"}));
        // A turn that ended without a word.
        notice.details.as_mut().unwrap().body.clear();
        assert_eq!(message(&chinese, &notice)["body"], "有 Agent 已完成");
    }

    #[test]
    fn unregistered_phones_are_found_in_order() {
        let phones = ["ExponentPushToken[a]", "ExponentPushToken[b]"].map(|token| Recipient {
            token: token.into(),
            locale: Locale::En,
        });
        let response = json!({"data":[
            {"status":"ok","id":"1"},
            {"status":"error","details":{"error":"DeviceNotRegistered"}},
        ]});
        assert_eq!(unregistered(&phones, &response), ["ExponentPushToken[b]"]);
    }
}
