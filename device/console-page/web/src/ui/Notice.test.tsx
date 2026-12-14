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
});
