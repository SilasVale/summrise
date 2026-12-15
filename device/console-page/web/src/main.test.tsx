import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { checkEntryIdentity } from "./entryIdentity";
import { Boot, EntryGate } from "./main";

// The gate's network and pin logic is not the subject here: only what the boot does with its
// answer (or its exception). Everything else stays the real module.
vi.mock("./entryIdentity", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./entryIdentity")>();
  return { ...actual, checkEntryIdentity: vi.fn() };
});

const identity = vi.mocked(checkEntryIdentity);

beforeEach(() => {
  identity.mockReset();
});

describe("Boot", () => {
  it("paints the wasm-free shell first and hands over only when wasm is ready", async () => {
    // A check that never answers keeps the gate on its pending panel, so the assertion is about
    // the handover itself and never mounts App.
    identity.mockReturnValue(new Promise<never>(() => {}));
    let ready!: () => void;
    const wasm = new Promise<void>((resolve) => {
      ready = resolve;
    });

    render(<Boot wasm={wasm} />);

    expect(screen.getByRole("status")).toHaveTextContent("Starting the console…");
    expect(screen.queryByText(/Checking this console/)).not.toBeInTheDocument();

    ready();

    expect(await screen.findByText(/Checking this console/)).toBeInTheDocument();
    expect(screen.queryByText(/Starting the console/)).not.toBeInTheDocument();
  });

  it("replaces a failed init with a readable panel, the technical detail and a retry action", async () => {
    render(<Boot wasm={Promise.reject(new Error("wasm compile failed: bad magic"))} />);

    const panel = await screen.findByRole("alert");
    expect(panel).toHaveTextContent("The console could not start");
    expect(panel).toHaveTextContent("wasm compile failed: bad magic");
    expect(screen.getByRole("button", { name: "Reload" })).toBeInTheDocument();
    expect(screen.queryByText(/Starting the console/)).not.toBeInTheDocument();
  });
});

describe("EntryGate", () => {
  it("turns an identity exception into a blocked sentence instead of Checking forever", async () => {
    identity.mockRejectedValue(new Error("wasm trap while checking the nonce"));

    render(<EntryGate />);

    const panel = await screen.findByRole("alert");
    expect(panel).toHaveTextContent("This console's identity did not check out");
    expect(panel).toHaveTextContent("wasm trap while checking the nonce");
    expect(panel).toHaveTextContent("Do not sign in here");
    expect(panel).toHaveTextContent("reload the console");
    expect(screen.queryByText(/Checking this console/)).not.toBeInTheDocument();
  });
});
