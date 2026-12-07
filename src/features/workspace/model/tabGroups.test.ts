import { describe, expect, it } from "vitest";
import type { Tab } from "../../../app/shell/TitleBar";
import {
  applyGroupedReorder,
  insertTabBesideActive,
  loadTabGroupColors,
  loadTabGroupLabels,
  resolveTabGroupColor,
  resolveTabGroupLogo,
  saveTabGroupLabel,
  segmentTabs,
  sharedGroupProject,
} from "./tabGroups";
import { projectKey } from "../../../shared/lib/paths";

function tab(id: string, project: string, groupId?: string): Tab {
  return {
    id,
    project,
    title: "",
    more: [],
    sessionCount: 1,
    harnesses: [],
    busyHarnesses: [],
    files: [],
    ...(groupId ? { groupId } : {}),
  };
}

/** Projects live on the title tab, so callers pass this lookup explicitly. */
function projectOf(tabs: Tab[]) {
  return (id: string) => tabs.find((entry) => entry.id === id)?.project;
}

describe("segmentTabs", () => {
  it("leaves ungrouped tabs as singles even when they share a project", () => {
    const segments = segmentTabs([tab("a", "foo"), tab("b", "foo")]);
    expect(segments.map((segment) => segment.kind)).toEqual(["single", "single"]);
  });

  it("groups contiguous tabs that share a group id, including a single tab", () => {
    const segments = segmentTabs([
      tab("a", "foo", "g1"),
      tab("b", "foo", "g1"),
      tab("c", "bar"),
    ]);
    expect(segments[0]).toMatchObject({
      kind: "group",
      key: "g1",
      project: "foo",
    });
    expect(segments[0].kind === "group" && segments[0].tabs.map((entry) => entry.id)).toEqual([
      "a",
      "b",
    ]);
    expect(segments[1]).toMatchObject({ kind: "single", tab: { id: "c" } });
  });
});

describe("sharedGroupProject", () => {
  it("returns the project when every tab matches", () => {
    expect(sharedGroupProject([tab("a", "foo"), tab("b", "foo")])).toBe("foo");
  });

  it("returns null for mixed or missing projects", () => {
    expect(sharedGroupProject([tab("a", "foo"), tab("b", "bar")])).toBeNull();
    expect(sharedGroupProject([tab("a", "~")])).toBeNull();
  });
});

describe("applyGroupedReorder", () => {
  it("joins an ungrouped tab dropped between two members of the same group", () => {
    const tabs = [
      tab("a", "foo", "g"),
      tab("b", "foo", "g"),
      tab("c", "bar"),
    ];
    const next = applyGroupedReorder(tabs, ["a", "c", "b"], "c");
    expect(next?.map((entry) => [entry.id, entry.groupId])).toEqual([
      ["a", "g"],
      ["c", "g"],
      ["b", "g"],
    ]);
  });

  it("ungroups a tab dragged out of its group", () => {
    const tabs = [
      tab("a", "foo", "g"),
      tab("b", "foo", "g"),
      tab("c", "bar"),
    ];
    const next = applyGroupedReorder(tabs, ["a", "c", "b"], "b");
    expect(next?.map((entry) => [entry.id, entry.groupId ?? null])).toEqual([
      ["a", "g"],
      ["c", null],
      ["b", null],
    ]);
  });

  it("keeps membership when sliding a grouped tab along its own group", () => {
    const tabs = [
      tab("a", "foo", "g"),
      tab("b", "foo", "g"),
      tab("c", "bar"),
    ];
    const next = applyGroupedReorder(tabs, ["b", "a", "c"], "b");
    expect(next?.map((entry) => [entry.id, entry.groupId])).toEqual([
      ["b", "g"],
      ["a", "g"],
      ["c", undefined],
    ]);
  });

  it("does not auto-join when placed beside a group edge", () => {
    const tabs = [
      tab("a", "foo", "g"),
      tab("b", "foo", "g"),
      tab("c", "bar"),
    ];
    const next = applyGroupedReorder(tabs, ["a", "b", "c"], "c");
    expect(next?.map((entry) => [entry.id, entry.groupId ?? null])).toEqual([
      ["a", "g"],
      ["b", "g"],
      ["c", null],
    ]);
  });
});

describe("group membership helpers", () => {

  it("inserts a new tab beside the active tab and inherits its group", () => {
    const tabs = [tab("a", "foo", "g"), tab("b", "bar")];
    const next = insertTabBesideActive(tabs, tab("n", "foo"), "a");
    expect(next.map((entry) => [entry.id, entry.groupId ?? null])).toEqual([
      ["a", "g"],
      ["n", "g"],
      ["b", null],
    ]);
  });

  it("inserts an ungrouped tab after the active ungrouped tab", () => {
    const tabs = [tab("a", "foo"), tab("b", "bar")];
    const next = insertTabBesideActive(tabs, tab("n", "foo"), "a");
    expect(next.map((entry) => [entry.id, entry.groupId ?? null])).toEqual([
      ["a", null],
      ["n", null],
      ["b", null],
    ]);
  });
});

describe("tab group logos", () => {
  it("resolves logo paths by project key", () => {
    const logos = { foo: "/tmp/foo.png" };
    expect(resolveTabGroupLogo("foo", logos)).toBe("/tmp/foo.png");
    expect(resolveTabGroupLogo("bar", logos)).toBeNull();
  });
});

describe("project-scoped grouping", () => {
  const tabs = [
    tab("a", "foo", "g"),
    tab("b", "foo", "g"),
    tab("c", "bar"),
    tab("d", "foo"),
  ];
  const lookup = projectOf(tabs);

  it("slides a foreign tab past a group instead of joining or splitting it", () => {
    // Dragged leftwards into the middle of `g`, so it lands before the group.
    const next = applyGroupedReorder(tabs, ["a", "c", "b", "d"], "c", lookup);
    expect(next?.map((entry) => [entry.id, entry.groupId ?? null])).toEqual([
      ["c", null],
      ["a", "g"],
      ["b", "g"],
      ["d", null],
    ]);
  });

  it("slides a foreign tab out on the far side when dragged rightwards", () => {
    const rightward = [
      tab("c", "bar"),
      tab("a", "foo", "g"),
      tab("b", "foo", "g"),
    ];
    const next = applyGroupedReorder(
      rightward,
      ["a", "c", "b"],
      "c",
      projectOf(rightward),
    );
    expect(next?.map((entry) => [entry.id, entry.groupId ?? null])).toEqual([
      ["a", "g"],
      ["b", "g"],
      ["c", null],
    ]);
  });

  it("still joins a group when the dropped tab shares its project", () => {
    const next = applyGroupedReorder(tabs, ["a", "d", "b", "c"], "d", lookup);
    expect(next?.map((entry) => [entry.id, entry.groupId ?? null])).toEqual([
      ["a", "g"],
      ["d", "g"],
      ["b", "g"],
      ["c", null],
    ]);
  });

  it("does not inherit the active tab's group across projects", () => {
    const next = insertTabBesideActive(tabs, tab("n", "bar"), "a", (id) =>
      id === "n" ? "bar" : lookup(id),
    );
    expect(next.map((entry) => [entry.id, entry.groupId ?? null])).toEqual([
      ["a", "g"],
      ["n", null],
      ["b", "g"],
      ["c", null],
      ["d", null],
    ]);
  });
});

function mockLocalStorage(seed: Record<string, string> = {}) {
  const data = new Map(Object.entries(seed));
  Object.defineProperty(globalThis, "localStorage", {
    value: {
      getItem: (key: string) => data.get(key) ?? null,
      setItem: (key: string, value: string) => {
        data.set(key, value);
      },
      removeItem: (key: string) => {
        data.delete(key);
      },
      clear: () => data.clear(),
      key: (index: number) => [...data.keys()][index] ?? null,
      get length() {
        return data.size;
      },
    },
    configurable: true,
  });
  return data;
}

const FINANCE = "/Users/me/cortex-finance/agentbase";
const CORTEX = "/Users/me/cortex/agentbase";

describe("migrateProjectAppearanceKeys", () => {
  it("moves folder-name entries onto every project that carries the name", () => {
    const store = mockLocalStorage({
      "natsu.recentProjects": JSON.stringify([
        { path: FINANCE, openedAt: 2 },
        { path: CORTEX, openedAt: 1 },
      ]),
      "natsu:tab-group:labels": JSON.stringify({ agentbase: "Agentbase" }),
      "natsu:tab-group:colors": JSON.stringify({ agentbase: "4" }),
    });

    const labels = loadTabGroupLabels();
    expect(labels[projectKey(FINANCE)]).toBe("Agentbase");
    expect(labels[projectKey(CORTEX)]).toBe("Agentbase");
    expect(labels.agentbase).toBeUndefined();
    expect(loadTabGroupColors()[projectKey(CORTEX)]).toBe(4);
    expect(store.get("natsu:tab-group:key-version")).toBe("2");

    // Renaming one afterwards leaves the other alone.
    saveTabGroupLabel(projectKey(CORTEX), "Cortex");
    const after = loadTabGroupLabels();
    expect(after[projectKey(CORTEX)]).toBe("Cortex");
    expect(after[projectKey(FINANCE)]).toBe("Agentbase");
  });

  it("leaves entries for projects it no longer knows about", () => {
    const store = mockLocalStorage({
      "natsu:tab-group:labels": JSON.stringify({ gone: "Gone" }),
    });
    expect(loadTabGroupLabels().gone).toBe("Gone");
    // Unfinished: a later launch must still get the chance to claim it.
    expect(store.get("natsu:tab-group:key-version")).toBeUndefined();
  });

  it("claims an entry once its project is remembered again", () => {
    // Evicted from the 20-slot recents cap, so the first pass cannot match it.
    mockLocalStorage({
      "natsu:tab-group:labels": JSON.stringify({ agentbase: "Finance" }),
    });
    expect(loadTabGroupLabels()[projectKey(FINANCE)]).toBeUndefined();

    // Next launch, with the project reopened.
    mockLocalStorage({
      "natsu.recentProjects": JSON.stringify([{ path: FINANCE, openedAt: 1 }]),
      "natsu:tab-group:labels": JSON.stringify({ agentbase: "Finance" }),
    });
    expect(loadTabGroupLabels()[projectKey(FINANCE)]).toBe("Finance");
  });

  it("keeps Windows checkouts that differ only in case together", () => {
    mockLocalStorage({
      "natsu.recentProjects": JSON.stringify([
        { path: "C:\\Users\\me\\cortex\\Agentbase", openedAt: 1 },
      ]),
      "natsu:tab-group:labels": JSON.stringify({ Agentbase: "Finance" }),
    });
    const labels = loadTabGroupLabels();
    expect(labels[projectKey("C:/Users/me/cortex/agentbase")]).toBe("Finance");
  });
});

describe("resolveTabGroupColor", () => {
  it("falls back to the folder-name hash so existing rails keep their color", () => {
    expect(resolveTabGroupColor(projectKey(FINANCE), {}, {}, "agentbase")).toBe(
      resolveTabGroupColor("agentbase", {}, {}, "agentbase"),
    );
  });
});
