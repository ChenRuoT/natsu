//! modeCommands.tsx's inline icon, tinted command name and first-line spacing.
//! The editor keeps the original `/command` bytes for clipboard, IME and edits.
use super::*;

// A 1.5-em blank replaces the slash when shaping. Its byte mapping is shared by
// hit testing, selection, caret movement and IME geometry; wrapped lines retain
// the full field width rather than inheriting a separate prefix column.
const ICON_SLOT: &str = "\u{2003}\u{2002}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Draft,
    Plan,
    Operator,
    Orchestrator,
    Swarm,
}
impl Command {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name {
            "draft" => Some(Self::Draft),
            "plan" => Some(Self::Plan),
            "operator" => Some(Self::Operator),
            "orchestrator" => Some(Self::Orchestrator),
            "swarm" => Some(Self::Swarm),
            _ => None,
        }
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Plan => "plan",
            Self::Operator => "operator",
            Self::Orchestrator => "orchestrator",
            Self::Swarm => "swarm",
        }
    }
    pub(crate) fn icon(self) -> &'static str {
        match self {
            Self::Draft => "circle-dashed-hi",
            Self::Plan => "ai-idea",
            Self::Operator => "cursor-magic",
            Self::Orchestrator => "share",
            Self::Swarm => "swarm",
        }
    }
    pub(crate) fn color(self) -> Hsla {
        if self == Self::Draft {
            return crate::theme::content(0.6);
        }
        let dark = crate::theme::content(1.).l > 0.5;
        let mut color: Hsla = rgb(match (self, dark) {
            (Self::Draft, _) => unreachable!(),
            (Self::Plan, true) => 0xfff085,
            (Self::Plan, false) => 0xa65f00,
            (Self::Operator, true) => 0xb8e6fe,
            (Self::Operator, false) => 0x0069a8,
            (Self::Orchestrator, true) => 0xf6cfff,
            (Self::Orchestrator, false) => 0xa800b7,
            // modeCommands.tsx: green-200 on dark, green-700 on light.
            (Self::Swarm, true) => 0xb9f8cf,
            (Self::Swarm, false) => 0x008236,
        })
        .into();
        if dark {
            color.a = 0.9;
        }
        color
    }
    pub(crate) fn leading(text: &str) -> Option<Self> {
        let token = text.strip_prefix('/')?.split(char::is_whitespace).next()?;
        Self::from_name(token)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CommandScope {
    #[default]
    Local,
    Remote,
    Mono,
}

impl CommandScope {
    pub(crate) fn from_session(is_mono: bool, is_remote: bool) -> Self {
        if is_mono {
            Self::Mono
        } else if is_remote {
            Self::Remote
        } else {
            Self::Local
        }
    }

    pub(crate) fn allows(self, command: Command) -> bool {
        match self {
            Self::Local => true,
            Self::Remote => matches!(command, Command::Draft | Command::Plan),
            Self::Mono => matches!(command, Command::Draft),
        }
    }

    pub(crate) fn allows_name(self, name: &str) -> bool {
        Command::from_name(name).is_none_or(|command| self.allows(command))
    }

    pub(crate) fn unavailable_reason(self, command: Command) -> Option<&'static str> {
        if self.allows(command) {
            return None;
        }
        match self {
            Self::Local => None,
            Self::Remote => Some(tr("This mode is not available on remote projects.")),
            Self::Mono => Some(tr("This mode is not available in Mono chats.")),
        }
    }
}

pub(crate) struct CommandRemoved(pub &'static str);
impl EventEmitter<CommandRemoved> for Input {}

#[derive(Clone, Copy)]
pub(super) struct CommandLayout {
    pub mode: Command,
    /// Actual `/command` replaces one byte; a retained selected mode is virtual.
    source_prefix: usize,
    display_prefix: usize,
}
impl CommandLayout {
    pub fn to_display(self, at: usize) -> usize {
        if self.source_prefix == 0 {
            at + self.display_prefix
        } else if at == 0 {
            0
        } else {
            at + ICON_SLOT.len() - 1
        }
    }
    pub fn to_source(self, at: usize) -> usize {
        if self.source_prefix == 0 {
            at.saturating_sub(self.display_prefix)
        } else if at == 0 {
            0
        } else {
            at.saturating_sub(ICON_SLOT.len() - 1).max(1)
        }
    }
    pub fn name_range(self) -> Range<usize> {
        ICON_SLOT.len()..ICON_SLOT.len() + self.mode.name().len()
    }
    pub fn icon_range(self) -> Range<usize> {
        0..ICON_SLOT.len()
    }
}

impl Input {
    /// The compact composer in BtwSheet; Enter sends and Shift+Enter adds a line.
    pub(crate) fn side_question(cx: &mut Context<Self>) -> Self {
        let mut input = Self::new(cx);
        input.label = super::LocalizedText::Key("By-the-way question");
        input.placeholder = super::LocalizedText::Key("Ask a side question…");
        // `rows={1}`: the side composer has no workspace bar under it.
        input.min_height = 22.;
        input.height = 22.;
        input
    }

    pub(crate) fn enable_inline_commands(&mut self, cx: &mut Context<Self>) {
        self.inline_commands = true;
        cx.notify();
    }
    pub(crate) fn set_command_scope(&mut self, scope: CommandScope, cx: &mut Context<Self>) {
        if self.command_scope != scope {
            self.command_scope = scope;
            if self
                .selected_command
                .is_some_and(|mode| !scope.allows(mode))
            {
                self.selected_command = None;
            }
            cx.notify();
        }
    }
    pub(super) fn active_leading_command(&self) -> Option<Command> {
        Command::leading(&self.content).filter(|mode| self.command_scope.allows(*mode))
    }
    pub(crate) fn selected_command(&mut self, mode: Option<Command>, cx: &mut Context<Self>) {
        let mode = mode.filter(|mode| self.command_scope.allows(*mode));
        if self.selected_command != mode {
            self.selected_command = mode;
            cx.notify();
        }
    }
    pub(crate) fn has_message_text(&self) -> bool {
        let body = self
            .active_leading_command()
            .map_or(self.content.as_ref(), |mode| {
                &self.content[mode.name().len() + 1..]
            });
        !body.trim().is_empty()
    }
    pub(super) fn command_layout(&self) -> Option<CommandLayout> {
        if !self.inline_commands || self.single_line || self.code.is_some() {
            return None;
        }
        if let Some(mode) = self.active_leading_command() {
            Some(CommandLayout {
                mode,
                source_prefix: 1,
                display_prefix: ICON_SLOT.len(),
            })
        } else {
            self.selected_command
                .filter(|mode| self.command_scope.allows(*mode))
                .map(|mode| CommandLayout {
                    mode,
                    source_prefix: 0,
                    display_prefix: ICON_SLOT.len() + mode.name().len() + 1,
                })
        }
    }
    pub(super) fn display_text(&self) -> (SharedString, DisplayLayout) {
        if self.secret && !self.content.is_empty() {
            // Preserve byte positions used by the native selection handler.
            return (
                "*".repeat(self.content.len()).into(),
                DisplayLayout::default(),
            );
        }
        let text = if self.content.is_empty() {
            self.placeholder()
        } else {
            self.content.clone()
        };
        let layout = self.display_layout();
        let display = match layout.command {
            Some(command) if command.source_prefix == 1 => {
                format!("{ICON_SLOT}{}", &text[1..]).into()
            }
            Some(command) => format!("{ICON_SLOT}{} {text}", command.mode.name()).into(),
            None => text,
        };
        (layout.apply(display), layout)
    }
    pub(super) fn command_removed(&self, previous: Option<Command>, cx: &mut Context<Self>) {
        if let Some(mode) = previous
            && self.active_leading_command() != Some(mode)
        {
            cx.emit(CommandRemoved(mode.name()));
        }
    }
}
