//! Per-turn token usage for Antigravity sessions saved before Natsu read the
//! `usage` that `session/prompt` returns, ported from the desktop's
//! `antigravity_turns.rs` and `backfillAntigravityTurnMetrics`.
//!
//! `agy` keeps one SQLite file per conversation under
//! `~/.gemini/antigravity-cli/conversations/<conversation id>.db`. Its
//! `gen_metadata` table holds one protobuf message per model generation, and
//! the generation's usage sits at `1.4`: field 2 is input tokens, 3 output
//! tokens (thinking included), 5 cache-read tokens. The schema is not
//! published, so every read here is defensive and a conversation that does
//! not look as expected yields no turns.
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::SystemTime,
};

const STEP_USER_INPUT: i64 = 14;
const STEP_MODEL_RESPONSE: i64 = 15;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct TurnUsage {
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Generation {
    input: u64,
    output: u64,
    cache_read: u64,
}

/// Fill `turnMetrics` on user blocks that lack it from agy's own record of
/// the conversation, in memory. The next save of the session's turns writes
/// them to the database. Returns whether any block changed.
pub(super) fn backfill(blocks: &mut [Value], provider_session_id: &str) -> bool {
    if !blocks
        .iter()
        .any(|block| block["role"] == "user" && !block["turnMetrics"].is_object())
    {
        return false;
    }
    let turns = turn_usage_for(provider_session_id);
    apply(blocks, &turns)
}

/// The Nth user block is the Nth turn. If the two counts differ the pairing is
/// not trusted and nothing changes. Metrics already on a block are kept.
fn apply(blocks: &mut [Value], turns: &[TurnUsage]) -> bool {
    let users = blocks
        .iter()
        .filter(|block| block["role"] == "user")
        .count();
    if users == 0 || users != turns.len() {
        return false;
    }
    let mut changed = false;
    for (block, usage) in blocks
        .iter_mut()
        .filter(|block| block["role"] == "user")
        .zip(turns)
    {
        if block["turnMetrics"].is_object()
            || (usage.input_tokens == 0 && usage.output_tokens == 0 && usage.cache_read_tokens == 0)
        {
            continue;
        }
        let cacheable = usage.input_tokens + usage.cache_read_tokens;
        block["turnMetrics"] = json!({
            "inputTokens": usage.input_tokens,
            "outputTokens": usage.output_tokens,
            "cacheReadTokens": usage.cache_read_tokens,
            "cacheHitPercent": (cacheable > 0)
                .then_some(usage.cache_read_tokens as f64 / cacheable as f64 * 100.),
        });
        changed = true;
    }
    changed
}

/// One entry per user turn, oldest first; empty when the file is missing or
/// unreadable. Cached by the file's size and modification time, because the
/// session's settings are read far more often than agy writes the file.
fn turn_usage_for(provider_session_id: &str) -> Vec<TurnUsage> {
    if provider_session_id.is_empty()
        || !provider_session_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Vec::new();
    }
    let Some(home) = crate::accounts::home() else {
        return Vec::new();
    };
    let path = home
        .join(".gemini")
        .join("antigravity-cli")
        .join("conversations")
        .join(format!("{provider_session_id}.db"));
    let Some(stamp) = std::fs::metadata(&path)
        .ok()
        .filter(|meta| meta.is_file())
        .map(|meta| {
            (
                meta.len(),
                meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            )
        })
    else {
        return Vec::new();
    };
    type Cache = HashMap<String, ((u64, SystemTime), Vec<TurnUsage>)>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some((saved, turns)) = cache
        .lock()
        .ok()
        .and_then(|cache| cache.get(provider_session_id).cloned())
    {
        if saved == stamp {
            return turns;
        }
    }
    let turns = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()
    .and_then(|connection| turn_usage(&connection).ok())
    .unwrap_or_default();
    if let Ok(mut cache) = cache.lock() {
        if cache.len() > 256 {
            cache.clear();
        }
        cache.insert(provider_session_id.to_owned(), (stamp, turns.clone()));
    }
    turns
}

fn turn_usage(connection: &Connection) -> rusqlite::Result<Vec<TurnUsage>> {
    let steps: Vec<i64> = connection
        .prepare("SELECT step_type FROM steps ORDER BY idx")?
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<Result<_, _>>()?;
    // An empty generation carries no usage and can sit anywhere in the
    // sequence, so only generations that report usage take part in matching.
    let generations: Vec<Generation> = connection
        .prepare("SELECT data FROM gen_metadata ORDER BY idx")?
        .query_map([], |row| row.get::<_, Vec<u8>>(0))?
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .filter_map(|data| generation_usage(data))
        .collect();
    Ok(group_by_turn(&steps, &generations))
}

/// Every model-response step consumes the next generation. When the counts
/// disagree the pairing cannot be trusted, so nothing is attributed.
fn group_by_turn(steps: &[i64], generations: &[Generation]) -> Vec<TurnUsage> {
    let responses = steps
        .iter()
        .filter(|step| **step == STEP_MODEL_RESPONSE)
        .count();
    if responses != generations.len() {
        return Vec::new();
    }
    let mut turns: Vec<TurnUsage> = Vec::new();
    let mut next = 0;
    for step in steps {
        if *step == STEP_USER_INPUT {
            turns.push(TurnUsage::default());
        } else if *step == STEP_MODEL_RESPONSE {
            if let Some(turn) = turns.last_mut() {
                let generation = generations[next];
                turn.input_tokens += generation.input;
                turn.output_tokens += generation.output;
                turn.cache_read_tokens += generation.cache_read;
            }
            next += 1;
        }
    }
    turns
}

fn generation_usage(data: &[u8]) -> Option<Generation> {
    let usage = message_field(message_field(data, 1)?, 4)?;
    let input = varint_field(usage, 2);
    let output = varint_field(usage, 3);
    let cache_read = varint_field(usage, 5);
    if input.is_none() && output.is_none() && cache_read.is_none() {
        return None;
    }
    Some(Generation {
        input: input.unwrap_or(0),
        output: output.unwrap_or(0),
        cache_read: cache_read.unwrap_or(0),
    })
}

enum Field<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

fn read_varint(buffer: &[u8], position: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    let mut shift = 0;
    loop {
        let byte = *buffer.get(*position)?;
        *position += 1;
        value |= u64::from(byte & 0x7f).checked_shl(shift)?;
        if byte & 0x80 == 0 {
            return Some(value);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
}

/// The last occurrence of `wanted`, as protobuf readers resolve repeats. A
/// malformed message ends the scan with whatever was read before it.
fn field(buffer: &[u8], wanted: u64) -> Option<Field<'_>> {
    let mut position = 0;
    let mut found = None;
    while position < buffer.len() {
        let Some(key) = read_varint(buffer, &mut position) else {
            break;
        };
        let (number, wire) = (key >> 3, key & 7);
        let value = match wire {
            0 => read_varint(buffer, &mut position).map(Field::Varint),
            1 => skip(buffer, &mut position, 8),
            2 => {
                let Some(end) = read_varint(buffer, &mut position)
                    .and_then(|length| usize::try_from(length).ok())
                    .and_then(|length| position.checked_add(length))
                else {
                    break;
                };
                let bytes = buffer.get(position..end);
                position = end;
                bytes.map(Field::Bytes)
            }
            5 => skip(buffer, &mut position, 4),
            _ => None,
        };
        match value {
            Some(value) if number == wanted => found = Some(value),
            Some(_) => {}
            None if wire == 1 || wire == 5 => {}
            None => break,
        }
    }
    found
}

fn skip<'a>(buffer: &[u8], position: &mut usize, count: usize) -> Option<Field<'a>> {
    *position = position.saturating_add(count).min(buffer.len());
    None
}

fn message_field(buffer: &[u8], number: u64) -> Option<&[u8]> {
    match field(buffer, number)? {
        Field::Bytes(bytes) => Some(bytes),
        Field::Varint(_) => None,
    }
}

fn varint_field(buffer: &[u8], number: u64) -> Option<u64> {
    match field(buffer, number)? {
        Field::Varint(value) => Some(value),
        Field::Bytes(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut value: u64) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let byte = (value & 0x7f) as u8;
            value >>= 7;
            if value == 0 {
                out.push(byte);
                return out;
            }
            out.push(byte | 0x80);
        }
    }
    fn number_field(number: u64, value: u64) -> Vec<u8> {
        [varint(number << 3), varint(value)].concat()
    }
    fn message(number: u64, body: &[u8]) -> Vec<u8> {
        [
            varint(number << 3 | 2),
            varint(body.len() as u64),
            body.to_vec(),
        ]
        .concat()
    }
    /// A generation shaped like `gen_metadata`: other fields around `1.4`.
    fn generation(input: u64, output: u64, cache_read: Option<u64>) -> Vec<u8> {
        let mut usage = [
            number_field(1, 1532),
            number_field(2, input),
            number_field(3, output),
        ]
        .concat();
        if let Some(cache_read) = cache_read {
            usage.extend(number_field(5, cache_read));
        }
        usage.extend(number_field(9, 7));
        let inner = [
            number_field(1, 1),
            message(4, &usage),
            message(17, b"ignored"),
        ]
        .concat();
        [message(1, &inner), message(3, b"request config")].concat()
    }
    fn store(steps: &[i64], generations: &[Vec<u8>]) -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "CREATE TABLE steps (idx INTEGER, step_type INTEGER);
                 CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);",
            )
            .unwrap();
        for (idx, step) in steps.iter().enumerate() {
            connection
                .execute("INSERT INTO steps VALUES (?1, ?2)", (idx as i64, step))
                .unwrap();
        }
        for (idx, data) in generations.iter().enumerate() {
            connection
                .execute(
                    "INSERT INTO gen_metadata VALUES (?1, ?2)",
                    (idx as i64, data),
                )
                .unwrap();
        }
        connection
    }
    fn turn(input: u64, output: u64, cache_read: u64) -> TurnUsage {
        TurnUsage {
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: cache_read,
        }
    }

    #[test]
    fn reads_usage_from_a_generation() {
        assert_eq!(
            generation_usage(&generation(2311, 61, Some(7454))),
            Some(Generation {
                input: 2311,
                output: 61,
                cache_read: 7454
            })
        );
        assert_eq!(
            generation_usage(&generation(9497, 25, None))
                .unwrap()
                .cache_read,
            0
        );
        assert_eq!(generation_usage(&message(3, b"only config")), None);
        assert_eq!(generation_usage(&[0xff, 0xff, 0xff]), None);
        assert_eq!(generation_usage(&[]), None);
    }

    #[test]
    fn sums_each_turns_generations_and_skips_empty_ones() {
        let steps = [14, 15, 132, 15, 14, 15];
        let generations = [
            generation(9511, 231, None),
            message(3, b"no usage"),
            generation(2311, 61, Some(7454)),
            generation(2194, 75, Some(7716)),
        ];
        assert_eq!(
            turn_usage(&store(&steps, &generations)).unwrap(),
            vec![turn(11822, 292, 7454), turn(2194, 75, 7716)]
        );
        // Mismatched counts attribute nothing.
        assert!(turn_usage(&store(&[14, 15, 15], &[generation(1, 1, None)]))
            .unwrap()
            .is_empty());
        assert!(turn_usage(&store(&[], &[])).unwrap().is_empty());
        assert!(turn_usage_for("../x").is_empty());
    }

    #[test]
    fn backfill_fills_only_missing_metrics_when_turns_match_user_blocks() {
        let blocks = || {
            vec![
                json!({"role":"user","text":"one"}),
                json!({"role":"assistant","text":"a"}),
                json!({"role":"user","text":"two","turnMetrics":{"inputTokens":5}}),
                json!({"role":"user","text":"three"}),
            ]
        };
        let turns = [turn(100, 10, 300), turn(1, 1, 1), turn(0, 0, 0)];
        let mut filled = blocks();
        assert!(apply(&mut filled, &turns));
        assert_eq!(filled[0]["turnMetrics"]["inputTokens"], 100);
        assert_eq!(filled[0]["turnMetrics"]["cacheHitPercent"], 75.);
        assert_eq!(filled[2]["turnMetrics"], json!({"inputTokens":5}));
        // A turn with no usage stays empty.
        assert!(filled[3]["turnMetrics"].is_null());
        let metrics: crate::agent::TurnMetrics =
            serde_json::from_value(filled[0]["turnMetrics"].clone()).unwrap();
        assert_eq!(metrics.cache_read_tokens, 300);

        let mut unmatched = blocks();
        assert!(!apply(&mut unmatched, &turns[..2]));
        assert_eq!(unmatched, blocks());
        assert!(!apply(&mut [], &[]));
    }
}
