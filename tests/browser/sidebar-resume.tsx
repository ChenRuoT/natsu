import { createRoot } from "react-dom/client";
import { useState } from "react";
import { SessionCard } from "../../src/app/shell/Sidebar";
import {
  orchestrator,
  type OrchestrationRun,
} from "../../src/features/orchestration/model/orchestration";
import type { SessionSummary } from "../../src/features/sessions/data/sessionStore";
import "../../src/styles/index.css";

const session: SessionSummary = {
  id: "lead",
  cwd: "/demo",
  harness: "codex",
  model: "codex:test",
  runtimeMode: "supervised",
  title: "Paused orchestration",
  createdAt: 1,
  updatedAt: 1,
  orchestration: { status: "paused", live: true, tasks: [] },
};
const runs: OrchestrationRun[] = [
  {
    version: 2,
    status: "paused",
    leadId: session.id,
    cwd: session.cwd,
    tasks: [],
    board: [],
    cli: "natsu",
    maxWorkers: 2,
    allowedHarnesses: ["codex"],
    requests: {},
    continuations: 0,
  },
];
orchestrator.snapshot = () => runs;
function Fixture() {
  const [resumes, setResumes] = useState(0);
  const [selections, setSelections] = useState(0);
  orchestrator.start = async () => {
    setResumes((n) => n + 1);
  };
  return (
    <>
      <SessionCard
        session={session}
        isActive
        isSelected
        busy={false}
        done={false}
        linkedUpdate={false}
        needsApproval={false}
        now={1}
        onSelect={() => setSelections((n) => n + 1)}
        onListDrop={() => {}}
      />
      <output>
        {resumes} resumes, {selections} selections
      </output>
    </>
  );
}
createRoot(document.getElementById("root")!).render(<Fixture />);
