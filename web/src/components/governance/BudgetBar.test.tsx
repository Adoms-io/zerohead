import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { Budget } from "../../api/types";
import { BudgetBar } from "./BudgetBar";

function budget(hardStop: boolean): Budget {
  return {
    id: "budget-1",
    scope: "company",
    agent_id: null,
    limit_e7: 100_0000000,
    warn_percent: 80,
    hard_stop: hardStop,
    reservation_e7: 5000000,
    created_at: 1,
    updated_at: 1,
  };
}

/** The class of the bar's fill and of the line that says its state. */
function tones(container: HTMLElement) {
  const fill = container.querySelector('[role="progressbar"] > div');
  const words = screen.getByText(/Over the limit/);
  return `${fill?.className} ${words.className}`;
}

describe("BudgetBar", () => {
  // Amber means that something waits on the owner (DESIGN.md). A budget that is over its limit
  // holds agents only when it stops runs.
  it("is amber when it is over the limit and stops runs", () => {
    const { container } = render(
      <BudgetBar budget={budget(true)} spentE7={120_0000000} label="Company" />,
    );
    expect(tones(container)).toContain("var(--warning)");
  });

  it("is not amber when it is over the limit and never stops runs", () => {
    const { container } = render(
      <BudgetBar budget={budget(false)} spentE7={120_0000000} label="Company" />,
    );
    expect(tones(container)).not.toContain("var(--warning)");
    expect(tones(container)).toContain("var(--text)");
  });
});
