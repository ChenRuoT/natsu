import { expect, it } from "vitest";
import { drawerRows, projectUnread } from "@/features/workspace/drawerRows";
import type { Project, Mono, SessionSummary } from "@/features/workspace/types";

const projects = [
  {id:"a",name:"Alpha",unreadSessions:3}, {id:"b",name:"Beta",unreadSessions:0,busy:true},
] as Project[];
const roster = [
  {id:"m",name:"Alpha M",status:"needs-you",waiting:"approval"},
  {id:"n",name:"Beta M",status:"working"},
] as Mono[];
const sessions = [
  {id:"aa",projectId:"a",busy:true}, {id:"bb",projectId:"b",busy:true,waiting:"question"},
] as SessionSummary[];

for (const scope of ["both","projects","monos"] as const) {
  for (const filter of ["all","working","unread"] as const) {
    for (const query of [""," ALPHA ","beta","nothing"]) {
      it(`filters ${scope}, ${filter} with query '${query}'`, () => {
        const result = drawerRows(projects,roster,sessions,new Set(["m"]),scope,filter,query,true);
        const alpha = !query || query === " ALPHA ";
        const beta = !query || query === "beta";
        const expectedProjects = [alpha && "a",beta && filter === "all" && "b"].filter(Boolean);
        const expectedMonos = [alpha && filter !== "working" && "m",beta && filter !== "unread" && "n"].filter(Boolean);
        expect(result.listedProjects.map(p=>p.id)).toEqual(scope === "monos" ? [] : expectedProjects);
        expect(result.listedMonos.map(m=>m.id)).toEqual(scope === "projects" ? [] : expectedMonos);
        if (query === "nothing") expect(result.empty).toBe("search");
      });
    }
  }
}

it("distinguishes unavailable data, no configuration and an unsupported project", () => {
  for (const count of [undefined,-1,NaN,1.5,Infinity]) expect(projectUnread({unreadSessions:count} as Project)).toBeUndefined();
  const filtered = (projects:Project[], connected=true) =>
    drawerRows(projects,[],[],new Set(),"projects","unread","",connected);
  expect(filtered([],false).empty).toBe("unavailable");
  expect(filtered([]).empty).toBe("none");
  expect(filtered([{name:"Old"} as Project]).empty).toBe("unsupported");
  expect(filtered([projects[1]]).empty).toBe("read");
  expect(filtered([...projects,{name:"Old"} as Project]).unsupported).toBe(true);
});
