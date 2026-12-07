//! Recover per-turn token usage for Antigravity sessions saved before Natsu
//! read the `usage` that `session/prompt` returns.
//!
//! `agy` keeps one SQLite file per conversation under
//! `~/.gemini/antigravity-cli/conversations/<conversation id>.db`. Its
//! `gen_metadata` table holds one protobuf message per model generation, and
//! the generation's usage sits at `1.4`: field 2 is input tokens, 3 output
//! tokens (thinking included), 5 cache-read tokens. This was checked against
//! the usage `agy acp` returned for the same turns, digit for digit. The
//! schema is not published, so every read here is defensive and a conversation
//! that does not look as expected yields no turns.

use std::path::PathBuf;

use rusqlite::{Connection, OpenFlags};
use serde::Serialize;

use crate::dirs_home;

const STEP_USER_INPUT: i64 = 14;
const STEP_MODEL_RESPONSE: i64 = 15;

#[derive(Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityTurnUsage {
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

/// One entry per user turn, oldest first. Empty when the conversation file is
/// missing or its generations cannot be matched to its turns.
#[tauri::command(async)]
pub fn antigravity_turn_usage(
    provider_session_id: String,
) -> Result<Vec<AntigravityTurnUsage>, String> {
    if provider_session_id.is_empty()
        || !provider_session_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err("Invalid Antigravity provider session id".into());
    }
    let Some(home) = dirs_home() else {
        return Ok(Vec::new());
    };
    let path = PathBuf::from(home)
        .join(".gemini")
        .join("antigravity-cli")
        .join("conversations")
        .join(format!("{provider_session_id}.db"));
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let connection = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| error.to_string())?;
    turn_usage(&connection)
}

fn turn_usage(connection: &Connection) -> Result<Vec<AntigravityTurnUsage>, String> {
    let steps: Vec<i64> = connection
        .prepare("SELECT step_type FROM steps ORDER BY idx")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get::<_, i64>(0))?
                .collect::<Result<_, _>>()
        })
        .map_err(|error| error.to_string())?;
    // An empty generation carries no usage and can sit anywhere in the
    // sequence, so only generations that report usage take part in matching.
    let generations: Vec<Generation> = connection
        .prepare("SELECT data FROM gen_metadata ORDER BY idx")
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get::<_, Vec<u8>>(0))?
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(|error| error.to_string())?
        .iter()
        .filter_map(|data| generation_usage(data))
        .collect();
    Ok(group_by_turn(&steps, &generations))
}

/// Every model-response step consumes the next generation. When the counts
/// disagree the pairing cannot be trusted, so nothing is attributed.
fn group_by_turn(steps: &[i64], generations: &[Generation]) -> Vec<AntigravityTurnUsage> {
    let responses = steps
        .iter()
        .filter(|step| **step == STEP_MODEL_RESPONSE)
        .count();
    if responses != generations.len() {
        return Vec::new();
    }
    let mut turns: Vec<AntigravityTurnUsage> = Vec::new();
    let mut next = 0;
    for step in steps {
        if *step == STEP_USER_INPUT {
            turns.push(AntigravityTurnUsage::default());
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

enum Value<'a> {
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
fn field(buffer: &[u8], wanted: u64) -> Option<Value<'_>> {
    let mut position = 0;
    let mut found = None;
    while position < buffer.len() {
        let Some(key) = read_varint(buffer, &mut position) else {
            break;
        };
        let (number, wire) = (key >> 3, key & 7);
        let value = match wire {
            0 => read_varint(buffer, &mut position).map(Value::Varint),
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
                bytes.map(Value::Bytes)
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

fn skip<'a>(buffer: &[u8], position: &mut usize, count: usize) -> Option<Value<'a>> {
    if *position + count > buffer.len() {
        *position = buffer.len();
    } else {
        *position += count;
    }
    None
}

fn message_field(buffer: &[u8], number: u64) -> Option<&[u8]> {
    match field(buffer, number)? {
        Value::Bytes(bytes) => Some(bytes),
        Value::Varint(_) => None,
    }
}

fn varint_field(buffer: &[u8], number: u64) -> Option<u64> {
    match field(buffer, number)? {
        Value::Varint(value) => Some(value),
        Value::Bytes(_) => None,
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

    #[test]
    fn reads_usage_from_a_generation() {
        assert_eq!(
            generation_usage(&generation(9497, 25, None)),
            Some(Generation {
                input: 9497,
                output: 25,
                cache_read: 0
            })
        );
        assert_eq!(
            generation_usage(&generation(2311, 61, Some(7454))),
            Some(Generation {
                input: 2311,
                output: 61,
                cache_read: 7454
            })
        );
        // A generation without a usage block, or with garbage, reports nothing.
        assert_eq!(generation_usage(&message(3, b"only config")), None);
        assert_eq!(generation_usage(&[0xff, 0xff, 0xff]), None);
        assert_eq!(generation_usage(&[]), None);
    }

    #[test]
    fn sums_each_turns_generations() {
        let steps = [14, 15, 132, 15, 14, 15];
        let generations = [
            generation(9511, 231, None),
            generation(2311, 61, Some(7454)),
            generation(2194, 75, Some(7716)),
        ];
        assert_eq!(
            turn_usage(&store(&steps, &generations)).unwrap(),
            vec![
                AntigravityTurnUsage {
                    input_tokens: 11822,
                    output_tokens: 292,
                    cache_read_tokens: 7454
                },
                AntigravityTurnUsage {
                    input_tokens: 2194,
                    output_tokens: 75,
                    cache_read_tokens: 7716
                },
            ]
        );
    }

    #[test]
    fn an_empty_generation_anywhere_does_not_shift_the_pairing() {
        let steps = [14, 15, 15, 14, 15];
        let generations = [
            generation(100, 10, None),
            message(3, b"no usage"),
            generation(50, 5, Some(20)),
            generation(70, 7, Some(30)),
        ];
        let turns = turn_usage(&store(&steps, &generations)).unwrap();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].input_tokens, 150);
        assert_eq!(turns[0].cache_read_tokens, 20);
        assert_eq!(turns[1].input_tokens, 70);
    }

    #[test]
    fn mismatched_counts_attribute_nothing() {
        let steps = [14, 15, 15];
        assert!(turn_usage(&store(&steps, &[generation(1, 1, None)]))
            .unwrap()
            .is_empty());
        assert!(turn_usage(&store(&[], &[])).unwrap().is_empty());
    }

    #[test]
    fn rejects_ids_that_could_leave_the_conversations_directory() {
        assert!(antigravity_turn_usage("../x".into()).is_err());
        assert!(antigravity_turn_usage(String::new()).is_err());
    }
}
