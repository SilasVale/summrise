import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { RowMenu } from "./RowMenu";

/** Every row action has ONE opener; its expanded state says whether its panel is showing. */
describe("RowMenu — the console's one row-actions disclosure", () => {
  it("has exactly one opener, closed and named for its object, and one entry per action", () => {
    const { container } = render(
      <RowMenu label="More actions for workshop">
        <button type="button">Copy diagnostics</button>
        <button type="button">Rename</button>
        <button type="button">Remove</button>
      </RowMenu>
    );

    const openers = container.querySelectorAll("details.row-menu > summary");
    expect(openers).toHaveLength(1);
    expect(openers[0]).toHaveAttribute("aria-expanded", "false");
    expect(openers[0]).toHaveAttribute("aria-label", "More actions for workshop");
    expect(container.querySelectorAll(".row-menu-pop")).toHaveLength(1);
    for (const label of ["Copy diagnostics", "Rename", "Remove"]) {
      expect(screen.getAllByRole("button", { name: label })).toHaveLength(1);
    }
  });

  it("reflects open and closed state in aria-expanded", () => {
    const { container } = render(
      <RowMenu label="Actions for PID 42 (nginx)">
        <button type="button">Kill PID 42</button>
      </RowMenu>
    );
    const details = container.querySelector("details") as HTMLDetailsElement;
    const opener = screen.getByLabelText("Actions for PID 42 (nginx)");

    fireEvent.click(opener);
    expect(details.open).toBe(true);
    expect(opener).toHaveAttribute("aria-expanded", "true");

    fireEvent.click(opener);
    expect(details.open).toBe(false);
    expect(opener).toHaveAttribute("aria-expanded", "false");
  });

  it("closes on Escape and on a press outside the row", () => {
    const { container } = render(
      <div>
        <RowMenu label="More actions for workshop"><button type="button">Rename</button></RowMenu>
        <button type="button">Elsewhere</button>
      </div>
    );
    const details = container.querySelector("details") as HTMLDetailsElement;
    const opener = screen.getByLabelText("More actions for workshop");

    fireEvent.click(opener);
    expect(opener).toHaveAttribute("aria-expanded", "true");
    fireEvent.keyDown(opener, { key: "Escape" });
    expect(details.open).toBe(false);
    expect(opener).toHaveAttribute("aria-expanded", "false");

    fireEvent.click(opener);
    fireEvent.mouseDown(screen.getByRole("button", { name: "Elsewhere" }));
    expect(details.open).toBe(false);
    expect(opener).toHaveAttribute("aria-expanded", "false");
  });
});
