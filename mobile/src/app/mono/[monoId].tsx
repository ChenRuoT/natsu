import { UsageLimitCard } from "@/features/sessions/UsageLimitCard";
import {
  Redirect,
  router,
  Stack,
  useIsFocused,
  useLocalSearchParams,
} from "expo-router";
import * as Haptics from "expo-haptics";
import { useCallback, useEffect, useMemo, useRef } from "react";
import { Alert, Text } from "react-native";
import { ConnectionNotice } from "@/features/connection/ConnectionNotice";
import { hasNativeTranscript } from "@/features/connection/nativeLink";

import { PixelMascot } from "@/features/mascots/PixelMascot";
import { useMonoModel } from "@/features/models/useMonoModel";
import { useT } from "@/i18n/i18n";
import { useDrawerActions, useDrawerOpen, useDrawerSwipe } from "@/ui/ScenePager";
import { Timed } from "@/ui/Timed";
import { useConnectionActions, useConnectionState, useMonoTools } from "@/features/connection/ConnectionProvider";
import { rememberPlace } from "@/features/workspace/lastPlace";
import { markMonoSeen, markMonoUnread } from "@/features/workspace/monoSeen";
import { Composer } from "@/features/sessions/Composer";
import { useDraftReply } from "@/features/sessions/composerDrafts";
import { MonoChoose, MonoMessageActions } from "@/features/sessions/MonoCards";
import { MonoMenu } from "@/features/sessions/MonoMenu";
import { useMonoAccent } from "@/features/workspace/monoAccent";
import { AccentOverride, ACCENTS, mix, themedStyles, useAccent, useScheme } from "@/ui/theme";
import { LiquidView } from "@/ui/LiquidView";
import { useNativeHeaderHeight } from "@/ui/useNativeHeaderHeight";
import { latestText } from "@/features/workspace/watchRecovery";
import type { Mono, Turn } from "@/features/workspace/types";
import { ApprovalCard } from "@/features/sessions/ApprovalCard";
import { QuestionCard } from "@/features/sessions/QuestionCard";
import { UnsettledNotice } from "@/features/connection/UnsettledNotice";
import { RequestArrival } from "@/features/sessions/RequestArrival";
import { receiptScope, useUnsettled } from "@/features/connection/receipts";
import { EmptySession } from "@/features/sessions/EmptySession";
import {
  HEADER_HEIGHT,
  SessionContent,
  SessionFrame,
  SessionScreen,
} from "@/features/sessions/SessionScreen";
import { useMonoOnlyLayout } from "@/features/settings/monoOnly";
import { Transcript } from "@/features/sessions/Transcript";
import { NativeTranscript } from "@/features/sessions/NativeTranscript";
import type { TranscriptAgent } from "@/features/sessions/TranscriptTurn";
import {
  monoConversationId,
  useConversation,
  useConversationTurns,
  useWorkspaceActions,
  useWorkspaceMonos,
} from "@/features/workspace/WorkspaceProvider";

// A mono has one long-lived conversation, so its screen is that conversation.
// Monos only, it is pushed over the list as a session is over its project:
// under the stack's native header, with back on the left and its ⋯ on the
// right as native items, and a frame of its own for its composer, so the
// whole screen slides in and out with the push.
export default function MonoRoute() {
  const [monoOnly] = useMonoOnlyLayout();
  return monoOnly ? <PushedMono /> : <MonoScreen monoOnly={false} />;
}

function PushedMono() {
  const headerHeight = useNativeHeaderHeight();
  return (
    <SessionFrame nativeHeaderHeight={headerHeight}>
      <MonoScreen monoOnly />
    </SessionFrame>
  );
}

function MonoScreen({ monoOnly }: { monoOnly: boolean }) {
  const { monoId, expected, owner } = useLocalSearchParams<{ monoId: string; expected?: string; owner?: string }>();
  const { monos } = useWorkspaceMonos();
  const { sendMessage, stop, clearMono } = useWorkspaceActions();
  useDrawerSwipe(!monoOnly);
  const t = useT();
  // Where the app opens next time.
  const { refresh } = useConnectionActions();
  const { connected, pairing } = useConnectionState();
  const desktop = pairing?.desktop.fingerprint;
  const mono = !owner || owner === desktop ? monos.find((m) => m.id === monoId) : undefined;
  const conversationId = mono ? monoConversationId(mono.id) : null;
  const focused = useIsFocused();
  const conversation = useConversation(conversationId, focused || hasNativeTranscript);
  // The older desktop app has no profile, reset or delete for a Mono.
  const tools = useMonoTools();
  const placeId = mono?.id;
  useEffect(() => {
    if (placeId) rememberPlace(desktop, { kind: "mono", id: placeId });
  }, [desktop, placeId]);
  const drawerOpen = useDrawerOpen();
  const keptUnread = useRef(false);
  useEffect(() => {
    if (!focused) keptUnread.current = false;
    else if (hasNativeTranscript && mono && !keptUnread.current) markMonoSeen(desktop, mono);
  }, [focused, desktop, mono]);
  // A poll can reach the drawer long before the transcript. Never consume
  // its unread marker for a cached reply, a hidden page or an older turn.
  const markVisible = useCallback((turns: Turn[]) => {
    if (!mono || !connected || conversation.sync !== "current" || !focused || drawerOpen ||
        keptUnread.current || mono.status === "working") return;
    if (mono.lastMessage && latestText(turns) === mono.lastMessage.trim()) markMonoSeen(desktop, mono);
  }, [mono, connected, conversation.sync, focused, drawerOpen, desktop]);
  // A Mono's message being replied to, quoted over the next one sent.
  const [reply, setReply] = useDraftReply(conversationId);
  const drawer = useDrawerActions();
  const messageActions = useMemo(
    () => ({
      reply: setReply,
      // As Messages: the chat reads as new again, and the list comes up.
      markUnread: () => {
        if (!mono) return;
        keptUnread.current = true;
        markMonoUnread(desktop, mono);
        // Monos only, the list is the one back.
        if (monoOnly) router.back();
        else drawer.open();
      },
    }),
    [desktop, mono, drawer, monoOnly, setReply],
  );
  // Stable, so the memoized turns keep their rows across polls.
  const name = mono?.name ?? "";
  const mascot = mono?.mascot ?? "";
  const color = mono?.color ?? "";
  const agent = useMemo(() => ({ name, mascot, color }), [name, mascot, color]);
  const { model, harness, effort } = useMonoModel(mono);
  // The colour picked for this Mono's chat, over the app's accent.
  const monoAccent = useMonoAccent(mono?.id);
  const scheme = useScheme();
  // Monos only, a chat with no colour picked, here or for the app, is drawn
  // in the Mono's own: as is in the dark, deepened in the light to hold its
  // contrast on the pale background.
  const appAccent = useAccent();
  const ownAccent =
    monoOnly && appAccent === "theme" && /^#[0-9a-f]{6}$/i.test(color)
      ? scheme === "light"
        ? mix(color, "#000000", 0.22)
        : color
      : null;
  const chatAccent = monoAccent === "theme" ? ownAccent : ACCENTS[monoAccent][scheme];
  const scope = receiptScope(desktop ?? "", conversationId ?? "");
  const receipts = useUnsettled(scope);
  const choose = useMemo(() => conversationId ? {
    scope,
    receipts,
    ready: connected && conversation.sync === "current",
    send: (text: string, prompt?: string) => sendMessage(conversationId, text, [], prompt),
  } : null, [conversationId, sendMessage, scope, receipts, connected, conversation.sync]);
  // A reset or delete, then the catalog read again: a deleted Mono's screen
  // leaves for the start once it's gone from there.
  const act = async (run: () => Promise<unknown>) => {
    try {
      await run();
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
      await refresh();
    } catch (reason) {
      Alert.alert(t("app.monoRoute.actFailedTitle"), reason instanceof Error ? reason.message : String(reason));
    }
  };
  if (!mono || !conversationId) return <Redirect href="/" />;

  const openDetails = () =>
    router.push({ pathname: "/mono-profile/[monoId]", params: { monoId: mono.id } });
  // Both clear what can't come back, so each asks first, as the desktop does.
  const confirmReset = () =>
    Alert.alert(
      t("app.monoRoute.resetTitle"),
      t("app.monoRoute.resetMessage", { name: mono.name }),
      [
        { text: t("app.monoRoute.cancel"), style: "cancel" },
        {
          text: t("app.monoRoute.reset"),
          style: "destructive",
          onPress: () => void act(() => clearMono("mono.reset", mono.id)),
        },
      ],
    );
  const confirmDelete = () =>
    Alert.alert(
      t("app.monoRoute.deleteTitle", { name: mono.name }),
      t("app.monoRoute.deleteMessage"),
      [
        { text: t("app.monoRoute.cancel"), style: "cancel" },
        {
          text: t("app.monoRoute.delete"),
          style: "destructive",
          onPress: () => void act(() => clearMono("mono.delete", mono.id)),
        },
      ],
    );
  const transcript = (
    <AccentOverride value={chatAccent}>
      <MonoChoose value={choose}>
        <MonoMessageActions value={messageActions}>
          {hasNativeTranscript
            ? <NativeTranscript key={mono.id} conversationId={conversationId} agent={agent} />
            : <MonoTranscript key={mono.id} conversationId={conversationId} agent={agent} onTailVisible={markVisible} />}
        </MonoMessageActions>
      </MonoChoose>
    </AccentOverride>
  );

  return (
    <Timed id="mono screen">
    <SessionScreen
      pill={{
        icon: <PixelMascot name={mono.mascot} color={mono.color} status={headerStatus(mono)} size={28} />,
        label: mono.name,
        // Its profile: the desktop's details, and its look to edit.
        onPress: tools
          ? () => router.push({ pathname: "/mono-profile/[monoId]", params: { monoId: mono.id } })
          : undefined,
      }}
      // Without them, settings on the right, as on a project.
      action={tools ? undefined : { icon: "settings", label: t("app.monoRoute.settings"), onPress: () => router.push("/settings") }}
      // Its details, a fresh start or deleting it, from ⋯ on the right.
      trailing={
        tools ? (
          <MonoMenu onDetails={openDetails} onReset={confirmReset} onDelete={confirmDelete} />
        ) : undefined
      }
      composer={
        <AccentOverride value={chatAccent}>
          <UnsettledNotice item={conversationId} />
          {expected && !hasNativeTranscript ? (
            <RequestArrival key={conversationId + expected} expected={expected} conversation={conversation} />
          ) : null}
          {conversation.sync === "current" && conversation.approvals.length ? (
            <ApprovalCard conversationId={conversationId} approvals={conversation.approvals} />
          ) : null}
          {conversation.sync === "current" && conversation.question ? (
            <QuestionCard conversationId={conversationId} prompt={conversation.question} />
          ) : null}
          {conversationId && conversation.sync === "current" && conversation.usageLimit ? (
            <UsageLimitCard key={`usage:${conversationId}`} conversationId={conversationId} state={conversation.usageLimit} />
          ) : null}
          <Composer
            key={mono.id}
            draftId={conversationId}
            // One line: the header names the Mono, and its model lives in settings.
            active={focused}
            compact
            context=""
            branch=""
            model={model}
            effort={effort}
            harness={harness}
            onModelPress={() =>
              router.push({
                pathname: "/models",
                params: { projectId: "", sessionId: conversationId },
              })
            }
            busy={conversation.busy}
            onStop={() => stop(conversationId)}
            reply={reply}
            onClearReply={() => setReply(null)}
            onSend={(text, attachments) => {
              // A reply opens with the message it answers, quoted on one line,
              // so the Mono reads it in context and the chat shows it above.
              const quoted = reply?.replace(/\s+/g, " ").trim();
              setReply(null);
              return sendMessage(
                conversationId,
                quoted ? `> ${quoted.length > 280 ? quoted.slice(0, 279) + "…" : quoted}\n\n${text}` : text,
                attachments,
              );
            }}
          />
        </AccentOverride>
      }
    >
      <ConnectionNotice error={conversation.error} sync={conversation.sync} retry={conversation.retry} />
      {monoOnly ? (
        <>
          {/* The stack's native header: back from the stack, the Mono's
              pill for a title, and its ⋯ as a native menu. */}
          <Stack.Screen
            options={{
              headerTitle: () => (
                <MonoTitle mono={mono} onPress={tools ? openDetails : undefined} />
              ),
            }}
          />
          <Stack.Toolbar placement="right">
            {tools ? (
              <Stack.Toolbar.Menu icon="ellipsis" accessibilityLabel={t("app.monoRoute.more")}>
                <Stack.Toolbar.MenuAction icon="info.circle" onPress={openDetails}>
                  {t("app.monoRoute.viewDetails")}
                </Stack.Toolbar.MenuAction>
                <Stack.Toolbar.MenuAction icon="arrow.counterclockwise" onPress={confirmReset}>
                  {t("app.monoRoute.resetConversation")}
                </Stack.Toolbar.MenuAction>
                <Stack.Toolbar.MenuAction icon="trash" destructive onPress={confirmDelete}>
                  {t("app.monoRoute.deleteMono")}
                </Stack.Toolbar.MenuAction>
              </Stack.Toolbar.Menu>
            ) : (
              <Stack.Toolbar.Button
                icon="gearshape"
                accessibilityLabel={t("app.monoRoute.settings")}
                onPress={() => router.push("/settings")}
              />
            )}
          </Stack.Toolbar>
          <SessionContent>{transcript}</SessionContent>
        </>
      ) : (
        // A suggested reply it offers is sent as the user's message.
        transcript
      )}
    </SessionScreen>
    </Timed>
  );
}

/** A Mono's header mascot holds still while it works: its chat shows that,
 *  beside the "Thinking…" line. The bulb still asks for you. */
function headerStatus(mono: Mono) {
  return mono.status === "working" ? "idle" : mono.status;
}

/** A pushed Mono's title: its mascot and name in a glass pill, which opens
 *  its profile. */
function MonoTitle({ mono, onPress }: { mono: Mono; onPress?: () => void }) {
  const styles = useTitleStyles();
  return (
    <LiquidView
      borderRadius={HEADER_HEIGHT / 2}
      style={styles.frame}
      innerStyle={styles.pill}
      onPress={onPress}
      accessibilityLabel={onPress ? mono.name : undefined}
      pressedScale={onPress ? 1.04 : undefined}
    >
      <PixelMascot name={mono.mascot} color={mono.color} status={headerStatus(mono)} size={28} />
      <Text style={styles.label} numberOfLines={1}>
        {mono.name}
      </Text>
    </LiquidView>
  );
}

const useTitleStyles = themedStyles((colors) => ({
  // Kept narrow so a long name truncates rather than spanning the header.
  frame: {
    maxWidth: 220,
  },
  pill: {
    flexDirection: "row",
    alignItems: "center",
    gap: 10,
    minHeight: HEADER_HEIGHT,
    paddingVertical: 6,
    paddingLeft: 12,
    paddingRight: 18,
  },
  label: {
    flexShrink: 1,
    color: colors.content,
    fontSize: 17,
    fontWeight: "600",
  },
}));

/** The mono's turns, read here so a streaming reply re-renders only the transcript. */
function MonoTranscript({
  conversationId,
  agent,
  onTailVisible,
}: {
  conversationId: string;
  agent: TranscriptAgent;
  onTailVisible: (turns: Turn[]) => void;
}) {
  const { turns, hasOlder, loadOlder } = useConversationTurns(conversationId);
  return turns.length > 0 ? (
    <Transcript turns={turns} agent={agent} onTailVisible={onTailVisible} hasOlder={hasOlder} loadOlder={loadOlder} />
  ) : (
    <EmptySession mono={agent} />
  );
}
