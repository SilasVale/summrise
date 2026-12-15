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

  it("draws the in-card shape with no surface of its own", () => {
    const { container } = render(<EmptyState inCard title="Older build"
      sentence="This machine does not advertise the forward tools yet." />);
    expect(container.innerHTML).toBe(
      '<section class="empty-state in-card"><h3>Older build</h3><p class="hint">This machine does not advertise the forward tools yet.</p></section>'
    );
  });

  it("draws a div-shaped block with its extra classes, body children and action group", () => {
    const { container } = render(
      <EmptyState as="div" className="timeline-empty timeline-empty-filtered" icon={<svg aria-hidden="true" />}
        action={<div className="timeline-empty-actions"><button type="button">Clear search</button></div>}>
        <p className="hint" role="status">No activity matches the search.</p>
      </EmptyState>
    );
    expect(container.innerHTML).toBe(
      '<div class="empty-state timeline-empty timeline-empty-filtered"><svg aria-hidden="true"></svg><p class="hint" role="status">No activity matches the search.</p><div class="timeline-empty-actions"><button type="button">Clear search</button></div></div>'
    );
  });

  it("draws more than one paragraph through children, after the sentence", () => {
    const { container } = render(
      <EmptyState>
        <p className="hint">No forward rules configured.</p>
        <p className="hint">A rule is written on the machine itself.</p>
      </EmptyState>
    );
    expect(container.innerHTML).toBe(
      '<section class="empty-state"><p class="hint">No forward rules configured.</p><p class="hint">A rule is written on the machine itself.</p></section>'
    );
  });

  it("pins the HomePage no-match block: a div, in a card, announcing itself around an h2", () => {
    const { container } = render(
      <EmptyState as="div" inCard role="status" headingLevel={2} title="No machines match these filters."
        action={<button type="button">Clear filters</button>} />
    );
    expect(container.innerHTML).toBe(
      '<div class="empty-state in-card" role="status"><h2>No machines match these filters.</h2><button type="button">Clear filters</button></div>'
    );
  });

  it("pins the PluginList older-build block", () => {
    const { container } = render(
      <EmptyState title="Older build" sentence="This machine needs a newer Summrise to host plugins."
        action={<button type="button">Open Machine</button>} />
    );
    expect(container.innerHTML).toBe(
      '<section class="empty-state"><h3>Older build</h3><p class="hint">This machine needs a newer Summrise to host plugins.</p><button type="button">Open Machine</button></section>'
    );
  });

  it("pins the PluginList no-plugins block", () => {
    const { container } = render(
      <EmptyState sentence="No plugins yet. Add one when a built-in cannot do the job."
        action={<button type="button" className="primary">Add plugin</button>} />
    );
    expect(container.innerHTML).toBe(
      '<section class="empty-state"><p class="hint">No plugins yet. Add one when a built-in cannot do the job.</p><button type="button" class="primary">Add plugin</button></section>'
    );
  });

  it("pins the ToolCatalogue no-tools block", () => {
    const { container } = render(
      <EmptyState title="No tools"
        sentence="This machine is running a build that advertises no tools. Open Machine to see what it is running."
        action={<button type="button">Open Machine</button>} />
    );
    expect(container.innerHTML).toBe(
      '<section class="empty-state"><h3>No tools</h3><p class="hint">This machine is running a build that advertises no tools. Open Machine to see what it is running.</p><button type="button">Open Machine</button></section>'
    );
  });

  it("pins the ToolCatalogue no-match block: a plain paragraph child, no hint class", () => {
    const { container } = render(
      <EmptyState action={<button type="button">Clear the search</button>}>
        <p>No tool matches "xterm".</p>
      </EmptyState>
    );
    expect(container.innerHTML).toBe(
      '<section class="empty-state"><p>No tool matches "xterm".</p><button type="button">Clear the search</button></section>'
    );
  });
});
