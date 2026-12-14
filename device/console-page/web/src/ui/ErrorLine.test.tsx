import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ErrorLine } from "./ErrorLine";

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
});
