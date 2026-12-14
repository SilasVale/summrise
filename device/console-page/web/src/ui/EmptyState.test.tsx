import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { EmptyState } from "./EmptyState";

describe("EmptyState", () => {
  it("draws a titled state as the same section, heading, hint and action the call sites hand-wrote", () => {
    const { container } = render(<EmptyState title="Older build" sentence="This machine needs a newer Summrise to host plugins."
      action={<button type="button">Open Machine</button>} />);
    expect(container.innerHTML).toBe(
      '<section class="empty-state"><h3>Older build</h3><p class="hint">This machine needs a newer Summrise to host plugins.</p><button type="button">Open Machine</button></section>'
    );
  });

  it("draws an untitled state with its sentence and action, and nothing where they are absent", () => {
    const { container } = render(<EmptyState sentence="No plugins yet. Add one when a built-in cannot do the job."
      action={<button type="button" className="primary">Add plugin</button>} />);
    expect(container.innerHTML).toBe(
      '<section class="empty-state"><p class="hint">No plugins yet. Add one when a built-in cannot do the job.</p><button type="button" class="primary">Add plugin</button></section>'
    );
  });

  it("draws the icon before the title when the state has one", () => {
    const { container } = render(<EmptyState icon={<span aria-hidden="true">▤</span>} title="No records" sentence="Nothing is recorded yet." />);
    expect(container.innerHTML).toBe(
      '<section class="empty-state"><span aria-hidden="true">▤</span><h3>No records</h3><p class="hint">Nothing is recorded yet.</p></section>'
    );
  });
});
