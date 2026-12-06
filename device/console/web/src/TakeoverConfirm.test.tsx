// O1-L3 RED: an explicit confirm step, and a receipt only when the backend actually sent one.
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { TakeoverConfirm } from "./TakeoverConfirm";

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

  it("shows the audited receipt with device acknowledgement pending, never ownership", async () => {
    const api = vi.fn().mockResolvedValue(answer);
    const { container } = render(<TakeoverConfirm target="dev-a" api={api} />);
    fireEvent.click(screen.getByRole("button", { name: "Take over browser" }));
    fireEvent.click(screen.getByRole("checkbox", { name: /confirm/i }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm takeover" }));
    expect(api).toHaveBeenCalledWith({ target: "dev-a", lease_ms: 30_000 });
    expect(screen.getByRole("status")).toHaveTextContent(/receipt pending/i);
    await waitFor(() => expect(screen.getByText(/ops-takeover-1/)).toBeTruthy());
    expect(container.querySelector('[data-controlled="true"]')).toBeNull();
    expect(container.textContent).toContain("device acknowledgement pending");
    expect(container.textContent).not.toContain("You control the browser");
    expect(container.textContent).not.toContain("applied");
    expect(container.querySelector("img")).toBeNull();
  });

  it("shows a refusal with no receipt when the backend refuses", async () => {
    const api = vi.fn().mockRejectedValue(new Error("confirmation_required"));
    const { container } = render(<TakeoverConfirm target="dev-a" api={api} />);
    fireEvent.click(screen.getByRole("button", { name: "Take over browser" }));
    fireEvent.click(screen.getByRole("checkbox", { name: /confirm/i }));
    fireEvent.click(screen.getByRole("button", { name: "Confirm takeover" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent(/confirmation_required/i));
    expect(container.querySelector("[data-receipt-trace]")).toBeNull();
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
