import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Device } from "./api";
import { AccessSetupCard } from "./AccessSetup";

const installerApi = vi.hoisted(() => ({ installer: vi.fn() }));
vi.mock("./api", () => ({ api: { installer: installerApi.installer } }));

const installerFacts = {
  available: true as const,
  filename: "SummriseSetup-0.3.9.exe",
  version: "0.3.9",
  size_bytes: 6_638_339,
  sha256: "26d39c12" + "a".repeat(56)
};

const workshop: Device = {
  id: "dev-workshop",
  name: "workshop",
  online: true,
  version: "0.3.246",
  last_seen_ms: 1
};

beforeEach(() => {
  installerApi.installer.mockReset();
});

describe("Access setup card", () => {
  it("is a closed disclosure that offers the installer when opened", async () => {
    installerApi.installer.mockResolvedValue(installerFacts);
    render(<AccessSetupCard devices={[]} onNotice={vi.fn()} />);

    const summary = screen.getByText("Install the device runtime");
    expect(summary.closest("details")?.open).toBe(false);
    // A disclosure hides nothing from the document; it is one gesture from the door.
    const link = await screen.findByRole("link", { name: "Download Windows installer" });
    expect(link).toHaveAttribute("href", "/installer/download");
    expect(link).toHaveAttribute("download");
    expect(link).not.toHaveClass("primary");
  });

  it("names a file the fleet has outrun as a spare, not as the page's call to action", async () => {
    installerApi.installer.mockResolvedValue({ ...installerFacts, version: "0.3.291" });
    render(
      <AccessSetupCard devices={[{ ...workshop, version: "0.3.292" }]} onNotice={vi.fn()} />
    );

    const strip = await screen.findByRole("region", { name: "Install the device runtime" });
    expect(within(strip).getByRole("heading")).toHaveTextContent(
      "Installer for a new or returning machine"
    );
    expect(within(strip).getByRole("link", { name: "Download Windows installer" })).toHaveClass(
      "installer-spare"
    );
    expect(
      within(strip).getByText(/installs a machine that is not in the fleet yet/)
    ).toBeInTheDocument();
  });

  it("says a missing installer plainly and draws no door", async () => {
    installerApi.installer.mockResolvedValue({ available: false });
    render(<AccessSetupCard devices={[]} onNotice={vi.fn()} />);

    expect(await screen.findByText(/No installer is published/)).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Download Windows installer" })).toBeNull();
  });

  it("says the read failed and offers the retry", async () => {
    installerApi.installer.mockRejectedValueOnce(new Error("the installer could not be read"));
    render(<AccessSetupCard devices={[]} onNotice={vi.fn()} />);

    await waitFor(() => expect(installerApi.installer).toHaveBeenCalledTimes(1));
    expect(screen.getByText(/The installer could not be read/)).toBeInTheDocument();
    installerApi.installer.mockResolvedValueOnce(installerFacts);
    fireEvent.click(screen.getByRole("button", { name: "Try the installer again" }));
    expect(await screen.findByRole("link", { name: "Download Windows installer" })).toBeInTheDocument();
  });
});
