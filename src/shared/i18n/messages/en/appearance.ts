export const appearance = {
  "settings.language.title": "Language",
  "settings.language.description":
    "Choose the language used across the Natsu interface.",
  "settings.language.label": "Interface language",
  "settings.language.rowDescription":
    "Applies immediately. Screens that are not translated yet stay in English.",

  "settings.theme.title": "Theme",
  "settings.theme.descriptionInset":
    "Each workspace theme has its own dark and light palette.",
  "settings.theme.descriptionClassic":
    "Dark and light share the same tint, so the color settings below apply to both.",
  "settings.theme.description": "System follows the OS appearance.",
  "settings.theme.system": "System",
  "settings.theme.dark": "Dark",
  "settings.theme.light": "Light",

  "settings.appearance.workspaceTheme.label": "Workspace theme",
  "settings.appearance.workspaceTheme.description":
    "Colors for the inset workspace's shell, card, text and accent. Each theme has a dark and a light palette.",
  "settings.appearance.transparentWindow.label": "Transparent window",
  "settings.appearance.transparentWindow.descriptionLinux":
    "The window stays opaque on Linux.",
  "settings.appearance.transparentWindow.descriptionLightMode":
    "Light mode keeps the window opaque. Your dark-mode choice is remembered.",
  "settings.appearance.transparentWindow.description":
    "Show the desktop through the window. Turn off to keep the window opaque.",
  "settings.appearance.accentColor.label": "Accent color",
  "settings.appearance.accentColor.description":
    "Used for the composer send button and your message bubbles.",
  "settings.appearance.accentColor.swatch.default": "Default",
  "settings.appearance.accentColor.swatch.blue": "Blue",
  "settings.appearance.accentColor.swatch.violet": "Violet",
  "settings.appearance.accentColor.swatch.pink": "Pink",
  "settings.appearance.accentColor.swatch.red": "Red",
  "settings.appearance.accentColor.swatch.orange": "Orange",
  "settings.appearance.accentColor.swatch.green": "Green",
  "settings.appearance.diffColors.label": "Diff colors",
  "settings.appearance.diffColors.description":
    "Colors for added and removed lines. Colorblind and High contrast use blue and orange instead of green and red; High contrast adds stronger tints and text.",
  "settings.appearance.diffColors.default": "Default",
  "settings.appearance.diffColors.colorblind": "Colorblind",
  "settings.appearance.diffColors.highContrast": "High contrast",
  "settings.appearance.color.title": "Color",
  "settings.appearance.color.description":
    "Hue and saturation tint every surface. Lightness only moves the dark theme.",
  "settings.appearance.hue.label": "Hue",
  "settings.appearance.hue.description":
    "Base hue for accents and tinted surfaces.",
  "settings.appearance.saturation.label": "Saturation",
  "settings.appearance.saturation.description":
    "How strongly the hue tints the interface. Zero keeps it neutral.",
  "settings.appearance.darkLightness.label": "Dark-mode lightness",
  "settings.appearance.darkLightness.descriptionLightMode":
    "This only affects dark mode. Your dark-mode value is preserved.",
  "settings.appearance.darkLightness.description":
    "Base brightness of the dark theme. Lower values are darker; zero is true black.",
  "settings.appearance.translucency.title": "Translucency",
  "settings.appearance.translucency.descriptionLightMode":
    "Light mode always uses an opaque window, so these are off. Your dark-mode values are preserved.",
  "settings.appearance.translucency.description":
    "How much of the desktop shows through Natsu. Blur costs more to composite the higher it goes.",
  "settings.appearance.sidebarOpacity.label": "Sidebar opacity",
  "settings.appearance.sidebarOpacity.description":
    "Applies to the project rail and the other glass panes.",
  "settings.appearance.blur.label": "Blur radius",
  "settings.appearance.blur.description": "Background blur behind the window.",
  "settings.appearance.mainPaneGlass.label": "Main pane glass",
  "settings.appearance.mainPaneGlass.description":
    "Extend the translucent treatment to the main pane behind sessions and editors.",
  "settings.appearance.layout.title": "Layout",
  "settings.appearance.layout.label": "Layout",
  "settings.appearance.layout.description":
    "Classic keeps everything in one sidebar. Focused adds a project switcher, workspace tabs and a right panel.",
  "settings.appearance.layout.classic": "Classic",
  "settings.appearance.layout.focused": "Focused",
  "settings.appearance.projectRail.label": "Collapsed project rail",
  "settings.appearance.projectRail.description":
    "Keep project navigation available as a compact icon rail, or hide the rail completely.",
  "settings.appearance.projectRail.compact": "Icon rail",
  "settings.appearance.projectRail.hidden": "Hidden",
  "settings.appearance.uiFont.label": "Interface font",
  "settings.appearance.uiFont.description": "Set the font for the interface and conversation text.",
  "settings.appearance.uiFont.system": "System",
  "settings.appearance.uiFont.sans": "Sans serif",
  "settings.appearance.uiFont.serif": "Serif",
  "settings.appearance.uiScale.label": "Interface scale",
  "settings.appearance.uiScale.description":
    "Zoom the whole interface. You can also use Ctrl+=, Ctrl+-, and Ctrl+0 (Cmd on macOS).",
  "settings.appearance.excludedFiles.label": "Show excluded files",
  "settings.appearance.excludedFiles.description":
    "Show files and folders Git excludes, such as build output and dependencies, in the explorer.",
  "settings.appearance.chatBackground.title": "Chat background",
  "settings.appearance.chatBackground.description":
    "An image behind your chat panes. It stays on this device.",
  "settings.appearance.chatBackground.preview":
    "Empty chat preview at {percent}%",
  "settings.appearance.chatBackground.choose": "Choose an image",
  "settings.appearance.chatBackground.change": "Change",
  "settings.appearance.chatBackground.remove": "Remove",
  "settings.appearance.chatBackground.effect.label": "Background effect",
  "settings.appearance.chatBackground.scope.label": "Show on",
  "settings.appearance.chatBackground.scope.description":
    "Empty sessions only, or every conversation.",
  "settings.appearance.chatBackground.scope.ariaLabel": "Show background on",
  "settings.appearance.chatBackground.scope.empty": "Empty only",
  "settings.appearance.chatBackground.scope.all": "All sessions",
  "settings.appearance.chatBackground.emptyVisibility.label":
    "Empty chat visibility",
  "settings.appearance.chatBackground.emptyVisibility.description":
    "Background strength before a chat has messages.",
  "settings.appearance.chatBackground.emptyVisibility.sliderLabel":
    "Empty chat background visibility",
  "settings.appearance.chatBackground.sessionVisibility.label":
    "Session visibility",
  "settings.appearance.chatBackground.sessionVisibility.description":
    "Background strength once the conversation has messages.",
  "settings.appearance.chatBackground.sessionVisibility.sliderLabel":
    "Session background visibility",
  "settings.appearance.backgroundEffect.none.label": "None",
  "settings.appearance.backgroundEffect.none.description":
    "Shows the original artwork.",
  "settings.appearance.backgroundEffect.dither.label": "Dither",
  "settings.appearance.backgroundEffect.dither.description":
    "Rebuilds the artwork with a dithered color palette.",
  "settings.appearance.backgroundEffect.ascii.label": "ASCII",
  "settings.appearance.backgroundEffect.ascii.description":
    "Recreates the artwork with colored characters on black.",
  "settings.appearance.backgroundEffect.halftone.label": "Halftone",
  "settings.appearance.backgroundEffect.halftone.description":
    "Recreates the artwork with colored print dots on black.",
  "settings.appearance.backgroundEffect.scanlines.label": "Scanlines",
  "settings.appearance.backgroundEffect.scanlines.description":
    "Adds a pronounced horizontal display-line texture.",
  "settings.appearance.backgroundEffect.gradientBlur.label": "Haze",
  "settings.appearance.backgroundEffect.gradientBlur.description":
    "Blurs and fades the artwork into the background below.",
  "settings.appearance.workspaceTheme.name.harbor": "Harbor",
  "settings.appearance.workspaceTheme.name.moss": "Moss",
  "settings.appearance.workspaceTheme.name.ember": "Ember",
  "settings.appearance.workspaceTheme.name.orchid": "Orchid",
  "settings.appearance.workspaceTheme.name.tidepool": "Tidepool",
  "settings.appearance.workspaceTheme.name.dune": "Dune",
  "settings.appearance.workspaceTheme.name.rosewood": "Rosewood",
  "settings.appearance.workspaceTheme.name.glacier": "Glacier",
  "settings.appearance.workspaceTheme.name.arcade": "Arcade",
  "settings.appearance.workspaceTheme.name.ink": "Ink",
} as const;
