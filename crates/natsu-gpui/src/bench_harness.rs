//! Repeatable, deterministic, headless performance benchmarks for Natsu.
//!
//! Invoked via:
//! `natsu-gpui bench [--output <path>]` (compiled with `--release --features bench-harness`).
//!
//! Measures three user-facing metrics:
//! 1. `desktop_startup_1000_sessions_ms`: initializing desktop/core state and loading
//!    1,000 sessions (SQLite metadata + sidebar & Inbox list preparation).
//! 2. `git_status_diff_load_ms`: refreshing workspace Git status and preparing unified
//!    diff data across a multi-file repository fixture (modified, staged, untracked, deleted).
//! 3. `streaming_render_frame_ms`: per-frame draw time during a fixed-length streaming
//!    Markdown replay in `TranscriptView` under GPUI's headless render harness.

use crate::{git_status, inbox, transcript::TranscriptView, workspace::Workspace};
use gpui::{
    Bounds, Context, Entity, Render, StyleRefinement, TestAppContext, Window, WindowBounds,
};
use gpui::{WindowOptions, div, point, prelude::*, px, size};
use natsu_core::{
    diff, scm,
    session_groups::{Folder, Groups, WorkItem},
    store::{Session, Store},
    transcript::Row,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    hint::black_box,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

const STARTUP_SESSION_COUNT: usize = 1_000;
const STARTUP_WARMUP_ITERS: usize = 2;
const STARTUP_MEASURED_ITERS: usize = 9;

const GIT_WARMUP_ITERS: usize = 2;
const GIT_MEASURED_ITERS: usize = 9;

const STREAM_WARMUP_FRAMES: usize = 20;
const STREAM_MEASURED_FRAMES: usize = 80;
const STREAM_CHUNK_CHARS: usize = 64;

#[derive(Debug, Clone, Serialize)]
struct BenchmarkStats {
    p50_ms: f64,
    p95_ms: f64,
    min_ms: f64,
    max_ms: f64,
    samples: Vec<f64>,
}

#[derive(Debug, Clone, Serialize)]
struct BenchmarksMap {
    desktop_startup_1000_sessions_ms: BenchmarkStats,
    git_status_diff_load_ms: BenchmarkStats,
    streaming_render_frame_ms: BenchmarkStats,
}

#[derive(Debug, Clone, Serialize)]
struct RunMetadata {
    commit_sha: String,
    os: String,
    arch: String,
    timestamp: String,
}

#[derive(Debug, Clone, Serialize)]
struct BenchReport {
    desktop_startup_1000_sessions_ms: f64,
    git_status_diff_load_ms: f64,
    streaming_render_frame_ms: f64,
    benchmarks: BenchmarksMap,
    metadata: RunMetadata,
}

struct TempWorkspace {
    path: PathBuf,
}

impl TempWorkspace {
    fn new(prefix: &str) -> Result<Self, String> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("natsu-bench-{prefix}-{pid}-{seq}"));
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(|e| format!("clean existing temp dir: {e}"))?;
        }
        fs::create_dir_all(&dir).map_err(|e| format!("create temp dir: {e}"))?;
        Ok(Self { path: dir })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct BenchSurface {
    transcript: Entity<TranscriptView>,
}

impl Render for BenchSurface {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().flex().flex_col().size_full().child(
            div().flex_1().min_h_0().child(
                self.transcript
                    .clone()
                    .cached(StyleRefinement::default().size_full()),
            ),
        )
    }
}

fn round_ms(ms: f64) -> f64 {
    (ms * 1000.0).round() / 1000.0
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let rank = (p / 100.0) * (sorted.len() - 1) as f64;
    let lower = rank.floor() as usize;
    let upper = rank.ceil() as usize;
    if lower == upper {
        sorted[lower]
    } else {
        let weight = rank - lower as f64;
        sorted[lower] * (1.0 - weight) + sorted[upper] * weight
    }
}

fn summarize_samples(raw_samples: Vec<f64>) -> Result<BenchmarkStats, String> {
    if raw_samples.is_empty() {
        return Err("benchmark produced no samples".into());
    }
    let samples: Vec<f64> = raw_samples.into_iter().map(round_ms).collect();
    let mut sorted = samples.clone();
    sorted.sort_by(f64::total_cmp);
    Ok(BenchmarkStats {
        p50_ms: round_ms(percentile_sorted(&sorted, 50.0)),
        p95_ms: round_ms(percentile_sorted(&sorted, 95.0)),
        min_ms: sorted[0],
        max_ms: *sorted.last().unwrap_or(&0.0),
        samples,
    })
}

fn resolve_commit_sha() -> String {
    if let Ok(sha) = std::env::var("GITHUB_SHA") {
        let trimmed = sha.trim();
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned())
        .filter(|sha| !sha.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

fn seed_startup_database(db_path: &Path) -> Result<(Vec<String>, String), String> {
    let mut db = Store::open_natsu(db_path)?;
    let providers = ["codex", "claude", "cursor", "opencode"];
    let projects: Vec<String> = (0..8)
        .map(|i| format!("/workspace/natsu-bench-project-{i:02}"))
        .collect();
    let default_cwd = projects[0].clone();

    let mut folder_sessions: HashMap<usize, Vec<i64>> = HashMap::new();
    let mut pinned_ids = Vec::new();
    let mut reminder_ids = Vec::new();
    let base_now_ms: u64 = 1_767_000_000_000;

    for i in 0..STARTUP_SESSION_COUNT {
        let project_ix = i % projects.len();
        let cwd = &projects[project_ix];
        let provider = providers[i % providers.len()];
        let session = db.create(provider, cwd)?;
        db.title(
            session.id,
            &format!("Benchmark session {i:04} · project {project_ix:02}"),
        )?;

        if i % 10 == 0 {
            db.set_archived(session.id, true)?;
        }
        if i % 25 == 0 {
            pinned_ids.push(session.id);
        }
        if i % 40 == 0 {
            reminder_ids.push(session.id);
        }
        if i % 7 == 0 {
            let item = WorkItem {
                kind: if i % 14 == 0 { "pr" } else { "issue" }.into(),
                repo: format!("ChenRuoT/natsu-bench-{project_ix:02}"),
                number: (100 + i) as u64,
                url: format!(
                    "https://github.com/ChenRuoT/natsu-bench-{project_ix:02}/{}/{}",
                    if i % 14 == 0 { "pull" } else { "issues" },
                    100 + i
                ),
                provider: Some("github".into()),
                identifier: Some(format!("#{}", 100 + i)),
            };
            db.set_work_item(session.id, Some(&item))?;
        }
        if i % 4 == 0 {
            folder_sessions
                .entry(project_ix)
                .or_default()
                .push(session.id);
        }
    }

    if !pinned_ids.is_empty() {
        db.set_pinned(&pinned_ids, true)?;
    }
    if !reminder_ids.is_empty() {
        db.set_reminders(&reminder_ids, base_now_ms + 3_600_000)?;
    }

    for (project_ix, ids) in folder_sessions {
        let groups = Groups {
            folders: vec![
                Folder {
                    id: format!("folder-active-{project_ix:02}"),
                    name: format!("Active {project_ix:02}"),
                    session_ids: ids.iter().copied().step_by(2).collect(),
                    collapsed: false,
                    color_index: Some(project_ix % 6),
                    custom_color: None,
                },
                Folder {
                    id: format!("folder-backlog-{project_ix:02}"),
                    name: format!("Backlog {project_ix:02}"),
                    session_ids: ids.iter().copied().skip(1).step_by(2).collect(),
                    collapsed: project_ix % 2 == 1,
                    color_index: Some((project_ix + 2) % 6),
                    custom_color: None,
                },
            ],
            pinned_collapsed: false,
            reminders_collapsed: false,
        };
        db.save_groups(&projects[project_ix], &groups)?;
    }

    let ui_state = serde_json::json!({
        "project": default_cwd,
        "projects": projects,
        "sidebar_visible": true,
    });
    db.save_ui_state(&ui_state.to_string())?;
    drop(db);
    Ok((projects, default_cwd))
}

fn prepare_sidebar_buckets(
    sessions: &[Session],
    active_project: &str,
    sidebar_hidden: &std::collections::HashSet<i64>,
) -> usize {
    let mut visible: Vec<&Session> = sessions
        .iter()
        .filter(|s| !s.archived && !sidebar_hidden.contains(&s.id))
        .collect();
    visible.sort_by(|a, b| {
        b.pinned
            .cmp(&a.pinned)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| b.id.cmp(&a.id))
    });

    let mut by_project: BTreeMap<&str, Vec<i64>> = BTreeMap::new();
    for session in &visible {
        by_project
            .entry(session.cwd.as_str())
            .or_default()
            .push(session.id);
    }

    let active_count = by_project.get(active_project).map_or(0, Vec::len);
    black_box((visible.len(), by_project.len(), active_count)).0
}

fn bench_desktop_startup_1000_sessions() -> Result<BenchmarkStats, String> {
    let workspace_dir = TempWorkspace::new("startup")?;
    let db_path = workspace_dir.path().join("natsu.db");
    let (_seeded_projects, default_cwd) = seed_startup_database(&db_path)?;

    let mut samples = Vec::with_capacity(STARTUP_MEASURED_ITERS);
    for iter in 0..(STARTUP_WARMUP_ITERS + STARTUP_MEASURED_ITERS) {
        let started = Instant::now();

        let db = Store::open_natsu(&db_path)?;
        let saved = db.ui_state()?;
        let snapshot = db.startup_snapshot()?;
        let metadata: Vec<_> = snapshot
            .sessions
            .iter()
            .map(|s| (s.id, s.cwd.clone()))
            .collect();
        let workspace = Workspace::restore(saved.as_deref(), &metadata, &default_cwd);
        let mut projects = workspace.projects.clone();
        if !projects.contains(&workspace.project) {
            projects.push(workspace.project.clone());
        }
        let (sessions, sidebar_metadata) = snapshot.into_sidebar_metadata(&db, &projects);
        if sessions.len() != STARTUP_SESSION_COUNT {
            return Err(format!(
                "expected {STARTUP_SESSION_COUNT} sessions, loaded {}",
                sessions.len()
            ));
        }
        let visible_sidebar = prepare_sidebar_buckets(
            &sessions,
            &workspace.project,
            &sidebar_metadata.sidebar_hidden,
        );
        let inbox_indexed = inbox::bench_prepare_session_index(&sessions);
        black_box((
            visible_sidebar,
            inbox_indexed,
            sidebar_metadata.groups.len(),
            sidebar_metadata.reminders.len(),
        ));
        drop(db);

        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        if iter >= STARTUP_WARMUP_ITERS {
            samples.push(elapsed_ms);
        }
    }

    summarize_samples(samples)
}

fn run_git(repo: &Path, args: &[&str]) -> Result<(), String> {
    let output = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .map_err(|e| format!("failed to spawn git {}: {e}", args.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

fn generate_source_file(file_ix: usize, variant: usize) -> String {
    let mut out = String::with_capacity(4096);
    out.push_str(&format!(
        "// Deterministic benchmark module {file_ix:02} (variant {variant})\n"
    ));
    for func in 0..16 {
        let modified = variant > 0 && (func == 3 || func == 9 || func == 14);
        out.push_str(&format!(
            "pub fn compute_{file_ix:02}_{func:02}(input: usize) -> usize {{\n"
        ));
        if modified {
            out.push_str(&format!(
                "    let adjusted = input.wrapping_mul({}) ^ {};\n",
                func + variant + 3,
                file_ix * 31 + variant
            ));
            out.push_str("    adjusted.saturating_add(42)\n");
        } else {
            out.push_str(&format!(
                "    let base = input.wrapping_add({});\n",
                func * 7 + file_ix
            ));
            out.push_str("    base ^ 0x55aa\n");
        }
        out.push_str("}\n\n");
    }
    out
}

fn seed_git_fixture(repo: &Path) -> Result<(), String> {
    run_git(repo, &["init", "-b", "main"])?;
    run_git(repo, &["config", "user.name", "Natsu Bench"])?;
    run_git(repo, &["config", "user.email", "bench@natsu.local"])?;
    run_git(repo, &["config", "core.autocrlf", "false"])?;

    let dirs = ["src/core", "src/ui", "src/git", "docs"];
    for dir in dirs {
        fs::create_dir_all(repo.join(dir)).map_err(|e| format!("create dir {dir}: {e}"))?;
    }

    for i in 0..40 {
        let rel = match i {
            0..=14 => format!("src/core/module_{i:02}.rs"),
            15..=24 => format!("src/ui/panel_{i:02}.rs"),
            25..=34 => format!("src/git/worker_{i:02}.rs"),
            _ => format!("docs/guide_{i:02}.md"),
        };
        fs::write(repo.join(&rel), generate_source_file(i, 0))
            .map_err(|e| format!("write {rel}: {e}"))?;
    }

    run_git(repo, &["add", "."])?;
    run_git(repo, &["commit", "-m", "Initial benchmark fixture"])?;

    // 1. Staged modified files (4)
    for i in [0, 1, 15, 25] {
        let rel = match i {
            0..=14 => format!("src/core/module_{i:02}.rs"),
            15..=24 => format!("src/ui/panel_{i:02}.rs"),
            _ => format!("src/git/worker_{i:02}.rs"),
        };
        fs::write(repo.join(&rel), generate_source_file(i, 1))
            .map_err(|e| format!("modify staged {rel}: {e}"))?;
        run_git(repo, &["add", &rel])?;
    }

    // 2. Staged newly added files (2)
    for i in [100, 101] {
        let rel = format!("src/core/added_{i}.rs");
        fs::write(repo.join(&rel), generate_source_file(i, 1))
            .map_err(|e| format!("write added {rel}: {e}"))?;
        run_git(repo, &["add", &rel])?;
    }

    // 3. Mixed staged + unstaged files (2)
    for i in [2, 16] {
        let rel = if i < 15 {
            format!("src/core/module_{i:02}.rs")
        } else {
            format!("src/ui/panel_{i:02}.rs")
        };
        fs::write(repo.join(&rel), generate_source_file(i, 1))
            .map_err(|e| format!("stage mixed {rel}: {e}"))?;
        run_git(repo, &["add", &rel])?;
        fs::write(repo.join(&rel), generate_source_file(i, 2))
            .map_err(|e| format!("unstaged mixed {rel}: {e}"))?;
    }

    // 4. Unstaged modified files (8)
    for i in [3, 4, 5, 17, 18, 26, 27, 35] {
        let rel = match i {
            0..=14 => format!("src/core/module_{i:02}.rs"),
            15..=24 => format!("src/ui/panel_{i:02}.rs"),
            25..=34 => format!("src/git/worker_{i:02}.rs"),
            _ => format!("docs/guide_{i:02}.md"),
        };
        fs::write(repo.join(&rel), generate_source_file(i, 1))
            .map_err(|e| format!("modify unstaged {rel}: {e}"))?;
    }

    // 5. Deleted file (1)
    fs::remove_file(repo.join("docs/guide_39.md"))
        .map_err(|e| format!("delete fixture file: {e}"))?;

    // 6. Untracked files (6)
    for i in 0..6 {
        let rel = format!("src/ui/untracked_{i:02}.rs");
        fs::write(repo.join(&rel), generate_source_file(200 + i, 1))
            .map_err(|e| format!("write untracked {rel}: {e}"))?;
    }

    Ok(())
}

fn bench_git_status_diff_load() -> Result<BenchmarkStats, String> {
    let workspace_dir = TempWorkspace::new("git")?;
    let repo = workspace_dir.path();
    seed_git_fixture(repo)?;
    let repo_str = repo.to_string_lossy().replace('\\', "/");

    let mut samples = Vec::with_capacity(GIT_MEASURED_ITERS);
    for iter in 0..(GIT_WARMUP_ITERS + GIT_MEASURED_ITERS) {
        let started = Instant::now();

        let index = scm::diff_index(repo)?;
        if index.files.len() < 20 {
            return Err(format!(
                "expected at least 20 changed files in git fixture, got {}",
                index.files.len()
            ));
        }
        let status_map = git_status::status_maps(&index, &repo_str);
        let requests: Vec<scm::FileDiffRequest<'_>> = index
            .files
            .iter()
            .map(|file| scm::FileDiffRequest {
                relative: file.relative.as_str(),
                staged: file.staged && !file.unstaged,
                untracked: file.status == "untracked",
            })
            .collect();
        let loaded_diffs = scm::file_diffs_batch(repo, &requests)?;
        let mut total_blocks = 0usize;
        let mut total_lines = 0usize;
        for loaded in loaded_diffs {
            let loaded = loaded?;
            let unified =
                diff::build_unified_file(&loaded.original, &loaded.current, diff::CONTEXT_DEFAULT);
            total_blocks += unified.blocks.len();
            total_lines += unified.lines.len();
        }
        black_box((
            index.files.len(),
            status_map.files.len(),
            status_map.dirs.len(),
            total_blocks,
            total_lines,
        ));

        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        if iter >= GIT_WARMUP_ITERS {
            samples.push(elapsed_ms);
        }
    }

    summarize_samples(samples)
}

fn markdown_replay_section(step: usize) -> String {
    format!(
        "## Step {step}: tighten the frame loop\n\n\
         Frame {step} keeps the transcript retained while only the live row grows. \
         Every settled row keeps its layout, its measured height, and its painted glyphs, \
         so a streamed token costs what the new words cost and nothing more. \
         See `crates/natsu-gpui/src/transcript.rs` for the cached measurement pass.\n\n\
         - Measure row {step} once per content version, not once per frame.\n\
         - Keep **settled** paragraphs, lists, and code blocks cached across frames.\n\
         - Avoid rebuilding `Shell` and `Chrome` when only the streaming tail notifies.\n\n\
         ```rust\n\
         fn step_{step}(rows: &mut [usize], width: f32) -> usize {{\n\
             let mut changed = 0;\n\
             for row in rows.iter_mut() {{\n\
                 if *row > 0 && width > 0.0 {{\n\
                     changed += 1;\n\
                 }}\n\
             }}\n\
             changed\n\
         }}\n\
         ```\n\n\
         | Phase | Before | After |\n\
         |---|---:|---:|\n\
         | layout | {}% | {}% |\n\
         | paint | {}% | {}% |\n\n",
        20 + step % 7,
        3 + step % 3,
        11 + step % 5,
        4 + step % 2
    )
}

fn build_streaming_markdown_chunks(total_frames: usize, chunk_chars: usize) -> Vec<String> {
    let target_len = total_frames * chunk_chars;
    let mut full = String::with_capacity(target_len + 1024);
    let mut step = 1usize;
    while full.len() < target_len {
        full.push_str(&markdown_replay_section(step));
        step += 1;
    }

    let mut chunks = Vec::with_capacity(total_frames);
    let mut chars = full.chars();
    for _ in 0..total_frames {
        let chunk: String = chars.by_ref().take(chunk_chars).collect();
        if chunk.is_empty() {
            break;
        }
        chunks.push(chunk);
    }
    chunks
}

fn bench_streaming_render_frame() -> Result<BenchmarkStats, String> {
    let total_frames = STREAM_WARMUP_FRAMES + STREAM_MEASURED_FRAMES;
    let chunks = build_streaming_markdown_chunks(total_frames, STREAM_CHUNK_CHARS);
    if chunks.len() < total_frames {
        return Err("failed to generate deterministic streaming markdown chunks".into());
    }

    gpui::frame_stats::enable();
    let mut cx = TestAppContext::single();
    let window = cx.update(|cx| {
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    size(px(900.), px(700.)),
                ))),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|cx| {
                    let transcript = cx.new(|_| TranscriptView::new());
                    transcript.update(cx, |view, cx| {
                        view.streaming(true, cx);
                        view.patch(
                            0,
                            vec![Row {
                                role: "user".into(),
                                text: "Explain the frame loop optimization and show code + table."
                                    .into(),
                                first: true,
                                sent_at: None,
                                delivered: true,
                            }],
                            cx,
                        );
                    });
                    BenchSurface { transcript }
                })
            },
        )
        .map_err(|e| format!("open headless benchmark window: {e}"))
    })?;

    cx.refresh()
        .map_err(|e| format!("initial benchmark refresh: {e}"))?;
    cx.run_until_parked();
    let _ = gpui::frame_stats::take();

    let mut streamed = String::with_capacity(total_frames * STREAM_CHUNK_CHARS);
    let mut samples = Vec::with_capacity(STREAM_MEASURED_FRAMES);

    for (idx, chunk) in chunks.iter().enumerate() {
        streamed.push_str(chunk);
        let row = Row {
            role: "assistant".into(),
            text: streamed.clone(),
            first: true,
            sent_at: None,
            delivered: false,
        };

        let _ = gpui::frame_stats::take();
        let wall_start = Instant::now();
        window
            .update(&mut cx, |surface, _, cx| {
                surface
                    .transcript
                    .update(cx, |view, cx| view.patch(1, vec![row], cx));
            })
            .map_err(|e| format!("update streaming transcript: {e}"))?;
        cx.run_until_parked();
        let mut stats = gpui::frame_stats::take();
        if stats.frames == 0 {
            cx.refresh()
                .map_err(|e| format!("refresh streaming frame: {e}"))?;
            cx.run_until_parked();
            stats = gpui::frame_stats::take();
        }
        let wall_elapsed = wall_start.elapsed();

        let frame_draw_ms = if stats.frames > 0 && stats.draw_time > Duration::ZERO {
            (stats.draw_time.as_secs_f64() * 1000.0) / f64::from(stats.frames)
        } else {
            wall_elapsed.as_secs_f64() * 1000.0
        };

        if idx >= STREAM_WARMUP_FRAMES {
            samples.push(frame_draw_ms);
        }
    }

    summarize_samples(samples)
}

pub(crate) fn run(args: &[String]) -> Result<(), String> {
    let mut output_path: Option<PathBuf> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--output" | "-o" => {
                let path = iter
                    .next()
                    .ok_or_else(|| format!("{arg} requires a file path"))?;
                output_path = Some(PathBuf::from(path));
            }
            "--help" | "-h" => {
                eprintln!("Usage: natsu-gpui bench [--output <path>]");
                return Ok(());
            }
            other => {
                return Err(format!("unknown bench option: {other}"));
            }
        }
    }

    eprintln!("[bench] running desktop_startup_1000_sessions_ms...");
    let startup = bench_desktop_startup_1000_sessions()?;
    eprintln!(
        "[bench] desktop_startup_1000_sessions_ms: p50={:.3}ms p95={:.3}ms",
        startup.p50_ms, startup.p95_ms
    );

    eprintln!("[bench] running git_status_diff_load_ms...");
    let git_status = bench_git_status_diff_load()?;
    eprintln!(
        "[bench] git_status_diff_load_ms: p50={:.3}ms p95={:.3}ms",
        git_status.p50_ms, git_status.p95_ms
    );

    eprintln!("[bench] running streaming_render_frame_ms...");
    let streaming = bench_streaming_render_frame()?;
    eprintln!(
        "[bench] streaming_render_frame_ms: p50={:.3}ms p95={:.3}ms",
        streaming.p50_ms, streaming.p95_ms
    );

    let report = BenchReport {
        desktop_startup_1000_sessions_ms: startup.p50_ms,
        git_status_diff_load_ms: git_status.p50_ms,
        streaming_render_frame_ms: streaming.p50_ms,
        benchmarks: BenchmarksMap {
            desktop_startup_1000_sessions_ms: startup,
            git_status_diff_load_ms: git_status,
            streaming_render_frame_ms: streaming,
        },
        metadata: RunMetadata {
            commit_sha: resolve_commit_sha(),
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            timestamp: chrono::Utc::now().to_rfc3339(),
        },
    };

    let json = serde_json::to_string_pretty(&report)
        .map_err(|e| format!("serialize benchmark report: {e}"))?;

    if let Some(path) = output_path {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create output parent directory: {e}"))?;
        }
        fs::write(&path, format!("{json}\n"))
            .map_err(|e| format!("write {}: {e}", path.display()))?;
    }

    println!("{json}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes_percentiles_and_bounds() {
        let stats = summarize_samples(vec![5.0, 1.0, 4.0, 2.0, 3.0]).expect("summarize");
        assert_eq!(stats.min_ms, 1.0);
        assert_eq!(stats.max_ms, 5.0);
        assert_eq!(stats.p50_ms, 3.0);
        assert_eq!(stats.p95_ms, 4.8);
        assert_eq!(stats.samples.len(), 5);
    }

    #[test]
    fn generates_deterministic_streaming_chunks() {
        let first = build_streaming_markdown_chunks(10, 64);
        let second = build_streaming_markdown_chunks(10, 64);
        assert_eq!(first, second);
        assert_eq!(first.len(), 10);
        assert!(first.iter().all(|c| c.chars().count() == 64));
    }
}
