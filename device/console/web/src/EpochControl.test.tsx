import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { Device } from "./api";
import { EpochControl } from "./EpochControl";

const NOW = 1_800_000_000_000;

const machine: Device = {
  id: "dev-workshop",
  name: "workshop",
  online: true,
  version: "0.3.292",
  last_seen_ms: 1
};

describe("workspace control facts", () => {
  it("draws the epoch, its confirmation age and a pending chip", () => {
    render(
      <EpochControl
        device={{
          ...machine,
          epoch: 12,
          epoch_confirmed_at_ms: NOW - 8_000,
          control_pending: true
        }}
        health={{
          version: "0.3.292",
          devices: 1,
          presence_window_ms: 150_000,
          max_epoch_credential_age_ms: 600_000
        }}
        now={NOW}
      />
    );
    expect(screen.getByText("Workspace epoch")).toBeInTheDocument();
    expect(screen.getByText("#12 · confirmed 8s ago")).toBeInTheDocument();
    expect(screen.getByText("pending")).toBeInTheDocument();
    expect(screen.getByText("Presence window")).toBeInTheDocument();
    expect(screen.getByText("2m 30s")).toBeInTheDocument();
    expect(screen.getByText("Epoch credential life")).toBeInTheDocument();
    expect(screen.getByText("10m")).toBeInTheDocument();
  });

  it("bounds an old confirmation at the credential life", () => {
    render(
      <EpochControl
        device={{ ...machine, epoch: 7, epoch_confirmed_at_ms: NOW - 20 * 60_000 }}
        health={{ version: "0.3.292", devices: 1, max_epoch_credential_age_ms: 600_000 }}
        now={NOW}
      />
    );
    expect(screen.getByText("#7 · confirmed more than 10m ago")).toBeInTheDocument();
    expect(screen.queryByText(/20m/)).toBeNull();
  });

  it("draws nothing for an old console that sends none of the fields", () => {
    const { container } = render(
      <EpochControl device={machine} health={{ version: "0.3.1", devices: 0 }} now={NOW} />
    );
    expect(container).toBeEmptyDOMElement();
  });

  it("keeps the epoch when only the confirmation is absent", () => {
    render(<EpochControl device={{ ...machine, epoch: 4 }} now={NOW} />);
    expect(screen.getByText("#4")).toBeInTheDocument();
    expect(screen.queryByText(/confirmed/)).toBeNull();
    expect(screen.queryByText("Presence window")).toBeNull();
  });

  it("states a stuck delivery once and draws nothing at zero", () => {
    const { container } = render(
      <EpochControl
        device={machine}
        health={{ version: "0.3.292", devices: 2, control_stuck: 2, control_pending: 5 }}
        now={NOW}
      />
    );
    expect(screen.getByText("2 epoch facts stuck past the delivery gate")).toBeInTheDocument();
    expect(screen.queryByText(/still being delivered/)).toBeNull();

    const quiet = render(
      <EpochControl
        device={machine}
        health={{ version: "0.3.292", devices: 2, control_stuck: 0, control_pending: 0 }}
        now={NOW}
      />
    );
    expect(quiet.container).toBeEmptyDOMElement();
    expect(container).not.toBeEmptyDOMElement();
  });

  it("says an epoch is owed when the pending flag arrives without an epoch", () => {
    render(<EpochControl device={{ ...machine, control_pending: true }} now={NOW} />);
    expect(screen.queryByText("Workspace epoch")).toBeNull();
    expect(
      screen.getByText("An epoch fact is waiting for this machine's acknowledgement.")
    ).toBeInTheDocument();
  });
});
