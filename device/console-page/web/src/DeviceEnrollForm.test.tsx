import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DeviceEnrollForm } from "./DeviceEnrollForm";
import { resetDeviceLocalBootstrapForTest } from "./deviceLocal";

function answer(ok: boolean, body: unknown, url = ""): Response {
  return {
    ok,
    status: ok ? 200 : 403,
    url,
    json: async () => body,
  } as Response;
}

type EnrollAnswer = Response | Error;

function stubFetch(enroll: EnrollAnswer, bootstrapOk = true) {
  const fetchMock = vi.fn(async (input: string, _init?: RequestInit) => {
    if (input === "/api/panel/bootstrap") {
      return bootstrapOk
        ? answer(true, { ticket: "t-1", local: true })
        : answer(false, { error: "loopback_only" });
    }
    if (input === "/api/panel/bootstrap/redeem") {
      return answer(true, { panel_token: "panel-secret", local: true });
    }
    if (input === "/panel/enroll") {
      if (enroll instanceof Error) throw enroll;
      return enroll;
    }
    throw new Error(`unexpected fetch: ${input}`);
  });
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

function atDeviceLocalPath() {
  window.history.pushState({}, "", "/console-app");
}

async function renderDeviceLocalForm() {
  atDeviceLocalPath();
  render(<DeviceEnrollForm />);
  return screen.findByLabelText("Console URL");
}

async function fillAndSubmit(force = false, plaintext = false) {
  fireEvent.change(await screen.findByLabelText("Console URL"), {
    target: { value: "https://console.example" },
  });
  fireEvent.change(screen.getByLabelText("One-time code"), {
    target: { value: "code-123" },
  });
  if (force) fireEvent.click(screen.getByLabelText(/Replace an existing enrollment/));
  if (plaintext) {
    fireEvent.click(screen.getByLabelText(/Allow plaintext HTTP/));
  }
  fireEvent.click(screen.getByRole("button", { name: "Enroll" }));
}

beforeEach(() => {
  resetDeviceLocalBootstrapForTest();
  window.history.pushState({}, "", "/");
});

afterEach(() => {
  vi.unstubAllGlobals();
  resetDeviceLocalBootstrapForTest();
});

describe("DeviceEnrollForm — the Machine tab's device-local enrollment form (G1)", () => {
  it("draws nothing in console context, where the CLI command is the surface", async () => {
    stubFetch(answer(true, {}, "http://localhost/console-app?enrolled=1"));
    render(<DeviceEnrollForm />);
    // Fetching the bootstrap is the only way the token could arrive, and outside the device mount
    // the page must not even ask: no mint, no form, no local door.
    await waitFor(() => expect(screen.queryByText("Enroll this machine")).toBeNull());
    expect(screen.queryByLabelText("Console URL")).toBeNull();
  });

  it("draws nothing device-locally when the bootstrap is refused", async () => {
    stubFetch(answer(true, {}, "http://localhost/console-app?enrolled=1"), false);
    atDeviceLocalPath();
    render(<DeviceEnrollForm />);
    await waitFor(() => expect(screen.queryByText("Enroll this machine")).toBeNull());
  });

  it("posts the four fields to /panel/enroll with the boot token and draws the enrolled banner", async () => {
    const fetchMock = stubFetch(answer(true, {}, "http://localhost:7738/console-app?enrolled=1"));
    await renderDeviceLocalForm();
    expect(screen.getByText(/New enrollment code/)).toBeInTheDocument();

    await fillAndSubmit();
    await waitFor(() =>
      expect(
        screen.getByText(/Enrolled\. If the device is restarting to connect/),
      ).toBeInTheDocument(),
    );

    const call = fetchMock.mock.calls.find(([input]) => input === "/panel/enroll");
    expect(call).toBeDefined();
    const init = call?.[1] as RequestInit;
    expect(init.method).toBe("POST");
    expect(init.headers).toMatchObject({
      "content-type": "application/x-www-form-urlencoded",
      "x-summrise-panel": "panel-secret",
    });
    const body = new URLSearchParams(String(init.body));
    expect(body.get("console_url")).toBe("https://console.example");
    expect(body.get("code")).toBe("code-123");
    expect(body.has("force")).toBe(false);
    expect(body.has("allow_plaintext")).toBe(false);
  });

  it("sends force and allow_plaintext as on when ticked, like the panel's checkboxes", async () => {
    const fetchMock = stubFetch(answer(true, {}, "http://localhost/console-app?enrolled=1"));
    await renderDeviceLocalForm();
    await fillAndSubmit(true, true);
    await waitFor(() => expect(screen.getByText(/Enrolled\./)).toBeInTheDocument());

    const call = fetchMock.mock.calls.find(([input]) => input === "/panel/enroll");
    const body = new URLSearchParams(String((call?.[1] as RequestInit).body));
    expect(body.get("force")).toBe("on");
    expect(body.get("allow_plaintext")).toBe("on");
  });

  it("draws the panel's sentence for the redirect's error code", async () => {
    stubFetch(answer(true, {}, "http://localhost/console-app?error=token_conflict"));
    await renderDeviceLocalForm();
    await fillAndSubmit();
    await waitFor(() =>
      expect(
        screen.getByText(/Enrollment failed \(token_conflict\): a console token already exists/),
      ).toBeInTheDocument(),
    );
  });

  it("draws the refusal sentence when the door answers 403 JSON before any redirect", async () => {
    stubFetch(answer(false, { error: "unauthorized" }, "http://localhost/panel/enroll"));
    await renderDeviceLocalForm();
    await fillAndSubmit();
    await waitFor(() =>
      expect(
        screen.getByText(/this page did not carry this boot's panel token/),
      ).toBeInTheDocument(),
    );
  });

  it("draws the unknown sentence when a restarting device eats the answer", async () => {
    stubFetch(new Error("network error"));
    await renderDeviceLocalForm();
    await fillAndSubmit();
    await waitFor(() =>
      expect(screen.getByText(/no answer came back/)).toBeInTheDocument(),
    );
  });
});
