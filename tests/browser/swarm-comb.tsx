import { useState } from "react";
import { createRoot } from "react-dom/client";
import { AgentTranscript } from "../../src/features/sessions/ui/AgentTranscript";
import type { Block } from "../../src/features/sessions/model/session";
import {
  saveTranscriptAnchor,
  saveTranscriptLayout,
} from "../../src/features/settings/model/appearance";
import "../../src/styles/index.css";

// ?theme=light and ?layout=full show the other theme and the document layout.
const params = new URLSearchParams(location.search);
document.documentElement.classList.toggle(
  "theme-light",
  params.get("theme") === "light",
);
saveTranscriptAnchor(false);
saveTranscriptLayout(params.get("layout") === "full" ? "full" : "chat");

const LONG =
  "Split the parser into a lexer, a grammar and an error reporter. Keep the public API as it is, move the fixtures next to the module that owns them, and have someone read every change against the spec before anything is merged.";

const TURNS: {
  intent: NonNullable<Block["intent"]>;
  text: string;
  caption: string;
}[] = [
  { intent: "swarm", text: "Type the API", caption: "Swarm, a short prompt" },
  {
    intent: "swarm",
    text: "Split the parser into a lexer, a grammar and an error reporter",
    caption: "Swarm, one full line",
  },
  { intent: "swarm", text: LONG, caption: "Swarm, several lines" },
  {
    intent: "orchestrate",
    text: "Split the parser into a lexer, a grammar and an error reporter",
    caption: "Orchestrator, for comparison",
  },
];

/** Every send is a new turn, so its burst plays again. */
function turns(run: number): Block[] {
  const startedAt = Date.now();
  return TURNS.flatMap(({ intent, text, caption }, index): Block[] => [
    { id: `${intent}-${index}-${run}`, role: "user", text, intent, startedAt },
    { id: `reply-${index}-${run}`, role: "assistant", text: caption },
  ]);
}

function Fixture() {
  const [run, setRun] = useState(0);
  const [blocks, setBlocks] = useState(() => turns(0));
  return (
    <div className="flex h-full min-h-0 flex-col bg-background-base text-content">
      <div className="flex shrink-0 items-center gap-3 border-b border-stroke px-4 py-2 font-sans text-xs text-content-secondary">
        <button
          type="button"
          className="rounded-md bg-content px-2.5 py-1 font-medium text-background-base hover:bg-content/80"
          onClick={() => {
            setRun(run + 1);
            setBlocks(turns(run + 1));
          }}
        >
          Replay
        </button>
        <span>The burst plays once on a turn sent moments ago.</span>
      </div>
      <div className="min-h-0 flex-1">
        <AgentTranscript blocks={blocks} initialTurns={TURNS.length} />
      </div>
    </div>
  );
}

createRoot(document.getElementById("root")!).render(<Fixture />);
