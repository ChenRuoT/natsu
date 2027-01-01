//! Simplified Chinese text, keyed by the exact English text passed to `tr`.
//! One file per area so screens can be translated independently. Follow
//! `docs/i18n-glossary.md` for terminology.

mod automations;
mod browser;
mod changes;
mod contextual;
mod conversation;
mod limits;
mod monos;
mod settings;
mod shell;
mod statistics;
mod swarm;
mod workspace;

/// Text whose translation depends on where the word is used.
pub(super) const CONTEXTUAL: &[(&str, &str, &str)] = contextual::ENTRIES;

pub(super) const TABLES: &[&[(&str, &str)]] = &[
    automations::ENTRIES,
    settings::ENTRIES,
    workspace::ENTRIES,
    monos::ENTRIES,
    shell::ENTRIES,
    browser::ENTRIES,
    conversation::ENTRIES,
    changes::ENTRIES,
    swarm::ENTRIES,
    statistics::ENTRIES,
    limits::ENTRIES,
];
