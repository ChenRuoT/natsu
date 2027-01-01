# Desktop history storage benchmark

Use isolated checkouts with separate Cargo targets. Never pass a personal database.
The reusable harness is `crates/natsu-core/src/store/shared/history_cost.rs`.
For a baseline predating the harness, copy just that file to the same place
in a disposable checkout and append `#[cfg(test)] mod history_cost;` to its
`store/shared.rs`. Build the same profile on both sides.

```powershell
# Baseline, with NATSU_BENCH_SEED unset
$env:NATSU_KEEP_SEED='1'
cargo test --manifest-path crates/natsu-gpui/Cargo.toml --locked --profile native-dev -p natsu-core --lib synthetic_history_cost -- --ignored --nocapture
# Candidate, using only the closed synthetic fixture printed by the baseline
$env:NATSU_BENCH_SEED='<temporary seed.db printed above>'
cargo test --manifest-path crates/natsu-gpui/Cargo.toml --locked --profile native-dev -p natsu-core --lib synthetic_history_cost -- --ignored --nocapture
cargo test --manifest-path crates/natsu-gpui/Cargo.toml --locked --profile native-dev -p natsu-core --lib search_reindex_churn -- --ignored --nocapture
```

The test copies the seed into a new temporary directory. Keep the seed outside
the checkout. Remove it when comparisons are complete. The benchmark expects
all 1,000 eligible chats to fit. It times the real paced worker from open, polls
main file plus WAL at 10 ms intervals, checkpoints with TRUNCATE, then measures
five end-to-end searches per term and three consecutive bursts of 50 tail saves
with auto-checkpoint disabled on the foreground connection. WAL length per
burst approximates frame traffic. Excludes SHM, sidecars, filesystem allocation
rounding, later idle refresh and short peaks between samples. Test builds use
a smaller WAL recycling limit than production. Compare allocated bytes and
freelist bytes separately. dbstat includes internal slack in occupied pages.

## Windows native-dev sample for #563

Seed SHA256 F5139436976C1E8ABC0669FDD7B20681D49A37B8E802B4DF0F524A8CF7FAF1B5.
The 20,000 messages mix English, Chinese, paths, counters and variable hex
strings in short blob chats. Main 606029eb and 8aa624dc have identical crates.
These are individual runs on a shared machine. Do not use them as CI thresholds.

| Metric | main | 7a4808da | Revised |
|---|---:|---:|---:|
| Allocated bytes after checkpoint | 65626112 | 201723904 | 71454720 |
| Reusable bytes | 0 | 274432 | 344064 |
| Projection | 0 | 62681088 | 589824 |
| FTS shadow tables | 0 | 73076736 | 4833280 |
| Additional ordinary indexes | 0 | 65536 | 57344 |
| Budget table | 0 | 0 | 4096 |
| Main + WAL sampled peak | 65626112 | 205475448 | 75583880 |
| Peak WAL | 0 | 7325392 | 4865752 |
| WAL at completion before checkpoint | 0 | 3650352 | 922912 |
| Open and fill seconds | 0.010 | 24.50 | 24.58 |
| Rare ASCII median ms | 173.16 | 10.71 | 9.18 |
| 数据库迁移方案 | 479.71 | 8.85 | 8.04 |
| 漢字 | 447.10 | 122.73 | 7.07 |
| 桜 | 574.07 | 118.45 | 6.75 |
| 工作区 (400 hit limit) | 67.44 | 144.46 | 56.75 |
| 150 saves ms | 659.68 | 1945.35 | 541.72 |
| Total burst WAL bytes | 15701416 | 58141536 | 15709656 |

The final run includes a two-second startup delay and disabled incremental compilation.
The earlier 250 ms delay run took 23.47 seconds to fill and 736.12 ms for
150 saves, with the same file and WAL sizes. Timing varies with machine load.

The revised ordinary indexes total 319488 bytes including existing indexes.
After forced checkpoint WAL was zero. With 100 forced replacements of a
single chat the file stayed at 532480 bytes from sample 10 through 100,
with 172032 reusable bytes at 100. This does not predict long-term churn.

## Safeguards and tradeoffs

Every indexed document contributes its full lowercased trigrams. FTS5 stores
document IDs without positions or a second transcript. A 512-byte Bloom filter
covers one or two characters. Both paths can overselect, so always verify hits
against the source. Dirty, missing and over-2-MiB projections use exact search.
The worker exits after its pass. Saves defer the next pass by about five seconds.
Each batch handles up to four chats, targets 256 KiB (one larger chat may exceed
it) and pauses 25 ms. A pinned WAL above 16 MiB can suspend work until a later
save or open.

Random CJK can create a distinct term at nearly every position. The worker
tracks net live page changes inside its write transactions and stops before
the next batch at the larger of 4 MiB and 25% of estimated non-search live
bytes. This is a soft limit. The last batch, free pages and foreground deletes
can cause differences. The high-entropy regression indexed 28 of 32 sessions
before stopping at 4587520 live bytes and 5275648 allocated bytes of growth.
Both indexed and remaining sessions were searchable. High diversity and
frequent edits can reduce acceleration.
