import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ErrorLine } from "./ErrorLine";
import { resetLocaleForTest } from "../local/locale";

describe("ErrorLine", () => {
  it("draws the same paragraph, class and assertive role the call sites hand-wrote", () => {
    const { container } = render(<ErrorLine>The read failed.</ErrorLine>);
    expect(container.innerHTML).toBe('<p class="error" role="alert">The read failed.</p>');
  });

  it("keeps a call site's own markup inside the one paragraph", () => {
    const { container } = render(
      <ErrorLine>
        Could not read: <code>EACCES</code>.
      </ErrorLine>
    );
    expect(container.innerHTML).toBe('<p class="error" role="alert">Could not read: <code>EACCES</code>.</p>');
  });

  it.each([
    ["FilesPage action error", "The file could not be written."],
    ["FilesPage file error", "The file could not be read."],
    ["PluginList plugin error", "The plugin action failed."],
    ["SystemPage restart error", "The machine could not be restarted."],
    ["SystemPage process-list error", "The process list could not be read."],
    ["RunsPage history error", "The run history could not be read."],
    ["ConnectSheet notice", "The token could not be created."],
    ["TerminalWorkspace connect error", "The session could not be opened."]
  ])("pins the %s line: the same paragraph, class and role", (_callSite, sentence) => {
    const { container } = render(<ErrorLine>{sentence}</ErrorLine>);
    expect(container.innerHTML).toBe(`<p class="error" role="alert">${sentence}</p>`);
  });

  it("shows a machine's raw answer in a visible disclosure under the sentence, not only a tooltip", () => {
    resetLocaleForTest("en");
    const { container } = render(
      <ErrorLine title="the machine refused runs.list">The run history could not be read.</ErrorLine>
    );
    const alert = container.querySelector('[role="alert"]');
    expect(alert).toHaveTextContent("The run history could not be read.");
    expect(alert).toHaveAttribute("title", "the machine refused runs.list");
    const answer = container.querySelector("details.error-answer");
    expect(answer).not.toBeNull();
    expect(answer).toHaveTextContent("The machine's answer");
    expect(answer?.querySelector("p")).toHaveTextContent("the machine refused runs.list");
  });

  it("does not repeat the answer when the visible sentence already quotes it", () => {
    resetLocaleForTest("en");
    const { container } = render(
      <ErrorLine title="the machine refused runs.list">
        The machine could not read the run history: the machine refused runs.list.
      </ErrorLine>
    );
    expect(container.querySelector("details.error-answer")).toBeNull();
    expect(container.querySelector('[role="alert"]')).toHaveAttribute("title", "the machine refused runs.list");
  });
});
