# Windows 11 spike report (M0)

Status: **done**. Section 1 is the build and test baseline. Section 2 is the
manual GUI pass. Section 3 is the Go decision.

Baseline commit: `42e5a5be` on `feat/gpui-migration` (docs-only on top of `8c41327b`).
Machine: Windows 11 Home China 10.0.26300, `x86_64-pc-windows-msvc`.

## 1. Build and test baseline

| Command | Result |
|---|---|
| `npm run native:test:dev` | 19 pass, 2 skipped, 0 fail |
| `cargo clippy ... --profile native-dev -- -D warnings` | exit 0, **0 warnings** (4m51s cold) |
| `cargo test -p natsu-core` | 682 pass, 0 fail |
| `cargo test -p natsu-gpui -- --test-threads=1` | 833 pass, **27 fail** (1045s) |

The M1 task "clear Clippy warnings" is already satisfied on this machine. M1
only needs to keep it green and add Windows/Linux jobs to `native.yml`.

### 1.1 The 27 `natsu-gpui` failures

Causes below are read from the panic messages and source. They are **not yet
confirmed by fixing**, except where noted.

**A. Path separators (3).** Windows `\project\main.rs` against an expected
`/project/main.rs`.
- `file_editor::tests::file_links_resolve_relative_paths_and_line_locations`
- `markdown::file_link_tests::preview_links_keep_their_document_base_and_display_text`
- `mobile::project::tests::existing_worktrees_are_listed_and_resolve_to_their_own_root`
  (git rejects a `//?/C:/...` verbatim path when creating `linked/.git`; this one
  is a real path-normalisation bug in the test or code, not only an assertion)

**B. Terminal does not spawn or report a PID (1 direct, many downstream).**
- `terminal::tests::a_login_shell_runs_and_its_output_reaches_the_grid` fails on
  `spawned.shell_pid > 1`. The test also sends a POSIX `printf`.
- The `shell::terminal_panes` and `shell::tests` dock/pane failures
  (`no entry found for key` at `terminal_panes.rs:385`, `cmd-w` prompts, pane
  splits) look like consequences. This matches the M1 item "Windows foreground
  process detection".

**C. macOS-style `cmd-` keystrokes (likely most of the `shell::*` group).**
Tests drive `cmd-j`, `cmd-d`, `cmd-w`, `cmd-shift-j`. Hypothesis: the keymap binds
`ctrl` on Windows, so `cmd-` never matches. This is the suspected cause for the
settings, pinned-tab, classic-surface, and pane-layout failures too. Needs a check
of the keymap before anyone relies on it.

**D. File handle still open (1).**
`shell::app_commands::tests::operator_creates_selects_and_validates_real_worktrees`
fails with OS error 32 (file in use) at `tests.rs:628`, probably removing a temp
worktree while a handle is open. Windows-specific; reproduced in isolation.

**E. Unknown (1).**
`editor_analysis::parity_tests::large_tsx_analysis_...` panics with
`"Error blocking on a promise resulted in a dead lock"`. It fails again when run
alone, so it is not load-related. Needs investigation; could be a tree-sitter or
async-runtime issue rather than a path problem.

Full list (27):

```
editor_analysis::parity_tests::large_tsx_analysis_highlights_the_end_of_the_current_and_original_file
file_editor::tests::file_links_resolve_relative_paths_and_line_locations
markdown::file_link_tests::preview_links_keep_their_document_base_and_display_text
mobile::project::tests::existing_worktrees_are_listed_and_resolve_to_their_own_root
shell::app_commands::tests::operator_creates_selects_and_validates_real_worktrees
shell::classic_surface_tests::new_layout_app_tabs_survive_frame_changes_and_close_like_session_tabs
shell::classic_surface_tests::original_monos_leave_project_tabs_unchanged_and_close_as_surfaces
shell::pinned_tabs::tests::choosing_a_stacked_pin_by_number_shuffles_it_to_the_front
shell::settings::tests::settings_nav_collapses_with_search_on_top_and_back_at_the_bottom
shell::settings::tests::settings_replace_native_rail_and_tabs_and_return_to_the_same_session
shell::settings::tests::shortcut_recording_rebinds_native_settings_and_reset_restores_it
shell::terminal_panes::tests::a_dock_tab_pulled_onto_a_pane_edge_splits_with_its_running_shell
shell::terminal_panes::tests::a_dock_tab_pulled_onto_the_title_strip_becomes_its_own_tab
shell::terminal_panes::tests::a_dock_tab_released_elsewhere_stays_in_the_dock
shell::terminal_panes::tests::cmd_shift_j_splits_a_title_bar_terminal_beside_the_chat
shell::terminal_panes::tests::cmd_w_asks_before_closing_a_running_terminal_tab_or_split_pane
shell::terminal_panes::tests::cmd_w_closes_idle_terminal_tabs_and_split_panes_without_prompting
shell::terminal_panes::tests::pane_sashes_snap_to_the_middle_and_even_out_on_double_click
shell::terminal_panes::tests::split_header_buttons_split_a_terminal_pane_with_a_fresh_shell
shell::terminal_panes::tests::title_bar_terminals_open_as_their_own_tabs
shell::tests::a_closed_pane_slides_out_to_its_edge_while_its_neighbour_grows
shell::tests::a_crowding_pane_collapses_the_sidebar_and_its_room_brings_it_back
shell::tests::a_split_session_starts_with_the_default_access
shell::tests::panes_split_resize_and_take_drops_from_panes_tabs_and_the_sidebar
shell::tests::the_sidebar_follows_the_room_however_it_changes
shell::tests::the_terminal_dock_toggles_adds_closes_and_moves
terminal::tests::a_login_shell_runs_and_its_output_reaches_the_grid
```

The count (27) matches the number noted earlier for a clean HEAD. The names were
not compared, but this branch only adds docs on top of `8c41327b`.

## 2. Manual GUI checks (`npm run native:dev`)

Done by the project owner on the Windows 11 main machine. Summary as reported:
**no major problems** in IME, window/DPI behaviour, performance, or the provider
turns. Per-item evidence (recordings, logs, DPI steps tried) was **not
recorded**, so the checklist below is a summary, not a test log. If a regression
shows up later, re-test that item properly.

- [x] IME (Composer, editor, search, terminal)
- [x] Window: drag, maximise, Snap Layouts, mixed DPI
- [x] Performance: `--fixture`, typing latency, long-running memory
- [x] Providers: Claude Code, Codex, Antigravity, `dsh`

### 2.1 Defects and observations from the manual pass

| # | Finding | Kind | Where it goes |
|---|---|---|---|
| U1 | With "apply sidebar opacity to the main window" on, the sidebar opacity is applied twice on the main window, so the main window is always more opaque than the sidebar. Lead: `theme.rs` `shell` alpha plus `pane` 0.28 on top of the window's own glass tint (`window_glass`); the actual layer is not yet confirmed. | App-layer UI bug | Roadmap M3 (task 1 and exit criteria) |
| U2 | Most features added to the Tauri app are not present in GPUI, which the owner found unfamiliar. | Parity gap | Already covered by M4 (feature alignment) |

## 3. Go / No-Go

**Go.** Section 1 shows no framework-level blocker (the failures are test and
app-layer issues, with `large_tsx_analysis` still unexplained), and section 2
found no blocking defect in IME, rendering, or basic interaction. No patch to
`vendor/gpui-pre-windows` has been identified as needed so far. The schedule
stays at the low end of the roadmap's estimate unless the unexplained
`large_tsx_analysis` dead lock turns out to be framework-level.
