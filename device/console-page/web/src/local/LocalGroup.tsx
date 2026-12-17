/**
 * Onboarding and the group panel (design 2026-12-17 §3.3).
 *
 * Onboarding is the first-run card with three choices: use this machine only, create a group on
 * this machine, or join a group through its group address (the host's 64-hex peer id) and a one-time code. The group
 * panel is the overlay the topbar group chip opens, not a destination: it carries the group facts,
 * members, both MCP endpoints and the admin-gated actions, and when not joined it is where create
 * and join live.
 *
 * The group backend is a later slice. Every action here draws one of three honest outcomes: success,
 * an explicit "the group service is not on this machine yet" for a 404/405/501, or the host's own
 * refusal with Retry. A read that does not answer inside its bound becomes a named error, never a
 * spinner that runs forever.
 */
import { useEffect, useRef, useState } from "react";
import logoUrl from "../logo.svg";
import { Modal } from "../Modal";
import { age } from "../age";
import { exactMoment } from "../format";
import {
  GroupError,
  GroupFacts,
  McpClientsCard,
  membersSentence,
  roleLabel
} from "./LocalFleet";
import type {
  FetchLike,
  GroupActionResult,
  GroupInfo,
  LocalMachineFacts,
  LocalSnapshot
} from "../localApi";
import { groupAction, isGroupAddress, readGroupStatus, unreachableReasonDetail } from "../localApi";

export type LocalGroupState =
  | { state: "checking" }
  | { state: "local" }
  | { state: "joined"; group: GroupInfo }
  | { state: "unreachable"; group: GroupInfo | null; reason: string };

export type PanelView = "group" | "create" | "join" | "mcp" | "add" | "pair" | "rename" | "leave";

/** The first-run / not-joined onboarding card: one focused card, three choices. */
export function LocalOnboarding({
  onUseAlone,
  onCreate,
  onJoin
}: {
  onUseAlone: () => void;
  onCreate: () => void;
  onJoin: () => void;
}) {
  return (
    <div className="lf-onboarding" data-lf-onboarding="true">
      <section className="lf-onboarding-card" aria-labelledby="lf-onboarding-title">
        <div className="lf-onboarding-brand">
          <img src={logoUrl} alt="" width={36} height={36} />
          <span>Summrise</span>
        </div>
        <p className="lf-eyebrow">First run</p>
        <h1 id="lf-onboarding-title" className="lf-title">This machine is ready</h1>
        <p className="lf-sub">
          Use it on its own with no group and no sign-in, or connect it to a group of your machines
          that share one private group host. No account, no console URL, no operator token.
        </p>
        <div className="lf-onboarding-actions">
          <button type="button" className="lf-btn lf-btn-primary" onClick={onUseAlone}>
            Use this machine only
          </button>
          <button type="button" className="lf-btn" onClick={onCreate}>
            Create a group
          </button>
          <button type="button" className="lf-btn" onClick={onJoin}>
            Join a group
          </button>
        </div>
        <p className="lf-muted lf-onboarding-foot">
          You can create or join a group later from the group chip in the topbar. Everything on this
          machine works locally either way.
        </p>
      </section>
    </div>
  );
}

type PanelError = { message: string; retry?: () => void };
type SubView = "main" | "add" | "pair" | "rename" | "leave";

function expirySentence(expiresAtMs: number | null): string {
  if (expiresAtMs === null) return "Single use; it expires shortly.";
  const left = expiresAtMs - Date.now();
  if (left <= 0) return "This code has expired; issue a new one.";
  const minutes = Math.max(1, Math.round(left / 60_000));
  return `Single use · expires in about ${minutes} minute${minutes === 1 ? "" : "s"} (${exactMoment(expiresAtMs)}).`;
}

function codeField(value: unknown): { code: string; expiresAtMs: number | null; host: string | null } {
  const body = value !== null && typeof value === "object" ? (value as Record<string, unknown>) : {};
  return {
    code: typeof body.code === "string" ? body.code : "",
    expiresAtMs: typeof body.expires_at_ms === "number" && Number.isFinite(body.expires_at_ms) ? body.expires_at_ms : null,
    host: typeof body.host === "string" ? body.host : null
  };
}

/**
 * The group panel overlay. Its title is the accessible name: `Group "home"` while joined (or
 * cached), `Create or join a group` while not joined, `MCP access` for the avatar's MCP card.
 */
export function LocalGroupPanel({
  view,
  groupState,
  facts,
  snapshot,
  localEndpoint,
  groupEndpoint,
  fetchFn,
  onClose,
  onRetryStatus,
  onJoined,
  onLeft,
  onChanged
}: {
  view: PanelView;
  groupState: LocalGroupState;
  facts: LocalMachineFacts;
  snapshot: LocalSnapshot | null;
  localEndpoint: string;
  groupEndpoint: string;
  fetchFn: FetchLike;
  onClose: () => void;
  onRetryStatus: () => void;
  onJoined: (group: GroupInfo) => void;
  onLeft: () => void;
  onChanged: () => void | Promise<void>;
}) {
  const joined = groupState.state === "joined" ? groupState.group : null;
  const cached = groupState.state === "unreachable" ? groupState.group : null;
  const group = joined ?? cached;
  const unreachable = groupState.state === "unreachable";
  const admin = group !== null && roleLabel(group.role) === "Admin";
  const title = view === "mcp" ? "MCP access" : group !== null ? `Group "${group.name}"` : "Create or join a group";

  const [sub, setSub] = useState<SubView>("main");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<PanelError | null>(null);
  const [groupName, setGroupName] = useState("");
  const [joinHost, setJoinHost] = useState("");
  const [joinCode, setJoinCode] = useState("");
  const [joinAddressInvalid, setJoinAddressInvalid] = useState(false);
  const [renameTo, setRenameTo] = useState(group?.name ?? "");
  const [pairCode, setPairCode] = useState("");
  const [enroll, setEnroll] = useState<{ host: string; code: string; expiresAtMs: number | null } | null>(null);
  const [pairing, setPairing] = useState<{ code: string; host: string; expiresAtMs: number | null } | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // A transport failure's own sentence is worth showing; the proxy's plain reachable:false report
  // has no extra detail to add to the host-down copy.
  const unreachableDetail = unreachable ? unreachableReasonDetail(groupState.state === "unreachable" ? groupState.reason : "") : "";
  const downColon = unreachableDetail !== "" ? `: ${unreachableDetail}` : "";
  // The panel's first focusable action can be destructive ("Leave group" for a member), so the
  // dialog opens on its neutral Close instead: one Tab reaches the actions, Enter cannot confirm.
  const closeRef = useRef<HTMLButtonElement | null>(null);

  // A different entry point starts from the panel's main page; a new group name prefills Rename.
  useEffect(() => {
    const next: SubView =
      view === "add" || view === "pair" || view === "rename" || view === "leave" ? view : "main";
    setSub(next);
    setError(null);
    setNotice(null);
    setEnroll(null);
    setPairing(null);
  }, [view]);
  useEffect(() => {
    if (group !== null) setRenameTo(group.name);
  }, [group?.name]);

  const failureOf = (action: string, result: GroupActionResult): PanelError => {
    if (result.kind === "unavailable") {
      return {
        message: "The group service is not available on this machine yet (HTTP 404). Nothing was changed."
      };
    }
    if (result.kind === "failed" && result.status === 403) {
      return {
        message:
          "Only a group admin can do that on this group. Ask an admin for a pairing code and redeem it from the group panel."
      };
    }
    return {
      message: `The group host refused this ${action}: ${result.kind === "failed" ? result.reason : "no answer"}.`
    };
  };

  /** Re-read membership after a create/join so the panel never claims a state the host did not confirm. */
  const confirmJoined = async () => {
    const status = await readGroupStatus(fetchFn);
    if (status.kind === "joined") onJoined(status.group);
    else if (status.kind === "not_joined") setError({ message: "The group host answered the request but still reports this machine as not joined. Reload and try again.", retry: () => void onRetryStatus() });
    else setError({ message: `The group request may have succeeded, but the membership read failed: ${status.reason}.`, retry: () => void onRetryStatus() });
  };

  const run = async (work: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await work();
    } finally {
      setBusy(false);
    }
  };

  const submitCreate = () => {
    const name = groupName.trim();
    if (name === "") return;
    void run(async () => {
      const result = await groupAction("/api/group/create", { name }, fetchFn);
      if (result.kind === "ok") {
        await confirmJoined();
        return;
      }
      setError({ ...failureOf("create", result), retry: () => submitCreate() });
    });
  };

  const submitJoin = () => {
    const host = joinHost.trim();
    const code = joinCode.trim();
    if (host === "" || code === "") return;
    if (!isGroupAddress(host)) {
      setJoinAddressInvalid(true);
      setError({
        message:
          "The group address must be the group host's 64-character peer id (hex digits), shown in its Group panel. An IP address or port is not a group address. Nothing was sent."
      });
      return;
    }
    setJoinAddressInvalid(false);
    void run(async () => {
      const result = await groupAction("/api/group/join", { host_peer_id: host, code }, fetchFn);
      if (result.kind === "ok") {
        await confirmJoined();
        return;
      }
      setError({ ...failureOf("join", result), retry: () => submitJoin() });
    });
  };

  const submitEnroll = () => {
    void run(async () => {
      const result = await groupAction("/api/group/enroll", {}, fetchFn);
      if (result.kind === "ok") {
        const parsed = codeField(result.value);
        setEnroll({
          host: parsed.host ?? group?.host ?? "—",
          code: parsed.code,
          expiresAtMs: parsed.expiresAtMs
        });
        return;
      }
      setError({ ...failureOf("enroll", result), retry: () => submitEnroll() });
    });
  };

  const submitPairIssue = () => {
    void run(async () => {
      const result = await groupAction("/api/group/pair", {}, fetchFn);
      if (result.kind === "ok") {
        const parsed = codeField(result.value);
        setPairing({
          code: parsed.code,
          host: parsed.host ?? group?.host ?? "—",
          expiresAtMs: parsed.expiresAtMs
        });
        return;
      }
      setError({ ...failureOf("admin pairing", result), retry: () => submitPairIssue() });
    });
  };

  const submitPairRedeem = () => {
    const code = pairCode.trim();
    if (code === "") return;
    void run(async () => {
      const result = await groupAction("/api/group/pair/redeem", { code }, fetchFn);
      if (result.kind === "ok") {
        setPairCode("");
        setNotice("Pairing code redeemed. This machine is now a group admin.");
        await onChanged();
        return;
      }
      setError({ ...failureOf("pairing code", result), retry: () => submitPairRedeem() });
    });
  };

  const submitRename = () => {
    const name = renameTo.trim();
    if (name === "") return;
    void run(async () => {
      const result = await groupAction("/api/group/rename", { name }, fetchFn);
      if (result.kind === "ok") {
        setNotice(`Group renamed to "${name}".`);
        setSub("main");
        onChanged();
        return;
      }
      setError({ ...failureOf("rename", result), retry: () => submitRename() });
    });
  };

  const submitLeave = () => {
    void run(async () => {
      const result = await groupAction("/api/group/leave", {}, fetchFn);
      if (result.kind === "ok") {
        onLeft();
        return;
      }
      setError({ ...failureOf("leave", result), retry: () => submitLeave() });
    });
  };

  const content = () => {
    if (view === "mcp") {
      return (
        <>
          <McpClientsCard
            localEndpoint={localEndpoint}
            tokenFile={snapshot?.tokenFile ?? null}
            tokenCommand={snapshot?.tokenCommand ?? null}
            group={group}
            groupEndpoint={groupEndpoint}
            slot="panel"
          />
          <p className="lf-muted">
            Tokens are AI-client credentials: the page itself needs no sign-in, and nothing here
            signs the operator in.
          </p>
        </>
      );
    }

    // ── Not joined: create or join ──────────────────────────────────────────────────────────
    if (group === null) {
      if (unreachable) {
        return (
          <>
            <GroupError
              slot="group"
              message={`The group host did not answer${downColon}. Local machine tabs still work.`}
              onRetry={onRetryStatus}
            />
            <p className="lf-muted">No cached group facts are available; once the host answers, the group appears here.</p>
          </>
        );
      }
      const createForm = (
        <form
          className="lf-form"
          onSubmit={(event) => {
            event.preventDefault();
            submitCreate();
          }}
        >
          <label>
            <span>Group name</span>
            <input
              value={groupName}
              onChange={(event) => setGroupName(event.target.value)}
              placeholder="e.g. home"
              aria-label="Group name"
              disabled={busy}
            />
          </label>
          <button type="submit" className="lf-btn lf-btn-primary" disabled={busy || groupName.trim() === ""}>
            {busy ? "Working…" : "Create a group"}
          </button>
        </form>
      );
      const joinForm = (
        <form
          className="lf-form"
          onSubmit={(event) => {
            event.preventDefault();
            submitJoin();
          }}
        >
          <label>
            <span>Group address</span>
            <input
              value={joinHost}
              onChange={(event) => {
                setJoinHost(event.target.value);
                setJoinAddressInvalid(false);
              }}
              placeholder="64-character peer id of the group host"
              aria-label="Group address"
              aria-invalid={joinAddressInvalid || undefined}
              autoComplete="off"
              spellCheck={false}
              disabled={busy}
            />
            <span className="lf-muted lf-field-help">The host machine&rsquo;s 64-character peer id, shown in its Group panel.</span>
          </label>
          <label>
            <span>One-time code</span>
            <input
              value={joinCode}
              onChange={(event) => setJoinCode(event.target.value)}
              placeholder="Code from an admin"
              aria-label="One-time code"
              spellCheck={false}
              disabled={busy}
            />
          </label>
          <button type="submit" className="lf-btn lf-btn-primary" disabled={busy || joinHost.trim() === "" || joinCode.trim() === ""}>
            {busy ? "Working…" : "Join a group"}
          </button>
        </form>
      );
      return (
        <>
          {error !== null && <GroupError slot="group" message={error.message} onRetry={error.retry} />}
          {view === "create" ? (
            <section className="lf-panel-section" aria-labelledby="lf-create-group">
              <h3 id="lf-create-group">Create a group</h3>
              <p className="lf-muted">
                Make this machine the group host. Other machines join with this group&rsquo;s
                address and a one-time code. This machine becomes the first admin.
              </p>
              {createForm}
            </section>
          ) : view === "join" ? (
            <section className="lf-panel-section" aria-labelledby="lf-join-group">
              <h3 id="lf-join-group">Join a group</h3>
              <p className="lf-muted">
                Enter the group address shown in the group host&rsquo;s Group panel and a one-time
                code from an admin. This machine appears in the group and gains the Fleet pages.
              </p>
              {joinForm}
            </section>
          ) : (
            <>
              <section className="lf-panel-section" aria-labelledby="lf-create-group">
                <h3 id="lf-create-group">Create a group</h3>
                <p className="lf-muted">
                  Make this machine the group host; others join with its group address and a one-time code.
                </p>
                {createForm}
              </section>
              <section className="lf-panel-section" aria-labelledby="lf-join-group">
                <h3 id="lf-join-group">Join a group</h3>
                <p className="lf-muted">
                  Enter the group address shown in the host&rsquo;s Group panel and a one-time code from an admin.
                </p>
                {joinForm}
              </section>
              <p className="lf-muted">
                A group is private and self-hosted: one of your machines runs the group host, and
                the others join with its group address and a one-time code. There is no account
                and no public console.
              </p>
            </>
          )}
        </>
      );
    }

    // ── Joined (or cached unreachable): group facts, members, endpoints and actions ─────────
    if (sub === "add") {
      return (
        <>
          <button type="button" className="lf-back" onClick={() => { setSub("main"); setError(null); setEnroll(null); }}>← Group panel</button>
          <h3>Add machine</h3>
          <p className="lf-muted">
            On the new machine, open Summrise and choose <strong>Join a group</strong>, then enter
            this group address and the one-time code below. The code is single use and expires shortly.
          </p>
          {error !== null && <GroupError slot="group" message={error.message} onRetry={error.retry} />}
          {enroll === null ? (
            <div className="lf-actions-row">
              <button type="button" className="lf-btn lf-btn-primary" disabled={busy || !admin || unreachable} onClick={submitEnroll}>
                {busy ? "Creating code…" : "Create join code"}
              </button>
              {!admin && <span className="lf-gated-note">Only a group admin can create a join code.</span>}
            </div>
          ) : (
            <div className="lf-code-result" data-lf-enroll-code>
              <dl className="lf-facts">
                <div><dt>Group address</dt><dd><code>{enroll.host}</code></dd></div>
                <div><dt>One-time code</dt><dd><code data-lf-enroll-code-value>{enroll.code === "" ? "—" : enroll.code}</code></dd></div>
              </dl>
              <p className="lf-muted">{expirySentence(enroll.expiresAtMs)}</p>
              <div className="lf-actions-row">
                <button type="button" className="lf-btn" onClick={() => setEnroll(null)}>Create another code</button>
                <button type="button" className="lf-btn lf-btn-primary" onClick={() => { setSub("main"); setEnroll(null); }}>Done</button>
              </div>
            </div>
          )}
        </>
      );
    }

    if (sub === "pair") {
      return (
        <>
          <button type="button" className="lf-back" onClick={() => { setSub("main"); setError(null); setPairing(null); }}>← Group panel</button>
          <h3>Admin pairing</h3>
          <p className="lf-muted">
            An admin issues a one-time pairing code and enters it on the machine that should become
            admin. Pairing is local to the machines: it is not a browser sign-in and not an AI token.
          </p>
          {error !== null && <GroupError slot="group" message={error.message} onRetry={error.retry} />}
          {notice !== null && <p className="lf-notice" role="status">{notice}</p>}
          {admin && (
            <section className="lf-panel-section" aria-labelledby="lf-pair-issue">
              <h4 id="lf-pair-issue">Issue a code (admin)</h4>
              {pairing === null ? (
                <div className="lf-actions-row">
                  <button type="button" className="lf-btn" disabled={busy || unreachable} onClick={submitPairIssue}>
                    {busy ? "Issuing…" : "Issue pairing code"}
                  </button>
                </div>
              ) : (
                <div className="lf-code-result" data-lf-pair-code>
                  <dl className="lf-facts">
                    <div><dt>Group address</dt><dd><code data-lf-pair-host="true">{pairing.host === "" ? "—" : pairing.host}</code></dd></div>
                    <div><dt>Pairing code</dt><dd><code data-lf-pair-code-value="true">{pairing.code === "" ? "—" : pairing.code}</code></dd></div>
                  </dl>
                  <p className="lf-muted">{expirySentence(pairing.expiresAtMs)}</p>
                  <button type="button" className="lf-btn lf-btn-small" onClick={() => setPairing(null)}>Issue another</button>
                </div>
              )}
            </section>
          )}
          {!admin && (
            <p className="lf-gated-note">
              Only a group admin can issue a pairing code. Enter the code an admin gives you below to
              make this machine a group admin.
            </p>
          )}
          <section className="lf-panel-section" aria-labelledby="lf-pair-redeem">
            <h4 id="lf-pair-redeem">Redeem admin pairing code</h4>
            <form
              className="lf-form lf-form-row"
              onSubmit={(event) => {
                event.preventDefault();
                submitPairRedeem();
              }}
            >
              <label>
                <span>Pairing code</span>
                <input
                  value={pairCode}
                  onChange={(event) => setPairCode(event.target.value)}
                  placeholder="Code from an admin"
                  aria-label="Pairing code"
                  spellCheck={false}
                  disabled={busy || unreachable}
                />
              </label>
              <button type="submit" className="lf-btn" disabled={busy || unreachable || pairCode.trim() === ""}>
                {busy ? "Working…" : "Redeem pairing code"}
              </button>
            </form>
          </section>
        </>
      );
    }

    if (sub === "rename") {
      return (
        <>
          <button type="button" className="lf-back" onClick={() => { setSub("main"); setError(null); }}>← Group panel</button>
          <h3>Rename group</h3>
          <p className="lf-muted">The new name updates the topbar chip, the rail footer and every page that names the group.</p>
          {error !== null && <GroupError slot="group" message={error.message} onRetry={error.retry} />}
          <form
            className="lf-form"
            onSubmit={(event) => {
              event.preventDefault();
              submitRename();
            }}
          >
            <label>
              <span>Group name</span>
              <input
                value={renameTo}
                onChange={(event) => setRenameTo(event.target.value)}
                aria-label="New group name"
                disabled={busy || !admin || unreachable}
              />
            </label>
            <div className="lf-actions-row">
              <button type="submit" className="lf-btn lf-btn-primary" disabled={busy || !admin || unreachable || renameTo.trim() === ""}>
                {busy ? "Saving…" : "Save group name"}
              </button>
              <button type="button" className="lf-btn" onClick={() => setSub("main")}>Cancel</button>
              {!admin && <span className="lf-gated-note">Only a group admin can rename the group.</span>}
            </div>
          </form>
        </>
      );
    }

    if (sub === "leave") {
      return (
        <>
          <button type="button" className="lf-back" onClick={() => { setSub("main"); setError(null); }}>← Group panel</button>
          <h3>Leave group &ldquo;{group.name}&rdquo;?</h3>
          <p className="lf-muted">
            This machine leaves the group and returns to Local only. Its local data, sessions and
            files stay here; the Fleet pages disappear and group AI tokens stop reaching it.
          </p>
          {error !== null && <GroupError slot="group" message={error.message} onRetry={error.retry} />}
          <div className="lf-actions-row">
            <button type="button" className="lf-btn lf-btn-danger" disabled={busy || unreachable} onClick={submitLeave}>
              {busy ? "Leaving…" : "Confirm leave"}
            </button>
            <button type="button" className="lf-btn" onClick={() => setSub("main")}>Cancel</button>
          </div>
        </>
      );
    }

    return (
      <>
        {unreachable && (
          <GroupError
            slot="group"
            message={`The group host did not answer${downColon}. Showing the last cached group info; local machine tabs still work.`}
            onRetry={onRetryStatus}
          />
        )}
        {error !== null && <GroupError slot="group" message={error.message} onRetry={error.retry} />}
        {notice !== null && <p className="lf-notice" role="status">{notice}</p>}
        <div className="lf-group-head">
          <span className={"lf-pill " + (unreachable ? "lf-pill-warn" : "lf-pill-ok")}>
            <span className={"lf-dot " + (unreachable ? "lf-dot-warn" : "lf-dot-ok")} aria-hidden="true" />
            {unreachable ? "Group unreachable" : "Online"}
          </span>
          <span className="lf-muted">{membersSentence(group.members)}</span>
        </div>
        <GroupFacts group={group} thisId={facts.id} thisName={facts.name} />
        <div className="lf-mcp-lines">
          <div>
            <span className="lf-label">MCP (this machine)</span>
            <code data-lf-mcp-local="true">{localEndpoint}</code>
            <span className="lf-muted"> · device token</span>
          </div>
          <div>
            <span className="lf-label">MCP (all machines)</span>
            <code data-lf-mcp-group="true">{groupEndpoint}</code>
            <span className="lf-muted"> · fleet token</span>
          </div>
        </div>
        <section className="lf-panel-section" aria-labelledby="lf-group-members-title">
          <h3 id="lf-group-members-title">Members</h3>
          {group.members.length === 0 ? (
            <p className="lf-muted">The host did not list this group&rsquo;s members.</p>
          ) : (
            <ul className="lf-member-list" data-lf-member-list="true">
              {group.members.map((member) => (
                <li key={member.id}>
                  <span className="lf-member-name">{member.name}</span>
                  <span className={"lf-pill " + (member.online ? "lf-pill-ok" : "lf-pill-off")}>
                    <span className={"lf-dot " + (member.online ? "lf-dot-ok" : "lf-dot-off")} aria-hidden="true" />
                    {member.online ? "Online" : "Offline"}
                  </span>
                  <span className="lf-muted">{roleLabel(member.role)}</span>
                  {member.id === facts.id && <span className="lf-tag">this machine</span>}
                  {!member.online && member.lastSeenMs !== null && (
                    <span className="lf-muted">last seen {age(Math.max(0, Date.now() - member.lastSeenMs))} ago</span>
                  )}
                </li>
              ))}
            </ul>
          )}
        </section>
        <div className="lf-panel-actions">
          <button type="button" className="lf-btn" disabled={!admin || unreachable} title={admin ? undefined : "Only a group admin can add a machine."} onClick={() => { setError(null); setSub("add"); }}>Add machine</button>
          <button
            type="button"
            className="lf-btn"
            disabled={unreachable}
            title={admin ? "Issue or redeem admin pairing codes." : "Redeem a pairing code from an admin to make this machine an admin."}
            onClick={() => { setError(null); setSub("pair"); }}
          >
            {admin ? "Admin pairing" : "Redeem admin pairing code"}
          </button>
          <button type="button" className="lf-btn" disabled={!admin || unreachable} title={admin ? undefined : "Only a group admin can rename the group."} onClick={() => { setError(null); setSub("rename"); }}>Rename group</button>
          <button type="button" className="lf-btn lf-btn-danger" disabled={unreachable} onClick={() => { setError(null); setSub("leave"); }}>Leave group</button>
        </div>
        {!admin && (
          <p className="lf-gated-note">
            You are a member of this group: group info and Fleet are read-only for administration.
            An admin can issue a pairing code; redeem it from the group panel to make this machine an admin.
          </p>
        )}
      </>
    );
  };

  return (
    <Modal title={title} onClose={onClose} initialFocus={closeRef}>
      <div className="lf-group-panel" data-lf-group-panel="true">
        {busy && <p className="sr-only" role="status">Working…</p>}
        {content()}
        <div className="lf-modal-foot">
          <button type="button" className="lf-btn" ref={closeRef} onClick={onClose}>Close</button>
        </div>
      </div>
    </Modal>
  );
}
