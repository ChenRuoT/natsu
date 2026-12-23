import "../../src/styles/index.css";
import { useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { Modal } from "../../src/shared/ui/Modal";
import { Popover } from "../../src/shared/ui/Popover";

function Fixture() {
  const [open, setOpen] = useState(false);
  const [minimalOpen, setMinimalOpen] = useState(false);
  const [popoverOpen, setPopoverOpen] = useState(false);
  const popoverAnchor = useRef<HTMLButtonElement>(null);

  return (
    <main className="flex min-h-screen flex-col items-start gap-4 p-8 text-content">
      <h1 className="text-lg font-semibold">Modal Focus Trap Verification</h1>
      <div className="flex gap-3">
        <button
          type="button"
          data-open-standard
          onClick={() => setOpen(true)}
          className="rounded-md border border-content/15 bg-content/8 px-3 py-1.5 text-sm hover:bg-content/15"
        >
          Open standard modal
        </button>
        <button
          type="button"
          data-open-minimal
          onClick={() => setMinimalOpen(true)}
          className="rounded-md border border-content/15 bg-content/8 px-3 py-1.5 text-sm hover:bg-content/15"
        >
          Open minimal modal
        </button>
        <button
          type="button"
          data-background-action
          className="rounded-md border border-content/15 bg-content/5 px-3 py-1.5 text-sm"
        >
          Background button
        </button>
      </div>

      {open ? (
        <Modal
          title="Standard Modal"
          description="Verify Tab wrapping, inert isolation, and child popovers."
          size="sm"
          onClose={() => {
            setPopoverOpen(false);
            setOpen(false);
          }}
        >
          <div className="flex flex-col gap-3 px-4 pb-4 pt-3">
            <input
              type="text"
              aria-label="Modal input"
              placeholder="Type here..."
              className="h-8 rounded-md border border-content/15 bg-content/5 px-2.5 text-sm text-content outline-none focus:ring-2 focus:ring-accent"
            />
            <div className="flex items-center justify-between gap-2">
              <button
                ref={popoverAnchor}
                type="button"
                data-open-popover
                onClick={() => setPopoverOpen((prev) => !prev)}
                className="rounded-md border border-content/15 bg-content/8 px-3 py-1.5 text-xs hover:bg-content/15"
              >
                Toggle popover
              </button>
              <button
                type="button"
                data-confirm-action
                onClick={() => setOpen(false)}
                className="rounded-md bg-selection px-3 py-1.5 text-xs font-medium"
              >
                Confirm
              </button>
            </div>
            {popoverOpen ? (
              <Popover
                anchor={popoverAnchor}
                side="bottom"
                align="start"
                width={200}
                className="p-2"
                onDismiss={() => setPopoverOpen(false)}
              >
                <div className="flex flex-col gap-1">
                  <button
                    type="button"
                    data-popover-item="first"
                    className="rounded px-2 py-1 text-left text-xs hover:bg-content/10"
                  >
                    Popover option 1
                  </button>
                  <button
                    type="button"
                    data-popover-item="second"
                    className="rounded px-2 py-1 text-left text-xs hover:bg-content/10"
                  >
                    Popover option 2
                  </button>
                </div>
              </Popover>
            ) : null}
          </div>
        </Modal>
      ) : null}

      {minimalOpen ? (
        <Modal
          title="Minimal Modal"
          minimalHeader
          hideClose
          size="sm"
          onClose={() => setMinimalOpen(false)}
        >
          <div className="flex flex-col gap-3 p-5">
            <p className="text-sm font-medium">Minimal header &amp; no close button</p>
            <div className="flex justify-end gap-2">
              <button
                type="button"
                data-minimal-first
                onClick={() => setMinimalOpen(false)}
                className="rounded-md border border-content/15 px-3 py-1.5 text-xs"
              >
                First action
              </button>
              <button
                type="button"
                data-minimal-last
                onClick={() => setMinimalOpen(false)}
                className="rounded-md bg-selection px-3 py-1.5 text-xs font-medium"
              >
                Last action
              </button>
            </div>
          </div>
        </Modal>
      ) : null}
    </main>
  );
}

createRoot(document.getElementById("root")!).render(<Fixture />);
