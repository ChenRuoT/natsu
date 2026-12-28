//! The React Mono habit schedule, claiming and run-history policy.
use super::files;
use chrono::{DateTime, Datelike, Duration, Local, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
pub const MAX: usize = 20;
pub const GRACE_MS: u64 = 2 * 60 * 60 * 1000;
pub const TIMEOUT_MS: u64 = 60 * 60 * 1000;
pub const APPROVAL_WAIT_MS: u64 = 12 * 60 * 60 * 1000;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    #[serde(alias = "kind")]
    pub schedule_kind: String,
    #[serde(default)]
    pub minute: u32,
    #[serde(default = "nine")]
    pub time: String,
    #[serde(default = "monday")]
    pub day_of_week: u32,
}
fn nine() -> String {
    "09:00".into()
}
fn monday() -> u32 {
    1
}
impl Default for Schedule {
    fn default() -> Self {
        Self {
            schedule_kind: "daily".into(),
            minute: 0,
            time: nine(),
            day_of_week: 1,
        }
    }
}
impl Schedule {
    pub fn validate(&self) -> Result<(), String> {
        let (h, m) = self.time.split_once(':').ok_or("Time must be HH:MM")?;
        if !["hourly", "daily", "weekdays", "weekly"].contains(&self.schedule_kind.as_str())
            || h.len() != 2
            || m.len() != 2
            || h.parse::<u32>().ok().is_none_or(|h| h > 23)
            || m.parse::<u32>().ok().is_none_or(|m| m > 59)
            || self.minute > 59
            || self.day_of_week > 6
        {
            return Err("Choose hourly, daily, weekdays or weekly, a valid 24-hour time, minute 0–59 and weekday 0–6".into());
        }
        Ok(())
    }
    pub fn label(&self) -> String {
        match self.schedule_kind.as_str() {
            "hourly" => format!("Hourly at :{:02}", self.minute),
            "weekdays" => format!("Weekdays at {}", self.time),
            "weekly" => format!(
                "{} at {}",
                [
                    "Sunday",
                    "Monday",
                    "Tuesday",
                    "Wednesday",
                    "Thursday",
                    "Friday",
                    "Saturday"
                ][self.day_of_week.min(6) as usize],
                self.time
            ),
            _ => format!("Daily at {}", self.time),
        }
    }
    pub fn next(&self, after: u64) -> Result<u64, String> {
        self.validate()?;
        let start = DateTime::from_timestamp_millis(after as i64)
            .ok_or("Invalid schedule date")?
            .with_timezone(&Local);
        let hour = self.time[..2].parse::<u32>().unwrap();
        let minute = self.time[3..].parse::<u32>().unwrap();
        // Iterate real minutes across DST transitions. Wall-clock predicates
        // avoid invalid or duplicated local-time arithmetic.
        let mut at =
            start.with_second(0).unwrap().with_nanosecond(0).unwrap() + Duration::minutes(1);
        for _ in 0..8 * 24 * 60 {
            let day = at.weekday().num_days_from_sunday();
            let matches = if self.schedule_kind == "hourly" {
                at.minute() == self.minute
            } else {
                at.hour() == hour
                    && at.minute() == minute
                    && match self.schedule_kind.as_str() {
                        "weekdays" => (1..=5).contains(&day),
                        "weekly" => day == self.day_of_week,
                        _ => true,
                    }
            };
            if matches {
                return Ok(at.timestamp_millis().max(0) as u64);
            }
            at += Duration::minutes(1);
        }
        Err("No next habit run found".into())
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Habit {
    pub id: String,
    pub name: String,
    pub instructions: String,
    pub schedule: Schedule,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub next_run_at: u64,
    pub last_run_at: Option<u64>,
    pub last_outcome: Option<String>,
    pub last_error: Option<String>,
    #[serde(default)]
    pub runs: Vec<Run>,
    #[serde(default)]
    pub run_requested: bool,
    #[serde(default)]
    pub running_since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_card: Option<String>,
}
fn yes() -> bool {
    true
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub at: u64,
    #[serde(default)]
    pub duration_ms: u64,
    pub outcome: String,
    pub report: Option<String>,
    /// The report outlives the hidden session that produced it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operation_dirs: Vec<String>,
    pub error: Option<String>,
}
impl Habit {
    pub fn new(
        name: String,
        instructions: String,
        schedule: Schedule,
        now: u64,
    ) -> Result<Self, String> {
        if name.trim().is_empty()
            || name.chars().count() > 120
            || instructions.trim().is_empty()
            || instructions.len() > 32000
        {
            return Err("A habit needs a name and instructions".into());
        }
        let next_run_at = schedule.next(now)?;
        Ok(Self {
            id: super::new_id(),
            name: name.trim().into(),
            instructions: instructions.trim().into(),
            schedule,
            enabled: true,
            created_at: now,
            next_run_at,
            last_run_at: None,
            last_outcome: None,
            last_error: None,
            runs: Vec::new(),
            run_requested: false,
            running_since: None,
            from_card: None,
        })
    }
    pub fn due(&self, now: u64) -> bool {
        self.running_since.is_none()
            && (self.run_requested
                || self.enabled && self.next_run_at <= now && now - self.next_run_at <= GRACE_MS)
    }
    pub fn finish(&mut self, run: Run) -> Result<(), String> {
        self.last_run_at = Some(run.at);
        self.last_outcome = Some(run.outcome.clone());
        self.last_error = run.error.clone();
        self.running_since = None;
        self.runs.insert(0, run);
        self.runs.truncate(20);
        Ok(())
    }
}
pub fn load(root: &Path, id: &str) -> Result<Vec<Habit>, String> {
    let file = files::read(root, id, None, "habits.json")?;
    parse(file.text.as_deref())
}
fn parse(text: Option<&str>) -> Result<Vec<Habit>, String> {
    Ok(read_rows(text)?
        .iter()
        .filter_map(decode)
        .take(MAX)
        .collect())
}

fn read_rows(text: Option<&str>) -> Result<Vec<Value>, String> {
    let Some(text) = text.filter(|t| !t.trim().is_empty()) else {
        return Ok(Vec::new());
    };
    serde_json::from_str(text).map_err(|e| format!("Cannot read habits: {e}"))
}

fn known_run(value: &Value) -> Option<Run> {
    let run: Run = serde_json::from_value(value.clone()).ok()?;
    matches!(
        run.outcome.as_str(),
        "posted" | "quiet" | "failed" | "interrupted"
    )
    .then_some(run)
}

fn decode(row: &Value) -> Option<Habit> {
    let mut value = row.clone();
    // A bad history item must not hide an otherwise usable habit.
    if let Some(items) = value.get_mut("runs") {
        let runs: Vec<_> = items
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(known_run)
            .take(20)
            .collect();
        *items = serde_json::to_value(runs).ok()?;
    }
    let h: Habit = serde_json::from_value(value).ok()?;
    (!h.id.trim().is_empty()
        && !h.name.trim().is_empty()
        && !h.instructions.trim().is_empty()
        && h.schedule.validate().is_ok())
    .then_some(h)
}

// Keep the original objects for retained runs, including their extension fields.
// Only recognized runs count against the history limit.
fn merge_runs(raw: &Value, runs: &[Run]) -> Result<Value, String> {
    let mut original: Vec<_> = raw
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| (known_run(v), v))
        .collect();
    let mut merged = Vec::new();
    for run in runs {
        if let Some(pos) = original.iter().position(|(r, _)| r.as_ref() == Some(run)) {
            merged.push(original.remove(pos).1.clone());
        } else {
            merged.push(serde_json::to_value(run).map_err(|e| e.to_string())?);
        }
    }
    merged.extend(
        original
            .into_iter()
            .filter(|(r, _)| r.is_none())
            .map(|(_, v)| v.clone()),
    );
    Ok(Value::Array(merged))
}

fn patch_habit(raw: &mut Value, before: &Habit, after: &Habit) -> Result<(), String> {
    let old = serde_json::to_value(before).map_err(|e| e.to_string())?;
    let new = serde_json::to_value(after).map_err(|e| e.to_string())?;
    for (key, value) in new.as_object().ok_or("Expected habit object")? {
        if old.get(key) == Some(value) {
            continue;
        }
        match key.as_str() {
            "schedule" => {
                let schedule = raw["schedule"].as_object_mut().ok_or("Expected schedule")?;
                schedule.remove("kind");
                schedule.extend(value.as_object().ok_or("Expected schedule")?.clone());
            }
            "runs" => {
                if raw.get(key).is_some_and(|v| !v.is_array() && !v.is_null()) {
                    return Err("Cannot replace unrecognized habit history".into());
                }
                raw[key] = merge_runs(&raw[key], &after.runs)?;
            }
            _ => raw[key] = value.clone(),
        }
    }
    if before.from_card.is_some() && after.from_card.is_none() {
        raw.as_object_mut()
            .ok_or("Expected habit object")?
            .remove("fromCard");
    }
    Ok(())
}

pub fn update<T>(
    root: &Path,
    id: &str,
    change: impl Fn(&mut Vec<Habit>) -> Result<T, String>,
) -> Result<T, String> {
    for _ in 0..5 {
        let file = files::read(root, id, None, "habits.json")?;
        let mut rows = read_rows(file.text.as_deref())?;
        let visible: Vec<_> = rows
            .iter()
            .enumerate()
            .filter_map(|(i, v)| decode(v).map(|h| (i, h)))
            .take(MAX)
            .collect();
        let mut habits: Vec<_> = visible.iter().map(|(_, h)| h.clone()).collect();
        let result = change(&mut habits)?;
        if habits.len() > MAX {
            return Err("At most 20 habits per Mono".into());
        }
        if habits.iter().eq(visible.iter().map(|(_, h)| h)) {
            return Ok(result);
        }
        // Only mutate rows exposed to the callback. Reverse traversal keeps
        // source indices stable when a habit is deleted.
        let mut ids = std::collections::HashSet::new();
        if visible.iter().any(|(_, h)| !ids.insert(&h.id)) {
            return Err("Cannot edit habits with duplicate IDs".into());
        }
        for (index, before) in visible.iter().rev() {
            if let Some(pos) = habits.iter().position(|h| h.id == before.id) {
                let after = habits.remove(pos);
                if &after != before {
                    patch_habit(&mut rows[*index], before, &after)?;
                }
            } else {
                rows.remove(*index);
            }
        }
        for added in habits {
            rows.push(serde_json::to_value(added).map_err(|e| e.to_string())?);
        }
        let text = serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())? + "\n";
        match files::save(root, id, None, "habits.json", &text, Some(&file.hash)) {
            Ok(_) => return Ok(result),
            Err(e) if e == files::CONFLICT => continue,
            Err(e) => return Err(e),
        }
    }
    Err("Habits kept changing; try again".into())
}
pub fn report(text: &str) -> Option<String> {
    let t = text.trim();
    let simple = t
        .chars()
        .filter(|c| !c.is_whitespace() && !"`*.".contains(*c))
        .collect::<String>();
    if simple == "NOTHING_TO_REPORT" {
        return None;
    }
    let text = t.trim_end_matches("NOTHING_TO_REPORT").trim();
    (!text.is_empty()).then(|| text.chars().take(4000).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_ticks_neither_create_nor_replace_empty_habits() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("qa").join("habits.json");
        let tick = || update(root.path(), "qa", |rows| Ok(rows.len())).unwrap();
        assert_eq!(tick(), 0);
        assert!(!path.exists());

        files::save(root.path(), "qa", None, "habits.json", "[]\n", None).unwrap();
        // Backdate the file so even a byte-identical replacement is detectable.
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
        let modified = || path.metadata().unwrap().modified().unwrap();
        let before = modified();
        assert_eq!(tick(), 0);
        assert_eq!(modified(), before);
        assert_eq!(std::fs::read(&path).unwrap(), b"[]\n");
    }

    #[test]
    fn idle_and_edited_habits_keep_unrecognized_data() {
        let root = std::env::temp_dir().join(format!("habit-{}", crate::mono::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let raw = r#"[{"id":"a","name":"A","instructions":"Read","enabled":false,
          "extra":{"flag":true},"schedule":{"kind":"daily","zone":"local"},
          "runs":[{"at":1,"outcome":"quiet","extra":3},{"outcome":"future"}]},
          {"id":"b","schedule":{"kind":"monthly"}},null]"#;
        let save = |text| files::save(&root, "qa", None, "habits.json", text, None).unwrap();
        let read = || {
            files::read(&root, "qa", None, "habits.json")
                .unwrap()
                .text
                .unwrap()
        };
        save(raw);
        update(&root, "qa", |rows| {
            assert_eq!(rows.len(), 1);
            Ok(())
        })
        .unwrap();
        assert_eq!(read(), raw);
        update(&root, "qa", |rows| {
            rows[0].enabled = true;
            rows[0].schedule.minute = 12;
            rows[0].finish(Run {
                at: 2,
                duration_ms: 10,
                outcome: "posted".into(),
                report: None,
                execution_cwd: Some("/a".into()),
                operation_dirs: vec!["/b".into()],
                error: None,
            })
        })
        .unwrap();
        let original: serde_json::Value = serde_json::from_str(raw).unwrap();
        let after: serde_json::Value = serde_json::from_str(&read()).unwrap();
        assert_eq!(after[0]["runs"][0]["executionCwd"], "/a");
        assert_eq!(after[0]["runs"][0]["operationDirs"][0], "/b");
        assert_eq!(after[0]["extra"], original[0]["extra"]);
        assert_eq!(after[0]["schedule"]["zone"], "local");
        assert_eq!(after[0]["runs"][1], original[0]["runs"][0]);
        assert_eq!(after[0]["runs"][2], original[0]["runs"][1]);
        assert_eq!(after[1], original[1]);
        let edited = load(&root, "qa").unwrap();
        assert!(edited[0].enabled);
        assert_eq!(edited[0].schedule.minute, 12);
        assert_eq!(edited[0].runs.len(), 2);
        update(&root, "qa", |rows| {
            rows.clear();
            Ok(())
        })
        .unwrap();
        let deleted: Vec<serde_json::Value> = serde_json::from_str(&read()).unwrap();
        assert_eq!(deleted, vec![original[1].clone(), serde_json::Value::Null]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn habit_conflict_reapplies_the_edit_to_fresh_rows() {
        let root = std::env::temp_dir().join(format!("habit-{}", crate::mono::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let raw = r#"[{"id":"a","name":"A","instructions":"Read","schedule":{"kind":"daily"}},{"future":1}]"#;
        files::save(&root, "qa", None, "habits.json", raw, None).unwrap();
        let calls = std::cell::Cell::new(0);
        update(&root, "qa", |rows| {
            calls.set(calls.get() + 1);
            if calls.get() == 1 {
                files::save(
                    &root,
                    "qa",
                    None,
                    "habits.json",
                    &raw.replace(":1}", ":2}"),
                    None,
                )?;
            }
            rows[0].enabled = false;
            Ok(())
        })
        .unwrap();
        assert_eq!(calls.get(), 2);
        let text = files::read(&root, "qa", None, "habits.json")
            .unwrap()
            .text
            .unwrap();
        let rows = read_rows(Some(&text)).unwrap();
        assert_eq!(rows[1]["future"], 2);
        assert_eq!(rows[0]["enabled"], false);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn desktop_habit_optional_timestamps_and_partial_history_remain_editable() {
        let text = r#"[{"id":"desktop","name":"Digest","instructions":"Check the news",
            "schedule":{"scheduleKind":"daily"},"fromCard":"suggestion-1",
            "runs":[{"at":100,"outcome":"posted","report":"**News**"},
                    {"at":"bad","outcome":"failed"},
                    {"at":80,"outcome":"quiet"}]}]"#;
        let habits = parse(Some(text)).unwrap();
        assert_eq!(habits.len(), 1);
        let h = &habits[0];
        assert_eq!(h.created_at, 0);
        assert_eq!(h.next_run_at, 0);
        assert_eq!(h.runs.len(), 2);
        assert_eq!(h.runs[0].duration_ms, 0);
        assert_eq!(h.runs[0].report.as_deref(), Some("**News**"));
        assert_eq!(h.from_card.as_deref(), Some("suggestion-1"));
        let serialized = serde_json::to_string(&habits).unwrap();
        assert_eq!(parse(Some(&serialized)).unwrap()[0].from_card, h.from_card);
    }

    #[test]
    fn malformed_history_does_not_hide_an_otherwise_valid_habit() {
        let text = r#"[{"id":"desktop","name":"Digest","instructions":"Check updates",
            "schedule":{"scheduleKind":"hourly","minute":15},"runs":null}]"#;
        let habits = parse(Some(text)).unwrap();
        assert_eq!(habits.len(), 1);
        assert!(habits[0].runs.is_empty());
    }
}
