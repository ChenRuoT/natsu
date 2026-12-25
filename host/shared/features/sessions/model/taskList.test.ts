import { describe, expect, it } from "vitest";
import {
  isTaskListToolName,
  normalizeTaskListStatus,
  taskListFromToolInput,
} from "./taskList";

describe("task lists", () => {
  it("normalizes provider status spellings", () => {
    expect(normalizeTaskListStatus("inProgress")).toBe("in_progress");
    expect(normalizeTaskListStatus("in_progress")).toBe("in_progress");
    expect(normalizeTaskListStatus("done")).toBe("completed");
    expect(normalizeTaskListStatus("skipped")).toBe("cancelled");
    expect(normalizeTaskListStatus("unknown")).toBe("pending");
  });

  it("normalizes todo-write tools from different harnesses", () => {
    expect(isTaskListToolName("TodoWrite")).toBe(true);
    expect(isTaskListToolName("update_todos")).toBe(true);
    expect(isTaskListToolName("edit")).toBe(false);
    expect(
      taskListFromToolInput("todowrite", {
        todos: [
          { id: "inspect", content: "Inspect", status: "completed" },
          { id: 2, activeForm: "Implementing", status: "inProgress" },
          { text: "Verify", status: "pending" },
        ],
      }),
    ).toEqual([
      { id: "inspect", text: "Inspect", status: "completed" },
      { id: "2", text: "Implementing", status: "in_progress" },
      { text: "Verify", status: "pending" },
    ]);
    expect(taskListFromToolInput("edit", { todos: [] })).toBeNull();
  });
});
