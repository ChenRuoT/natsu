# Natsu UI in the GPUI desktop

The [component index](https://github.com/ChenRuoT/natsu-ui/blob/v0.5.4/docs/components.md) and [gallery](https://github.com/ChenRuoT/natsu-ui/tree/v0.5.4/examples/gallery) match the revision pinned in [Cargo.toml](../../crates/natsu-gpui/Cargo.toml). Change the revision and the desktop lockfile together. Run `cargo tree --locked -i gpui-pre` from `crates/natsu-gpui` to check that the app and controls use the same patched GPUI. The host owns the backend. Enable `glass` with the current renderer. Liquid refraction needs a separate backend review and optical tests.

## Where to make changes

- [ui.rs](../../crates/natsu-gpui/src/ui.rs) maps the current host palette, font and transparency settings to Natsu UI. For each glass group, subtract the coverage of the window and pane with `Veil::total`. A card cannot make its parent clearer. Avoid adding a second background to a group.
- [Appearance](../../crates/natsu-gpui/src/settings/pages/appearance.rs) demonstrates translated labels, persisted values and controls. [Settings bindings](../../crates/natsu-gpui/src/settings/kit.rs) connect search targets, preferences and the pinned preview. Other pages use the shared group, switch, segmented and select helpers in [widgets.rs](../../crates/natsu-gpui/src/settings/widgets.rs).
- [First launch](../../crates/natsu-gpui/src/onboarding.rs) uses the same option mapping, notices and footer buttons. Its garden, import flow, scale steps and rich project and Agent rows stay with the host. Keep one click target per checkable row.
- Text boxes use `ui::field`. It draws the library's frame around the host's own editor, with an optional icon, an error state and a disabled state. The host editor keeps its undo, IME and spelling behavior.
- Buttons come from `secondary_button`, `primary_button` and `icon_action` in [widgets.rs](../../crates/natsu-gpui/src/settings/widgets.rs), or from the button helpers in [modal.rs](../../crates/natsu-gpui/src/modal.rs). They return the library's `Button`, so callers add icons, a shorter visible label or a busy text themselves. Folded parts of a page use `Disclosure`.
- [Modal surfaces](../../crates/natsu-gpui/src/modal.rs) share a Natsu UI panel with popovers and in-app notifications. The host owns placement, focus, cancellation, menu subtrees and notification lifetimes. Canvas-only readouts retain their own paint path.
- Everything that floats goes through `natsu_ui::float`, by way of `popover` or `modal::window_overlay`. A popover opened inside another overlay is then in front of it whatever their priorities are, and a press on it does not dismiss the outer one. Do not use `gpui::deferred` for a menu, dialog or notification. Its strength is the Overlay opacity preference, separate from the window and the cards. It applies in light and dark themes. Give such a card its shadow with `natsu_ui::cast`, because `.shadow()` also paints under the glass, and do not put a second tinted box inside it.
- Keep rich or long option lists with the host when they need custom icons, truncation or an unlisted saved value. Model selection, nested menus and notification actions still have application-specific behavior. Discuss missing control variants before expanding the library.

## Manual acceptance

Use an isolated profile and sample projects. Check the following with English and Simplified Chinese labels.

1. Change language, font and theme during setup. Navigate back, continue, pause the garden and verify that busy controls cannot dispatch twice.
2. Open Appearance in a narrow and a wide window. Check the pinned preview, restore defaults, restart and verify saved values. Try 30% sidebar and 50% card opacity, then lower the card below the window. Check light mode, solid mode and reduced motion.
3. In Settings, test search, keyboard selection, an unlisted model and a long project name. Escape should dismiss a list before closing Settings.
4. In Connections, open and close every folded part with the mouse and with the keyboard. Add an account, a skill and an MCP server, and check that an invalid field is marked and a busy button cannot be pressed twice. Pick a mute date with the arrow keys.
5. Exercise nested menus at window edges, cancellation of destructive prompts and dismissal of an in-app notification. Check keyboard focus returns to the opener.
