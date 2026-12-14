// The decision card is the page's authorization gate: the last thing between an AI's request and a
// real action. These tests pin what it reports (the closed allow/deny/cancel set), what it refuses
// to enable (a dangerous action without the operation name typed), and what it never invents (a
// receipt before the backend has one).
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { InteractiveCard, type InteractiveRequest } from "./InteractiveCard";
import type { OpsReceipt } from "./opsTypes";

const request: InteractiveRequest = {
  id: "request-1",
  title: "Run npm test",
  description: "The assistant asks to run the test suite",
  scope: "terminal.run"
};

function button(name: string): HTMLElement {
  return screen.getByRole("button", { name });
}

describe("InteractiveCard", () => {
  it("shows what was asked, and only the fields the request carries", () => {
    const { container } = render(<InteractiveCard request={request} />);
    expect(screen.getByText("Run npm test")).toBeInTheDocument();
    expect(screen.getByText("The assistant asks to run the test suite")).toBeInTheDocument();
    expect(screen.getByText("terminal.run")).toBeInTheDocument();
    expect(container.querySelector(".ops-interactive-rationale")).toBeNull();
    expect(container.querySelector(".ops-interactive-expires")).toBeNull();
  });

  it("reports every decision in the closed set", () => {
    const onDecision = vi.fn();
    render(<InteractiveCard request={request} onDecision={onDecision} />);
    fireEvent.click(button("Allow"));
    fireEvent.click(button("Deny"));
    fireEvent.click(button("Cancel"));
    expect(onDecision.mock.calls.map(([value]) => value)).toEqual(["allow", "deny", "cancel"]);
  });

  it("does not throw when the caller wires no decision handler", () => {
    render(<InteractiveCard request={request} />);
    expect(() => fireEvent.click(button("Allow"))).not.toThrow();
  });

  it("keeps Allow disabled until a dangerous request's operation name is typed exactly", () => {
    const onDecision = vi.fn();
    render(
      <InteractiveCard
        request={{ ...request, requireConfirm: true, confirmName: "terminal.run" }}
        onDecision={onDecision}
      />
    );
    expect(button("Allow")).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Confirmation"), { target: { value: "terminal.ru" } });
    expect(button("Allow")).toBeDisabled();
    fireEvent.change(screen.getByLabelText("Confirmation"), { target: { value: "  terminal.run  " } });
    expect(button("Allow")).toBeEnabled();
    fireEvent.click(button("Allow"));
    expect(onDecision).toHaveBeenCalledWith("allow");
  });

  it("cannot confirm a dangerous request that names no operation", () => {
    render(<InteractiveCard request={{ ...request, requireConfirm: true }} />);
    expect(screen.getByText("(operation name not supplied)")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Confirmation"), { target: { value: "anything" } });
    expect(button("Allow")).toBeDisabled();
  });

  it("leaves Deny and Cancel available while confirmation is still missing", () => {
    const onDecision = vi.fn();
    render(
      <InteractiveCard
        request={{ ...request, requireConfirm: true, confirmName: "terminal.run" }}
        onDecision={onDecision}
      />
    );
    expect(button("Deny")).toBeEnabled();
    expect(button("Cancel")).toBeEnabled();
    fireEvent.click(button("Deny"));
    expect(onDecision).toHaveBeenCalledWith("deny");
  });

  it("replaces the controls with the receipt once the backend has one", () => {
    const receipt: OpsReceipt = {
      value: "allow",
      by: "operator",
      at_ms: Date.UTC(2026, 0, 2, 3, 4, 5),
      audit: "audit-7"
    };
    const { container } = render(<InteractiveCard request={request} receipt={receipt} />);
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
    const line = container.querySelector(".ops-interactive-receipt");
    expect(line).toHaveAttribute("data-decision", "allow");
    expect(line).toHaveAttribute("data-audit", "audit-7");
    expect(line).toHaveTextContent("Allowed by operator");
    expect(line).toHaveTextContent("audit audit-7");
  });

  it("draws a pending receipt as pending, never as a decision", () => {
    render(<InteractiveCard request={request} pending />);
    expect(screen.getByRole("status")).toHaveTextContent("The decision has not been confirmed yet.");
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });
});
