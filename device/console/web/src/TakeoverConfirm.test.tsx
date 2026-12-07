// O1-L3 RED: an explicit confirm step, and a receipt only when the backend actually sent one.
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { deviceAckCopy, TakeoverConfirm } from "./TakeoverConfirm";

const answer = {
  receipt: {
    kind: "ops_takeover", trace: "ops-takeover-1", ts_ms: 1_000, status: 200,
    device_id: "dev-a", audited: true,
    recorded: { kind: "ops_takeover", trace: "ops-takeover-1", device_id: "dev-a" }
  },
  viewer: "op", lease_ms: 30_000, ownership: "requested", device_ack: "pending"
};

const here = path.dirname(fileURLToPath(import.meta.url));

describe("live takeover confirmation", () => {
  it("never posts on the first click: the confirm step is explicit and checked", () => {
    const api = vi.fn();
    const { container } = render(<TakeoverConfirm target="dev-a" api={api} />);
    expect(container.querySelector("img")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Take over browser" }));
    expect(api).not.toHaveBeenCalled();
    const check = screen.getByRole("checkbox", { name: /confirm/i }) as HTMLInputElement;
    expect(check.checked).toBe(false);
    const confirm = screen.getByRole("button", { name: "Confirm takeover" }) as HTMLButtonElement;
    expect(confirm.disabled).toBe(true);
    fireEvent.click(check);
    expect(confirm.disabled).toBe(false);
  });

  it("shows the audited receipt with the device acknowledgement named, never ownership", async () => {
    const api = vi.fn().mockResolvedValue(answer);
    const { container } = render(<TakeoverConfirm target="dev-a" api={api} />);
    fireEvent.click(screen.getByRole("button", { name: "Take over browser" }));
    fireEvent.click(screen.getByRole("checkbox", { name: /confirm/i }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm takeover" }));
    expect(api).toHaveBeenCalledWith({ target: "dev-a", lease_ms: 30_000 });
    expect(screen.getByRole("status")).toHaveTextContent(/receipt pending/i);
    await waitFor(() => expect(screen.getByText(/ops-takeover-1/)).toBeTruthy());
    expect(container.querySelector('[data-controlled="true"]')).toBeNull();
    expect(container.textContent).toContain("waiting for the machine to acknowledge");
    expect(container.textContent).not.toContain("You control the browser");
    expect(container.textContent).not.toContain("applied");
    expect(container.querySelector("img")).toBeNull();
  });

  // O2: the receipt sentence is the backend's device_ack, not a fixed "pending".
  it.each([
    ["pending", "pending", /waiting for the machine to acknowledge/i],
    ["acknowledged", "acknowledged", /acknowledged by the machine/i],
    ["refused", "refused", /did not acknowledge/i],
    ["not_a_known_value", "unknown", /acknowledgement unknown \(not_a_known_value\)/i]
  ])("renders device_ack=%s honestly", async (deviceAck, expectedState, copy) => {
    const api = vi.fn().mockResolvedValue({ ...answer, device_ack: deviceAck });
    const { container } = render(<TakeoverConfirm target="dev-a" api={api} />);
    fireEvent.click(screen.getByRole("button", { name: "Take over browser" }));
    fireEvent.click(screen.getByRole("checkbox", { name: /confirm/i }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm takeover" }));
    await waitFor(() => expect(container.querySelector("[data-receipt-trace]")).not.toBeNull());
    const state = container.querySelector(".ops-takeover-confirm-state") as HTMLElement;
    expect(state).toHaveAttribute("data-device-ack", deviceAck);
    expect(state).toHaveAttribute("data-device-ack-state", expectedState);
    expect(state.textContent).toMatch(copy);
    if (expectedState !== "pending") {
      expect(container.textContent).not.toMatch(/pending/i);
    }
  });

  it("maps exactly the four named acknowledgement states and defaults to unknown", () => {
    expect(["pending", "acknowledged", "refused"].map((value) => deviceAckCopy(value).state))
      .toEqual(["pending", "acknowledged", "refused"]);
    expect(deviceAckCopy("").state).toBe("unknown");
    expect(deviceAckCopy("").text).toContain("no value");
    // The copy is distinct per state: no state can inherit the pending sentence.
    const texts = ["pending", "acknowledged", "refused", "mystery"].map((value) => deviceAckCopy(value).text);
    expect(new Set(texts).size).toBe(4);
    expect(texts[1]).not.toMatch(/pending/i);
  });

  it("shows a refusal with no receipt when the backend refuses", async () => {
    const api = vi.fn().mockRejectedValue(new Error("confirmation_required"));
    const { container } = render(<TakeoverConfirm target="dev-a" api={api} />);
    fireEvent.click(screen.getByRole("button", { name: "Take over browser" }));
    fireEvent.click(screen.getByRole("checkbox", { name: /confirm/i }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm takeover" }));
    const alert = await waitFor(() => screen.getByRole("alert"));
    expect(alert).toHaveTextContent(/The takeover did not go through/i);
    expect(alert).toHaveTextContent(/Try again, or open the activity record for the reason/i);
    expect(alert).toHaveAttribute("title", "confirmation_required");
    expect(container.querySelector("[data-receipt-trace]")).toBeNull();
  });

  it("maps a known refusal code to a next step and keeps the code in title", async () => {
    const api = vi.fn().mockRejectedValue(new Error("invalid_takeover"));
    render(<TakeoverConfirm target="dev-a" api={api} />);
    fireEvent.click(screen.getByRole("button", { name: "Take over browser" }));
    fireEvent.click(screen.getByRole("checkbox", { name: /confirm/i }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm takeover" }));
    const alert = await waitFor(() => screen.getByRole("alert"));
    expect(alert).toHaveTextContent(/The device rejected the takeover request/i);
    expect(alert).toHaveTextContent(/Check that the browser target is still available/i);
    expect(alert).toHaveAttribute("title", "invalid_takeover");
  });

  it("shortens the takeover target and lease in the heading without losing the full values", () => {
    const target = "a1b2".repeat(16);
    const { container } = render(<TakeoverConfirm target={target} api={vi.fn()} />);
    const heading = container.querySelector(".ops-takeover-confirm-title") as HTMLElement;
    expect(heading.textContent).toBe("Browser takeover · a1b2a1b2…");
    expect(heading).toHaveAttribute("title", target);
    const scope = container.querySelector("[data-lease-ms]") as HTMLElement;
    expect(scope).toHaveAttribute("data-lease-ms", "30000");
    expect(scope.textContent).toContain("Lease 30 s ·");
  });

  it("keeps S5 tokens, 390/1280 fit, keyboard focus and reduced-motion/forced-colors intact", () => {
    const css = readFileSync(path.join(here, "opsTakeover.css"), "utf8");
    expect(css).toContain("var(--surface-solid)");
    expect(css).toContain("var(--line)");
    expect(css).toContain("var(--shadow)");
    expect(css).toContain("var(--accent-solid)");
    expect(css).not.toMatch(/linear-gradient|radial-gradient/);
    expect(css).toContain("@media (max-width: 639px)");
    expect(css).toContain("@media (min-width: 1280px)");
    expect(css).toContain("@media (prefers-reduced-motion: reduce)");
    expect(css).toContain("@media (forced-colors: active)");
    const { container } = render(<TakeoverConfirm target="dev-a" api={vi.fn()} />);
    const button = screen.getByRole("button", { name: "Take over browser" }) as HTMLButtonElement;
    expect(button.tagName).toBe("BUTTON");
    expect(container.querySelector('[aria-label="Takeover browser"]')).not.toBeNull();
  });
});
