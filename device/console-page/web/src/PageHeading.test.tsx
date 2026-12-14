import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { PageHeading } from "./PageHeading";

describe("PageHeading", () => {
  it("draws a page-level heading with its kicker and description by default", () => {
    const { container } = render(<PageHeading kicker="Workspace" title="Overview" description="The workspace at a glance." />);
    const header = container.querySelector("header") as HTMLElement;
    expect(header).toHaveClass("page-head");
    expect(header).toHaveAttribute("data-heading-level", "1");
    expect(screen.getByRole("heading", { level: 1, name: "Overview" })).toHaveClass("page-title");
    expect(screen.getByText("Workspace")).toHaveClass("page-kicker");
    expect(screen.getByText("The workspace at a glance.")).toHaveClass("page-description");
  });

  it("draws the section level as an h2 when asked", () => {
    const { container } = render(<PageHeading level={2} title="Terminal" />);
    expect(container.querySelector("header")).toHaveAttribute("data-heading-level", "2");
    expect(screen.getByRole("heading", { level: 2, name: "Terminal" })).toHaveClass("page-title");
    expect(screen.queryByRole("heading", { level: 1 })).toBeNull();
  });

  it("passes className and actionsClassName through to the header and the action group", () => {
    const { container } = render(<PageHeading title="workshop" actions={<button type="button">Connect a client</button>}
      className="device-heading" actionsClassName="device-connect" />);
    expect(container.querySelector("header")).toHaveClass("page-head", "device-heading");
    expect(container.querySelector(".page-actions")).toHaveClass("device-connect");
  });

  it("omits the action group when there is no action", () => {
    const { container } = render(<PageHeading title="Access" />);
    expect(container.querySelector(".page-actions")).toBeNull();
  });
});
