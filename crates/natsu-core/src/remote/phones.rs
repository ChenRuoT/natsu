//! Direct phone access to a host (Natsu Mesh): what the host reports about it,
//! and which hosts have it. A host phones reach directly is no longer relayed
//! by this desktop, so revoking a phone there leaves it no second way in.
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        RwLock,
    },
};

/// The host capability that offers the `mobile.*` requests.
pub const CAPABILITY: &str = "mobile.access";

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct HostAddress {
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Relay {
    pub running: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct HostPhone {
    pub id: String,
    pub name: String,
    pub fingerprint: String,
}

/// An address of the host a phone may reach. Only an address: that a machine
/// is on the tailnet says nothing about whether it runs Natsu.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Candidate {
    pub host: String,
    pub kind: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Tailscale {
    pub state: String,
    pub name: Option<String>,
}

/// A host's `mobile.status` reply.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct PhoneAccess {
    /// Whether the host has the relay program phones connect through.
    pub available: bool,
    pub reason: Option<String>,
    pub enabled: bool,
    pub listen: Option<String>,
    pub addresses: Vec<HostAddress>,
    pub relay: Relay,
    pub fingerprint: Option<String>,
    pub devices: Vec<HostPhone>,
    pub candidates: Vec<Candidate>,
    pub tailscale: Tailscale,
}

impl PhoneAccess {
    pub fn parse(value: Value) -> Result<Self, String> {
        serde_json::from_value(value)
            .map_err(|_| "Host returned an invalid phone access status".into())
    }

    /// The addresses to offer, the one that works away from home first.
    pub fn choices(&self) -> Vec<Candidate> {
        let mut choices = self.candidates.clone();
        choices.sort_by_key(|choice| choice.kind != "tailscale");
        choices
    }

    /// This desktop's phones that are not paired with the host, and so lose
    /// its sessions once the desktop stops relaying them. A phone uses one
    /// certificate for every pairing, so its fingerprint is the same here.
    pub fn affected<'a>(
        &self,
        desktop: &'a [crate::mobile::Device],
    ) -> Vec<&'a crate::mobile::Device> {
        desktop
            .iter()
            .filter(|phone| {
                !self
                    .devices
                    .iter()
                    .any(|paired| paired.fingerprint == phone.fingerprint)
            })
            .collect()
    }
}

/// The last known answer for each host, kept across restarts so that a host
/// that is offline is not relayed again.
pub(super) struct DirectHosts {
    path: PathBuf,
    known: RwLock<Known>,
    clock: AtomicU64,
}
#[derive(Default)]
struct Known {
    direct: BTreeSet<String>,
    /// When each host's answer was current, by the clock.
    at: HashMap<String, u64>,
}

impl DirectHosts {
    pub fn open(path: PathBuf) -> Self {
        let direct = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            known: RwLock::new(Known {
                direct,
                ..Default::default()
            }),
            clock: AtomicU64::new(1),
        }
    }

    pub fn contains(&self, environment_id: &str) -> bool {
        self.known
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .direct
            .contains(environment_id)
    }

    /// The time to give [`Self::observe`], taken before asking.
    pub fn now(&self) -> u64 {
        self.clock.fetch_add(1, Ordering::Relaxed)
    }

    /// Learns from any reply that says whether phones reach the host directly.
    /// One asked for before access changed may come in after; it says nothing.
    pub fn observe(&self, environment_id: &str, method: &str, reply: &Value, asked: u64) {
        let direct = match method {
            // Hosts from before direct access do not say, and do not have it.
            "environment.describe" => reply["mobileAccess"]["enabled"] == true,
            "mobile.status" | "mobile.enable" | "mobile.disable" | "mobile.revoke" => {
                match reply["enabled"].as_bool() {
                    Some(enabled) => enabled,
                    None => return,
                }
            }
            _ => return,
        };
        // A change is current when it is answered, a look when it was asked.
        let at = match method {
            "environment.describe" | "mobile.status" => asked,
            _ => self.now(),
        };
        self.apply(environment_id, direct, at);
    }

    pub fn set(&self, environment_id: &str, direct: bool) {
        self.apply(environment_id, direct, self.now());
    }

    fn apply(&self, environment_id: &str, direct: bool, at: u64) {
        // Held while saving, so two replies cannot save out of order.
        let mut known = self
            .known
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let last = known.at.entry(environment_id.to_owned()).or_default();
        if at < *last {
            return;
        }
        *last = at;
        let changed = if direct {
            known.direct.insert(environment_id.to_owned())
        } else {
            known.direct.remove(environment_id)
        };
        if changed {
            if let Err(error) = self.save(&known.direct) {
                eprintln!("Could not save which hosts phones reach directly: {error}");
            }
        }
    }

    fn save(&self, environments: &BTreeSet<String>) -> Result<(), String> {
        let parent = self.path.parent().ok_or("Missing connection directory")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let temporary = parent.join(format!("remote-direct-{}.tmp", uuid::Uuid::new_v4()));
        let bytes = serde_json::to_vec(environments).map_err(|e| e.to_string())?;
        std::fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
        std::fs::rename(&temporary, &self.path).map_err(|e| {
            let _ = std::fs::remove_file(&temporary);
            e.to_string()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_direct_host_stays_direct_across_restarts_until_it_says_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote-direct-access.json");
        let hosts = DirectHosts::open(path.clone());
        assert!(!hosts.contains("env"));
        let on = json!({"mobileAccess":{"enabled":true}});
        hosts.observe("env", "environment.describe", &on, hosts.now());
        hosts.observe(
            "other",
            "mobile.status",
            &json!({"enabled":false}),
            hosts.now(),
        );
        // Replies that do not speak of it change nothing.
        for (method, reply) in [
            ("sessions.list", json!([])),
            ("mobile.invite", json!({"url":"natsu://pair"})),
            ("mobile.status", json!({})),
        ] {
            hosts.observe("env", method, &reply, hosts.now());
        }
        let reopened = DirectHosts::open(path);
        assert!(reopened.contains("env") && !reopened.contains("other"));
        let off = json!({"enabled":false});
        reopened.observe("env", "mobile.disable", &off, reopened.now());
        assert!(!reopened.contains("env"));
        // A look from before access was turned on, answered after.
        let asked = reopened.now();
        let enabled = json!({"enabled":true});
        reopened.observe("env", "mobile.enable", &enabled, asked);
        reopened.observe("env", "mobile.status", &off, asked);
        assert!(reopened.contains("env"));
        let older = json!({"capabilities":[]});
        reopened.observe("env", "environment.describe", &older, reopened.now());
        assert!(
            !reopened.contains("env"),
            "an older host has no direct access"
        );
    }

    #[test]
    fn status_tolerates_missing_fields_and_finds_the_phones_that_would_lose_access() {
        let access = PhoneAccess::parse(json!({
            "available": true, "enabled": false, "listen": null, "futureField": 1,
            "devices": [{"id":"1","name":"Pixel","fingerprint":"aa","createdAt":1}],
            "candidates": [
                {"host":"192.168.1.4","kind":"lan"},
                {"host":"100.64.0.2","kind":"tailscale","name":"server.tail.ts.net"}
            ],
            "tailscale": {"state":"running"}
        }))
        .unwrap();
        assert_eq!(access.choices()[0].host, "100.64.0.2");
        let phone = |fingerprint: &str| crate::mobile::Device {
            id: fingerprint.into(),
            name: fingerprint.into(),
            fingerprint: fingerprint.into(),
            push: None,
        };
        let phones = [phone("aa"), phone("bb")];
        let affected = access.affected(&phones);
        assert_eq!(affected.len(), 1);
        assert_eq!(affected[0].fingerprint, "bb");
        assert!(PhoneAccess::parse(json!({"devices":"no"})).is_err());
    }
}
