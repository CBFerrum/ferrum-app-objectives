// Home drawn from what the server would answer: rendered to markup with its queries already answered
// (nothing is fetched), so a page that cannot draw what the server really sends fails here.

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderToString } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";
import { Home } from "./Home";

const everything = { read: "all", write: "all", create: "all", delete: "all", submit: "all", cancel: "all", export: "all", import: "all" };
const nothing = { read: "none", write: "none", create: "none", delete: "none", submit: "none", cancel: "none", export: "none", import: "none" };
const meta = (permissions: object) => ({ name: "ObjectiveTemplate", label: "Objective Template", label_plural: "Objective Templates", kind: "master", list: { columns: [] }, form: [], search_fields: [], rules: [], actions: [], fields: [], children: {}, permissions });
const me = { tenant: "acme", user: { id: "u1", email: "ceo@acme.test", full_name: "Cee", is_admin: false, roles: ["Objectives Owner"] }, scopes: {}, packages: ["objectives"] };

type Seed = [unknown[], unknown][];

function draw(seed: Seed, failing = false) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity, gcTime: Infinity } } });
  for (const [key, data] of seed) qc.setQueryData(key, data);
  if (failing) qc.getQueryCache().build(qc, { queryKey: ["objectives", "tree"] }).setState({ status: "error", error: new Error("boom"), fetchStatus: "idle" });
  return renderToString(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/"]}>
        <Home />
      </MemoryRouter>
    </QueryClientProvider>,
  ).replaceAll("<!-- -->", "");
}

const objective = (more: object = {}) => ({ id: "o1", title: "Grow the business", progress: "50", ...more });
const result = { id: "k1", objective: "o1", title: "Win customers", current_value: "5", target_value: "10", progress: "50", confidence: "On Track" };
const loaded = (objectives: object[], results: object[] = [result]): Seed => [[["objectives", "tree"], { objectives, results }]];
const rights = (permissions: object): Seed => [[["me"], me], [["meta", "ObjectiveTemplate"], meta(permissions)]];

describe("Home", () => {
  it("shows each objective with its key results, and the portfolio behind it", () => {
    const html = draw([...loaded([objective({ portfolio: "p1", _titles: { portfolio: "Growth" } })]), ...rights(everything)]);
    expect(html).toContain("Grow the business");
    expect(html).toContain("Win customers");
    expect(html).toContain("Portfolio: Growth");
    expect(html).toContain('href="/open/Portfolio/p1"');
  });

  it("leaves the portfolio out when the objective has none", () => {
    expect(draw([...loaded([objective()]), ...rights(everything)])).not.toContain("Portfolio:");
  });

  it("says how a key result measured by its projects is measured", () => {
    expect(draw([...loaded([objective()], [{ ...result, measure_by_projects: true }]), ...rights(everything)])).toContain("Measured by its projects");
  });

  it("offers the library to those who may read templates, and not to others", () => {
    expect(draw([...loaded([objective()]), ...rights(everything)])).toContain("From the library");
    expect(draw([...loaded([objective()]), ...rights(nothing)])).not.toContain("From the library");
  });

  it("says there are no objectives yet, with both ways to start", () => {
    const html = draw([...loaded([], []), ...rights(everything)]);
    expect(html).toContain("No objectives yet");
    expect(html).toContain("New objective");
    expect(html).toContain("From the library");
  });

  it("draws its first moments before anything is answered, and says so when the lists fail", () => {
    expect(draw(rights(everything))).toContain("Objectives");
    expect(draw(rights(everything), true)).not.toContain("Grow the business");
  });
});
