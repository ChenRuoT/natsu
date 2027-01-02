import { ChoiceMenu } from "@/ui/ChoiceMenu";
import { Button, Host, HStack, Menu, Spacer } from "@expo/ui/swift-ui";
import { useNavigation } from "expo-router";
import { accessibilityLabel, contentShape, frame, shapes } from "@expo/ui/swift-ui/modifiers";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { Alert, Platform, Image, Pressable, ScrollView, StyleSheet, Text, TextInput, View } from "react-native";
import Animated, {
  Easing,
  FadeIn,
  FadeOut,
  interpolate,
  useAnimatedStyle,
  useSharedValue,
  withTiming,
} from "react-native-reanimated";

import { PulsingDot, useOffline } from "@/features/connection/ConnectionNotice";
import type { Harness } from "@/features/workspace/types";
import { FileTypeIcon } from "@/features/files/FileTypeIcon";
import { t as tNow, useT, type MessageKey } from "@/i18n/i18n";
import { Icon, type IconName } from "@/ui/Icon";
import { LiquidView } from "@/ui/LiquidView";
import { useAnnounceStatus } from "@/ui/StatusAnnouncement";
import { themedStyles, useColors, useScheme } from "@/ui/theme";

import {
  isImage,
  MAX_ATTACHMENTS,
  merge,
  pasteImage,
  pickFiles,
  pickPhotos,
  watchClipboardImage,
  type Attachment,
} from "./attachments";
import { DictationBar } from "./DictationBar";
import { useComposerDraft } from "./composerDrafts";
import { canDictate, insertDictation } from "./dictation";
import { TypingPostureFocus } from "./TypingPostureFocus";
import { ProviderLogo } from "./ProviderLogo";
import { COMPOSER_INPUT_ID } from "./SessionScreen";

export const COMPOSER_PLACEHOLDER_KEY = "sessions.composer.placeholder" satisfies MessageKey;
/** Mid-turn the desktop steers with the message or queues it, as its setting says. */
const BUSY_PLACEHOLDER_KEY = "sessions.composer.busyPlaceholder" satisfies MessageKey;
const OFFLINE_PLACEHOLDER_KEY = "sessions.composer.offlinePlaceholder" satisfies MessageKey;

const BUTTON = 36;
/** Gap between the round buttons and the composer's edge. */
const EDGE = 7;
/** Gap between Stop and Send when both share the trailing slot. */
const TRAILING_GAP = 8;
const COLLAPSED = BUTTON + EDGE * 2;
const RADIUS = COLLAPSED / 2;
/** Expanded layout: context row on top, buttons and model along the bottom. */
const TOP_ROW = 46;
/** The card's top edge above the field when there is no context to show. */
const TOP_BARE = 12;
/** The attachments' strip, under the context row as on the desktop. */
const THUMB = 48;
const STRIP = THUMB + 10;
/** The message being replied to, as an outlined pill above the field. */
const REPLY_ROW = 44;
const BOTTOM_ROW = BUTTON + EDGE * 2;
const INPUT_LINE = 22;
const INPUT_MIN = 64;
/** A compact field's least height once it has its own row: two lines. */
const INPUT_MIN_COMPACT = 60;
const INPUT_MAX = 160;
/** Inset from the screen edges: roomier as a pill, wider as a card. */
const MARGIN_COLLAPSED = 20;
const MARGIN_EXPANDED = 12;
const MORPH = { duration: 280, easing: Easing.out(Easing.cubic) };
const DICTATION_FADE = { duration: 180, easing: Easing.out(Easing.cubic) };

/**
 * The prompt field. At rest it's a single glass pill: add, the field and the
 * mic. Focused (or holding a draft) it grows into a card with the project and
 * branch on top and the model along the bottom.
 * One progress value drives the morph, and the TextInput stays the same
 * element throughout so focus and the keyboard are never interrupted. A React
 * Native TextInput, so keyboard-controller can track it (it matches `nativeID`).
 * While the desktop can't be reached, or the session's latest error stands,
 * the field gives way to a line saying so and nothing can be sent; a draft
 * waits under it.
 */
export function Composer({
  context,
  draftId,
  branch,
  model,
  effort,
  harness,
  onSend,
  busy = false,
  onStop,
  onModelPress,
  workspace,
  notice,
  active = true,
  compact = false,
  reply,
  onClearReply,
}: {
  /** Only the visible route may focus its composer in response to folding. */
  active?: boolean;
  /** Where this runs: the project, or the mono. */
  context: string;
  /** Existing conversation, scoped to the active paired workspace. */
  draftId?: string;
  branch: string;
  model: string;
  /** The model's effort, shown dimmer after its name as on desktop. */
  effort?: string;
  harness?: Harness;
  onSend: (text: string, attachments: Attachment[]) => void | Promise<void>;
  busy?: boolean;
  onStop?: () => Promise<void>;
  /** Opens the model sheet. */
  onModelPress?: () => void;
  /** Where it works, shown in place of the context and branch. */
  workspace?: ReactNode;
  /** The session's latest error, in place of the field until tapped away. */
  notice?: { text: string; dismiss: () => void } | null;
  /**
   * One line, as a Mono's chat has it: no model or context, and the pill
   * stays a pill until the draft outgrows it. Then the field takes its own
   * row above add and send.
   */
  compact?: boolean;
  /** A Mono's message being replied to, shown over the field until sent or cleared. */
  reply?: string | null;
  onClearReply?: () => void;
}) {
  const scheme = useScheme();
  const colors = useColors();
  const styles = useStyles();
  const t = useT();
  const offline = useOffline();
  // Losing the desktop holds back only what needs it, Send and Stop; the
  // person can keep writing. An error waits until it's back.
  const blocked = !offline && !!notice;
  const input = useRef<TextInput>(null);
  const { draft: { text, sending, attachments }, channel } = useComposerDraft(draftId);
  const setText = (value: string) => channel.update({ text: value });
  const [inputHeight, setInputHeight] = useState(INPUT_MIN);
  const [measuredTopRow, setMeasuredTopRow] = useState(TOP_ROW);
  const [measuredReplyRow, setMeasuredReplyRow] = useState(REPLY_ROW);
  const [dictating, setDictating] = useState(false);
  // A copied screenshot or photo: the add menu offers to paste it, as
  // React Native's field pastes only text.
  const [clipboardImage, setClipboardImage] = useState(false);
  useEffect(() => watchClipboardImage(setClipboardImage), []);
  // Where dictated words go: the cursor, or the selection they replace.
  const selection = useRef({ start: 0, end: 0 });
  const hasMessage = text.trim().length > 0 || attachments.length > 0;
  const canSend = hasMessage && !sending;
  const showStop = busy && !!onStop;
  // Android has no native transcriber. Leave Send in place while idle and
  // while a draft is composed; keep Stop beside Send whenever the turn is busy.
  const showSend = canSend || (Platform.OS === "android" && (hasMessage || !showStop));
  const dualTrailing = showSend && showStop;
  const trailingInset = EDGE + (dualTrailing ? BUTTON * 2 + TRAILING_GAP : BUTTON) + 8;
  const [guardStop, setGuardStop] = useState(false);
  const stopTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(stopTimer.current), []);
  // A draft, in words or files, keeps the card open.
  const hasText = text.length > 0 || attachments.length > 0;
  // A compact draft past the pill's one line, measured at the pill's width so
  // the wider row it moves to can't fold it straight back.
  const [lineHeight, setLineHeight] = useState(INPUT_LINE);
  const [wraps, setWraps] = useState(false);
  const opens = compact ? wraps || attachments.length > 0 || !!reply : hasText || !!reply;

  // Focus lives on the UI thread rather than in React state. The keyboard
  // starts moving as the field focuses, and a React commit in that same frame
  // makes Reanimated skip the KeyboardStickyView animation on iOS (new arch),
  // so the composer jumps up before the keyboard arrives. Typing commits, but
  // by then the keyboard is up. See "Missing animations on iOS" in the
  // keyboard-controller KeyboardStickyView docs.
  const focused = useSharedValue(false);
  const progress = useSharedValue(0);
  const morph = (expand: boolean) => progress.set(withTiming(expand ? 1 : 0, MORPH));
  useEffect(() => {
    if (opens) progress.set(withTiming(1, MORPH));
    else if (compact || !focused.get()) progress.set(withTiming(0, MORPH));
  }, [opens, compact, focused, progress]);

  // Picking a message to reply to is ready to type the reply.
  useEffect(() => {
    if (reply) input.current?.focus();
  }, [reply]);

  // Lets go of the keyboard as the screen starts to leave, or as another
  // covers it. A popped screen is unmounted without ever losing focus, and
  // the native back button pops before JS hears of it, so this goes on the
  // transition's start, while the field is still on screen. Left focused, the
  // keyboard outlives the chat: the list behind rides it up, and the next
  // chat's field can't take focus until it is left and entered again.
  const navigation = useNavigation();
  useEffect(() => {
    const letGo = () => input.current?.blur();
    const offStart = navigation.addListener(
      "transitionStart" as never,
      (event: { data?: { closing?: boolean } }) => {
        if (event.data?.closing) letGo();
      },
    );
    const offBlur = navigation.addListener("blur", letGo);
    return () => {
      offStart();
      offBlur();
    };
  }, [navigation]);

  // Lets go of the keyboard as the field gives way.
  useEffect(() => {
    if (blocked) input.current?.blur();
  }, [blocked]);
  useAnnounceStatus(blocked && notice ? notice.text : null, {
    hasLiveRegion: true,
  });

  const [stripHeight, setStripHeight] = useState(STRIP);
  const [modelHeight, setModelHeight] = useState(BUTTON);
  const [dictationHeight, setDictationHeight] = useState(BUTTON);
  const bottomRow = Math.max(BOTTOM_ROW, (dictating ? dictationHeight : compact ? BUTTON : modelHeight) + EDGE * 2);
  const strip = attachments.length > 0 ? stripHeight : 0;
  const replyRow = reply ? measuredReplyRow : 0;
  // A Mono's chat has no project or branch to name; the card closes up.
  const hasTopRow = !compact && !!(workspace || context || branch);
  const topRow = hasTopRow ? measuredTopRow : TOP_BARE;
  // A compact card keeps the pill's inset, so the pill's line measures true.
  const marginExpanded = compact ? MARGIN_COLLAPSED : MARGIN_EXPANDED;
  const restingHeight = dictating ? bottomRow : COLLAPSED + Math.max(0, lineHeight - INPUT_LINE);
  const expandedHeight = topRow + replyRow + strip + inputHeight + bottomRow;

  const containerStyle = useAnimatedStyle(() => ({
    height: interpolate(progress.get(), [0, 1], [restingHeight, expandedHeight]),
    marginHorizontal: interpolate(progress.get(), [0, 1], [MARGIN_COLLAPSED, marginExpanded]),
  }));
  // The field slides from between the pill's buttons to its own band in the card.
  const inputStyle = useAnimatedStyle(() => {
    const p = progress.get();
    return {
      left: interpolate(p, [0, 1], [EDGE + BUTTON + 8, 18]),
      right: interpolate(p, [0, 1], [trailingInset, 18]),
      top: interpolate(p, [0, 1], [EDGE - 1, topRow + replyRow + strip]),
      bottom: interpolate(p, [0, 1], [EDGE, bottomRow]),
    };
  });
  // Dictation takes over the bottom row: its buttons, and the pill's field.
  const dictation = useSharedValue(0);
  // Android still hit-tests transparent views. These absolute rows overlap the
  // collapsed input, so only their children may receive touches once the card
  // has finished opening. Keep this on the UI thread with the morph (no focus
  // state/React commit that would interrupt the iOS keyboard animation).
  // The reply and attachment strips are only mounted while expanded.
  // Give their buttons a stable Android touch target throughout the morph.
  const stripVisibility = useAnimatedStyle(() => ({
    opacity: interpolate(progress.get(), [0.35, 1], [0, 1], "clamp") * (1 - dictation.get()),
  }));
  const expandedOnly = useAnimatedStyle(() => ({
    opacity:
      interpolate(progress.get(), [0.35, 1], [0, 1], "clamp") * (1 - dictation.get()),
    ...(Platform.OS === "android" ? {
      pointerEvents: progress.get() === 1 && dictation.get() === 0
        ? "box-none" as const
        : "none" as const,
    } : {}),
  }));
  useEffect(() => {
    dictation.set(withTiming(dictating ? 1 : 0, DICTATION_FADE));
  }, [dictating, dictation]);
  const undictated = useAnimatedStyle(() => ({
    opacity: 1 - dictation.get(),
    ...(Platform.OS === "android" ? {
      pointerEvents: dictation.get() === 0 && !blocked ? "auto" as const : "none" as const,
    } : {}),
  }));
  const fieldShown = useAnimatedStyle(() => ({
    opacity: 1 - dictation.get() * (1 - progress.get()),
  }));

  const dictate = () => {
    if (!canDictate()) {
      Alert.alert(tNow("sessions.composer.dictationUnavailableTitle"), tNow("sessions.composer.dictationUnavailableMessage"));
      return;
    }
    // The keyboard makes way; a draft keeps the card open above the recording.
    input.current?.blur();
    setDictating(true);
  };
  const endDictation = (words: string | null) => {
    setDictating(false);
    if (!words) return;
    const next = insertDictation(channel.read().text, words, selection.current);
    selection.current = { start: next.cursor, end: next.cursor };
    setText(next.text);
  };

  const attach = async (pick: (room: number) => Promise<Attachment[]>) => {
    const limit = () =>
      Alert.alert(
        tNow("sessions.composer.attachmentLimitTitle"),
        tNow("sessions.composer.attachmentLimitMessage", { max: MAX_ATTACHMENTS }),
      );
    const room = MAX_ATTACHMENTS - channel.read().attachments.length;
    if (room <= 0) return limit();
    const operation = channel.begin();
    try {
      const picked = await pick(room);
      if (!operation.current() || !picked.length) return;
      // Into what's held now, which another pick may have added to meanwhile;
      // merged outside the update so its size error lands in the catch.
      const current = channel.read().attachments;
      const next = merge(current, picked);
      channel.update({ attachments: next });
      if (next.length < current.length + picked.length) limit();
      // Ready to say what they're for.
      input.current?.focus();
    } catch (reason) {
      if (operation.current())
        Alert.alert(tNow("sessions.composer.couldNotAttach"), reason instanceof Error ? reason.message : String(reason));
    } finally {
      operation.finish();
    }
  };

  // Clears and folds back to the pill at once; the draft comes back if the
  // desktop never takes it. A Mono's chat keeps the keyboard up for the next
  // message, as a messaging app; a session's card lets go of it.
  const send = async () => {
    // The draft stays put until the desktop can take it.
    const original = channel.read();
    const message = original.text.trim();
    const files = original.attachments;
    if (blocked || offline || original.sending || (!message && !files.length)) return;
    const operation = channel.begin();
    if (Platform.OS === "android") {
      // A double tap on Send must not stop the very turn it just started.
      // Keep Stop usable even if the receipt is delayed for many seconds.
      clearTimeout(stopTimer.current);
      setGuardStop(true);
      stopTimer.current = setTimeout(() => setGuardStop(false), 350);
    }
    channel.update({ sending: true, text: "", attachments: [] });
    morph(false);
    if (!compact) {
      focused.set(false);
      input.current?.blur();
    }
    try {
      await onSend(message, files);
    } catch (reason) {
      if (!operation.current()) return;
      // A new draft may already exist, even in a reopened conversation. Never
      // merge the failed message's attachments or text into a separate draft.
      const current = channel.read();
      const hasNewReply = current.reply !== null && current.reply !== original.reply;
      const hasNewDraft =
        current.text.length > 0 || current.attachments.length > 0 || hasNewReply;
      const why = reason instanceof Error ? reason.message : String(reason);
      if (!hasNewDraft) {
        channel.update({
          text: message,
          attachments: files,
          reply: original.reply,
        });
        Alert.alert(tNow("sessions.composer.messageNotSentTitle"), why);
      } else {
        Alert.alert(
          tNow("sessions.composer.messageNotSentTitle"),
          tNow("sessions.composer.messageNotSentKeepOrRestore", { why }),
          [
            {
              text: tNow("sessions.composer.keepCurrentDraft"),
              style: "cancel",
            },
            {
              text: tNow("sessions.composer.restoreFailedMessage"),
              onPress: () => {
                if (!operation.current()) return;
                channel.update({
                  text: message,
                  attachments: files,
                  reply: original.reply,
                });
              },
            },
          ],
        );
      }
    } finally {
      if (operation.current()) channel.update({ sending: false });
      operation.finish();
    }
  };

  return (
    <Animated.View style={containerStyle}>
      <TypingPostureFocus
        enabled={active && !blocked && !dictating && !sending}
        onEnterTypingPosture={() => input.current?.focus()}
      />
      <LiquidView fill row={false} borderRadius={RADIUS} style={StyleSheet.absoluteFill}>
        <View />
      </LiquidView>

      {hasTopRow ? (
        <Animated.View
          style={[styles.contextRow, expandedOnly]}
          onLayout={(event) => {
            const next = Math.max(TOP_ROW, Math.ceil(event.nativeEvent.layout.height) + 16);
            setMeasuredTopRow((prev) => (prev === next ? prev : next));
          }}
        >
          <View style={styles.picker}>
            {workspace ?? (
              <Text style={styles.context} numberOfLines={1}>
                {context} <Text style={styles.branch}>{branch}</Text>
              </Text>
            )}
          </View>
        </Animated.View>
      ) : null}

      {reply ? (
        <Animated.View
          pointerEvents={dictating ? "none" : "auto"}
          style={[styles.reply, { top: topRow - 2 }, stripVisibility]}
          onLayout={(event) => {
            const next = Math.max(REPLY_ROW, Math.ceil(event.nativeEvent.layout.height) + 8);
            setMeasuredReplyRow((prev) => (prev === next ? prev : next));
          }}
        >
          <Text style={styles.replyText} numberOfLines={1}>
            {reply.replace(/\s+/g, " ").trim()}
          </Text>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={t("sessions.composer.cancelReply")}
            hitSlop={10}
            onPress={onClearReply}
          >
            <Icon name="close" size={16} color={colors.muted} />
          </Pressable>
        </Animated.View>
      ) : null}

      {attachments.length > 0 ? (
        <Animated.View
          pointerEvents={dictating ? "none" : "auto"}
          collapsable={false}
          style={[styles.strip, { top: topRow + replyRow }, stripVisibility]}
        >
          <ScrollView
            horizontal
            onContentSizeChange={(_, height) => setStripHeight(Math.max(STRIP, Math.ceil(height)))}
            showsHorizontalScrollIndicator={false}
            keyboardShouldPersistTaps="handled"
            contentContainerStyle={styles.stripContent}
          >
            {attachments.map((attachment) => (
              <AttachmentChip
                key={attachment.id}
                attachment={attachment}
                onRemove={() =>
                  channel.update({ attachments: channel.read().attachments.filter((item) => item.id !== attachment.id) })
                }
              />
            ))}
          </ScrollView>
        </Animated.View>
      ) : null}

      <Animated.View style={[styles.inputSlot, inputStyle, fieldShown]}>
        <TextInput
          ref={input}
          nativeID={COMPOSER_INPUT_ID}
          value={text}
          editable={!dictating && !blocked}
          onChangeText={setText}
          onSelectionChange={(event) => {
            selection.current = event.nativeEvent.selection;
          }}
          onFocus={() => {
            focused.set(true);
            if (!compact) morph(true);
          }}
          onBlur={() => {
            focused.set(false);
            if (!opens) morph(false);
          }}
          onContentSizeChange={(event) =>
            setInputHeight(
              Math.min(
                INPUT_MAX,
                Math.max(compact ? INPUT_MIN_COMPACT : INPUT_MIN, event.nativeEvent.contentSize.height + 12),
              ),
            )
          }
          placeholder={t(
            offline
              ? OFFLINE_PLACEHOLDER_KEY
              : busy
                ? BUSY_PLACEHOLDER_KEY
                : COMPOSER_PLACEHOLDER_KEY,
          )}
          placeholderTextColor={colors.muted}
          multiline
          keyboardAppearance={scheme}
          cursorColor={colors.accent}
          selectionColor={colors.accent}
          style={[styles.input, blocked && styles.hidden]}
        />
        {blocked && notice ? (
          <Animated.View
            key="error"
            entering={FadeIn.duration(DICTATION_FADE.duration)}
            exiting={FadeOut.duration(DICTATION_FADE.duration)}
            style={StyleSheet.absoluteFill}
          >
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={t("sessions.composer.errorLabel", { text: notice.text })}
              accessibilityHint={t("sessions.composer.errorHint")}
              accessibilityLiveRegion="assertive"
              onPress={notice.dismiss}
              style={({ pressed }) => [styles.status, pressed && styles.pressed]}
            >
              <Text style={[styles.statusLabel, styles.errorLabel]} numberOfLines={1}>
                {notice.text}
              </Text>
              <Icon name="close" size={14} color={colors.muted} />
            </Pressable>
          </Animated.View>
        ) : null}
      </Animated.View>

      {/* Bottom row, shared by both layouts: the buttons stay put as the card grows. */}
      <Animated.View
        pointerEvents={blocked ? "none" : "auto"}
        style={[styles.button, styles.leading, undictated, blocked && styles.disabled]}
      >
        <AddMenu
          onPaste={clipboardImage ? () => void attach(pasteImage) : undefined}
          onPhotos={() => void attach(pickPhotos)}
          onFiles={() => void attach(pickFiles)}
        />
      </Animated.View>

      {/* Measure one scaled line at rest. Compact drafts also need to detect wrapping. */}
      <Text
        aria-hidden
        pointerEvents="none"
        style={[styles.input, styles.measure, { right: trailingInset }]}
        onTextLayout={({ nativeEvent: { lines } }) => {
          setLineHeight(Math.ceil(lines[0]?.height ?? INPUT_LINE));
          if (compact) setWraps(lines.length > 1);
        }}
      >
        {(compact && text) || " "}
      </Text>

      {compact ? null : (
      <Animated.View
        style={[styles.modelChip, { right: trailingInset }, expandedOnly]}
        onLayout={({ nativeEvent }) => setModelHeight(Math.ceil(nativeEvent.layout.height))}
      >
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={
            effort
              ? t("sessions.composer.modelLabelEffort", { model: model || t("sessions.composer.desktopDefault"), effort })
              : t("sessions.composer.modelLabel", { model: model || t("sessions.composer.desktopDefault") })
          }
          accessibilityHint={t("sessions.composer.modelHint")}
          onPress={onModelPress}
          style={({ pressed }) => [styles.modelPill, pressed && styles.pressed]}
        >
          {harness ? <ProviderLogo harness={harness} size={16} color={colors.content} /> : null}
          <Text style={styles.model} numberOfLines={1}>
            {model || t("sessions.composer.desktopDefault")}
            {effort ? <Text style={styles.effort}> {effort}</Text> : null}
          </Text>
          <Icon name="chevronDown" size={14} color={colors.muted} />
        </Pressable>
      </Animated.View>
      )}

      <Animated.View
        pointerEvents={blocked ? "none" : "auto"}
        style={[styles.button, styles.trailing, undictated, blocked && styles.disabled]}
      >
        {/* Keep Stop reachable alongside Send while a turn is running. */}
        {showStop ? (
          <RoundButton
            label={t("sessions.composer.stop")}
            onPress={() => {
              void onStop!().catch((reason) =>
                Alert.alert(tNow("sessions.composer.couldNotStop"), String(reason)),
              );
            }}
            primary
            disabled={offline || guardStop}
          >
            <View style={styles.stop} />
          </RoundButton>
        ) : null}
        {showSend ? (
          <View>
            <RoundButton
              icon="send"
              label={t("sessions.composer.send")}
              hint={offline && canSend ? t("sessions.composer.sendOfflineHint") : undefined}
              onPress={() => void send()}
              primary
              disabled={!canSend || offline}
            />
            {offline && canSend ? (
              <View pointerEvents="none" style={styles.sendStatus}>
                <PulsingDot />
              </View>
            ) : null}
          </View>
        ) : !showStop ? (
          <RoundButton icon="mic" label={t("sessions.composer.dictate")} onPress={dictate} />
        ) : null}
      </Animated.View>

      {dictating ? (
        <Animated.View
          entering={FadeIn.duration(DICTATION_FADE.duration)}
          exiting={FadeOut.duration(DICTATION_FADE.duration)}
          style={styles.dictation}
          onLayout={({ nativeEvent }) => setDictationHeight(Math.ceil(nativeEvent.layout.height))}
        >
          <DictationBar onClose={endDictation} />
        </Animated.View>
      ) : null}
    </Animated.View>
  );
}

/**
 * The add button: a native menu to attach photos or files, or the
 * clipboard's image when it holds one. The menu lies
 * over the button, its label an invisible box of the button's size, as in
 * SessionFilterMenu.
 */
function AddMenu({
  onPaste,
  onPhotos,
  onFiles,
}: {
  onPaste?: () => void;
  onPhotos: () => void;
  onFiles: () => void;
}) {
  const styles = useStyles();
  const colors = useColors();
  const t = useT();
  if (Platform.OS === "android") return (
    <ChoiceMenu label={t("sessions.composer.addMenu")} actions={[
      ...(onPaste ? [{ label: t("sessions.composer.pasteImage"), icon: "copy" as const, onPress: onPaste }] : []),
      { label: t("sessions.composer.photoLibrary"), icon: "image", onPress: onPhotos },
      { label: t("sessions.composer.files"), icon: "folder", onPress: onFiles },
    ]}>
      <View style={styles.round}><Icon name="add" size={18} color={colors.content} /></View>
    </ChoiceMenu>
  );
  return (
    <View>
      <View style={styles.round}>
        <Icon name="add" size={18} color={colors.content} />
      </View>
      <Host style={StyleSheet.absoluteFill}>
        <Menu
          modifiers={[accessibilityLabel(t("sessions.composer.addMenu"))]}
          label={
            <HStack
              modifiers={[
                frame({ width: BUTTON, height: BUTTON }),
                contentShape(shapes.circle()),
              ]}
            >
              <Spacer />
            </HStack>
          }
        >
          {onPaste ? (
            <Button label={t("sessions.composer.pasteImage")} systemImage="doc.on.clipboard" onPress={onPaste} />
) : null}
          <Button label={t("sessions.composer.photoLibrary")} systemImage="photo.on.rectangle" onPress={onPhotos} />
          <Button label={t("sessions.composer.files")} systemImage="folder" onPress={onFiles} />
        </Menu>
      </Host>
    </View>
  );
}

/** A held attachment: a photo's thumbnail, or a file's icon and name. */
function AttachmentChip({
  attachment,
  onRemove,
}: {
  attachment: Attachment;
  onRemove: () => void;
}) {
  const styles = useStyles();
  const colors = useColors();
  const t = useT();
  const image = isImage(attachment);
  return (
    <View collapsable={false} style={image ? styles.thumb : styles.fileChip}>
      {image ? (
        <Image
          source={{ uri: attachment.uri }}
          style={styles.thumbImage}
          resizeMode="cover"
          accessible
          accessibilityRole="image"
          accessibilityLabel={t("sessions.composer.imageAttachment", { name: attachment.name })}
        />
      ) : (
        <>
          <FileTypeIcon name={attachment.name} isDir={false} size={20} />
          <Text style={styles.fileName} numberOfLines={1}>
            {attachment.name}
          </Text>
        </>
      )}
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={t("sessions.composer.removeAttachment", { name: attachment.name })}
        hitSlop={8}
        onPress={onRemove}
        style={({ pressed }) => [styles.remove, pressed && styles.pressed]}
      >
        <Icon name="close" size={10} color={colors.content} />
      </Pressable>
    </View>
  );
}

function RoundButton({
  icon,
  label,
  hint,
  onPress,
  primary = false,
  disabled = false,
  children,
}: {
  icon?: IconName;
  label: string;
  hint?: string;
  onPress?: () => void;
  primary?: boolean;
  disabled?: boolean;
  children?: ReactNode;
}) {
  const colors = useColors();
  const styles = useStyles();
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={label}
      accessibilityHint={hint}
      accessibilityState={{ disabled }}
      disabled={disabled}
      hitSlop={4}
      onPress={onPress}
      style={({ pressed }) => [
        styles.round,
        primary && styles.roundPrimary,
        pressed && styles.pressed,
        disabled && styles.disabled,
      ]}
    >
      {children ??
        (icon ? (
          <Icon name={icon} size={18} color={primary ? colors.inverse : colors.content} />
        ) : null)}
    </Pressable>
  );
}

const useStyles = themedStyles((colors) => ({
  stop: {
    width: 12,
    height: 12,
    borderRadius: 3,
    backgroundColor: colors.inverse,
  },
  contextRow: {
    position: "absolute",
    top: 12,
    left: 14,
    right: 14,
    flexDirection: "row",
  },
  picker: {
    flexShrink: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    minHeight: 30,
    paddingHorizontal: 6,
  },
  context: {
    flexShrink: 1,
    color: colors.content,
    fontSize: 15,
    fontWeight: "500",
  },
  branch: {
    color: colors.muted,
    fontWeight: "400",
  },
  inputSlot: {
    position: "absolute",
  },
  reply: {
    position: "absolute",
    left: 12,
    right: 12,
    minHeight: REPLY_ROW - 8,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    paddingLeft: 16,
    paddingRight: 14,
    borderRadius: (REPLY_ROW - 8) / 2,
    borderCurve: "continuous",
    borderWidth: StyleSheet.hairlineWidth * 2,
    borderColor: colors.stroke,
  },
  replyText: {
    flex: 1,
    color: colors.muted,
    fontSize: 15,
  },
  strip: {
    position: "absolute",
    // The animated input is a later sibling. Keep it from intercepting
    // presses on the overlaid remove buttons on Android.
    zIndex: Platform.OS === "android" ? 1 : undefined,
    left: 0,
    right: 0,
    minHeight: STRIP,
  },
  stripContent: {
    alignItems: "center",
    gap: 8,
    paddingHorizontal: 16,
  },
  thumb: {
    width: THUMB,
    // allow-fixed-height: only image attachments use this square thumbnail.
    height: THUMB,
  },
  thumbImage: {
    width: THUMB,
    height: THUMB,
    borderRadius: 10,
    backgroundColor: colors.fill,
  },
  fileChip: {
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    minHeight: THUMB,
    maxWidth: 180,
    paddingLeft: 10,
    paddingRight: Platform.OS === "android" ? 28 : 14,
    borderRadius: 10,
    backgroundColor: colors.fill,
  },
  fileName: {
    flexShrink: 1,
    color: colors.content,
    fontSize: 13,
  },
  // Over the chip's top-right corner, as the desktop's.
  remove: {
    position: "absolute",
    top: -5,
    right: -5,
    width: 18,
    height: 18,
    borderRadius: 9,
    // On Android only the area inside the parent can be tapped.
    ...(Platform.OS === "android"
      ? { top: 0, right: 0, width: 24, height: 24, borderRadius: 12 }
      : {}),
    alignItems: "center",
    justifyContent: "center",
    backgroundColor: colors.surfaceRaised,
  },
  input: {
    flex: 1,
    paddingTop: 8,
    paddingBottom: 8,
    color: colors.content,
    fontSize: 17,
    lineHeight: INPUT_LINE,
    textAlignVertical: "top",
  },
  measure: {
    position: "absolute",
    top: 0,
    left: EDGE + BUTTON + 8,
    right: EDGE + BUTTON + 8,
    flex: 0,
    opacity: 0,
  },
  button: {
    position: "absolute",
    bottom: EDGE,
  },
  leading: {
    left: EDGE,
  },
  trailing: {
    right: EDGE,
    flexDirection: "row",
    alignItems: "center",
    gap: TRAILING_GAP,
  },
  // Over the bottom row, edge to edge between the pill's ends.
  dictation: {
    position: "absolute",
    left: EDGE,
    right: EDGE,
    bottom: EDGE,
    minHeight: BUTTON,
  },
  modelChip: {
    position: "absolute",
    bottom: EDGE,
    left: EDGE + BUTTON + 8,
    right: EDGE + BUTTON + 8,
    flexDirection: "row",
  },
  // Shaped like the round buttons beside it: their height, tint and full rounding.
  modelPill: {
    flexShrink: 1,
    flexDirection: "row",
    alignItems: "center",
    gap: 6,
    minHeight: BUTTON,
    paddingHorizontal: 12,
    borderRadius: BUTTON / 2,
    backgroundColor: colors.fill,
  },
  model: {
    flexShrink: 1,
    color: colors.content,
    fontSize: 15,
    fontWeight: "500",
  },
  effort: {
    color: colors.muted,
    fontWeight: "400",
  },
  round: {
    width: BUTTON,
    height: BUTTON,
    borderRadius: BUTTON / 2,
    alignItems: "center",
    justifyContent: "center",
    backgroundColor: colors.fill,
  },
  roundPrimary: {
    backgroundColor: colors.inverseSurface,
  },
  pressed: {
    opacity: 0.6,
  },
  // In the field's place while nothing can be sent.
  status: {
    ...StyleSheet.absoluteFill,
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
  },
  statusLabel: {
    flexShrink: 1,
    color: colors.muted,
    fontSize: 15,
  },
  errorLabel: {
    flex: 1,
    color: colors.deletions,
  },
  hidden: {
    opacity: 0,
  },
  sendStatus: {
    position: "absolute",
    top: 0,
    right: 0,
  },
  disabled: {
    opacity: 0.4,
  },
}));
