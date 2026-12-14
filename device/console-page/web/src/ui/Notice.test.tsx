import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Notice } from "./Notice";

describe("Notice", () => {
  it("draws the info tone as the same polite notice the call sites hand-wrote", () => {
    const { container } = render(<Notice action={<button type="button">Retry</button>}>The read failed.</Notice>);
    expect(container.innerHTML).toBe(
      '<div class="notice" role="status"><span>The read failed.</span><button type="button">Retry</button></div>'
    );
  });

  it("keeps the warn tone polite: the one shell is already the warning palette", () => {
    const { container } = render(<Notice tone="warn">The list may be stale.</Notice>);
    expect(container.innerHTML).toBe('<div class="notice" role="status"><span>The list may be stale.</span></div>');
  });

  it("announces the error tone assertively", () => {
    const { container } = render(<Notice tone="error">The write failed.</Notice>);
    expect(container.innerHTML).toBe('<div class="notice" role="alert"><span>The write failed.</span></div>');
  });

  it("keeps the raw evidence sentence as the title, not the visible line", () => {
    const { container } = render(<Notice title="ECONNREFUSED">The machine could not be read.</Notice>);
    expect(container.querySelector(".notice")).toHaveAttribute("title", "ECONNREFUSED");
    expect(container.textContent).toBe("The machine could not be read.");
  });

  it("pins the DevicePicker ambiguity notice: the error tone, one Dismiss", () => {
    const { container } = render(
      <Notice tone="error" action={<button type="button">Dismiss</button>}>
        device fleet is ambiguous: it names a service offered by more than one machine: DESKTOP-A, DESKTOP-B; use the machine id instead
      </Notice>
    );
    expect(container.innerHTML).toBe(
      '<div class="notice" role="alert"><span>device fleet is ambiguous: it names a service offered by more than one machine: DESKTOP-A, DESKTOP-B; use the machine id instead</span><button type="button">Dismiss</button></div>'
    );
  });

  it.each([
    ["DeviceSelfView", "The machine's own record could not be read."],
    ["MemoryPage", "The machine's memory could not be read."],
    ["ServicesWatched", "The watch list could not be read."]
  ])("pins the %s failed-read notice: text child and one disabled Retry", (_callSite, sentence) => {
    const { container } = render(<Notice action={<button type="button" disabled>Retry</button>}>{sentence}</Notice>);
    expect(container.innerHTML).toBe(
      `<div class="notice" role="status"><span>${sentence}</span><button type="button" disabled="">Retry</button></div>`
    );
  });

  it("pins the PluginList remote-error notice: text child and one Retry", () => {
    const { container } = render(
      <Notice action={<button type="button">Retry</button>}>The plugin list could not be read.</Notice>
    );
    expect(container.innerHTML).toBe(
      '<div class="notice" role="status"><span>The plugin list could not be read.</span><button type="button">Retry</button></div>'
    );
  });

  it("pins the OverviewPage notice: the evidence title on the div and a nested retry-outcome span", () => {
    const notice = "The live read failed.";
    const retryNote = "Retry timed out.";
    const { container } = render(
      <Notice title="ECONNREFUSED" action={<button type="button" disabled>Retry</button>}>
        {notice}
        <span className="hint retry-outcome" title="ETIMEDOUT">{retryNote}</span>
      </Notice>
    );
    expect(container.innerHTML).toBe(
      '<div class="notice" role="status" title="ECONNREFUSED"><span>The live read failed.<span class="hint retry-outcome" title="ETIMEDOUT">Retry timed out.</span></span><button type="button" disabled="">Retry</button></div>'
    );
  });

  it("pins the ToolCatalogue read-failure notice: the evidence title and one Retry", () => {
    const { container } = render(
      <Notice title="ECONNREFUSED" action={<button type="button">Retry</button>}>
        The console could not read this machine's tools.
      </Notice>
    );
    expect(container.innerHTML).toBe(
      '<div class="notice" role="status" title="ECONNREFUSED"><span>The console could not read this machine\'s tools.</span><button type="button">Retry</button></div>'
    );
  });

  it("pins the ToolCatalogue stale-list notice: a multiline sentence child and one Retry", () => {
    const { container } = render(
      <Notice action={<button type="button">Retry</button>}>
        Showing the last tool list the console read; it could not be refreshed.
      </Notice>
    );
    expect(container.innerHTML).toBe(
      '<div class="notice" role="status"><span>Showing the last tool list the console read; it could not be refreshed.</span><button type="button">Retry</button></div>'
    );
  });
});
