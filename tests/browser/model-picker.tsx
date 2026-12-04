import { StrictMode, useState } from "react";
import { createRoot } from "react-dom/client";
import { ModelPicker } from "../../src/features/sessions/ui/ModelPicker";
import type { HarnessId } from "../../src/features/sessions/model/session";
import "../../src/styles/index.css";

// The real picker in a composer toolbar pinned to the bottom of the window,
// which is where an open conversation leaves it. `?top=1` floats it near the
// top like an empty session's centred composer.
const params = new URLSearchParams(location.search);
const floating = params.has("top");
// Grok's catalog entry carries an effort setting, so the menu gets an Effort
// row above Model like the Claude and Codex pickers do.
const withEffort = params.has("effort");

function Fixture() {
  const [harness, setHarness] = useState<HarnessId>(withEffort ? "grok" : "claude");
  const [model, setModel] = useState(withEffort ? "grok:grok-4.6" : "claude-sonnet-5-5");
  const [values, setValues] = useState<Record<string, string>>({});
  return (
    <div
      className="flex h-screen items-start text-content"
      style={{ alignItems: floating ? "flex-start" : "flex-end" }}
    >
      <div className="flex gap-1 p-3">
        <ModelPicker
          harness={harness}
          model={model}
          values={values}
          onChange={(nextHarness, nextModel) => {
            setHarness(nextHarness);
            setModel(nextModel);
          }}
          onSettingsChange={setValues}
        />
      </div>
    </div>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Fixture />
  </StrictMode>,
);
