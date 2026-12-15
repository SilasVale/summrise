import { useState } from "react";
import type { Created } from "./api";
import { clientConfig } from "./clientConfig";
import { copyText } from "./copy";
import { clockTime, exactMoment, isoDate } from "./format";
import { tokenScope } from "./tokenScopes";

/**
 * The one result a mint or a rotate leaves: the token (shown once) and ONE ready-to-paste client
 * configuration carrying it.
 *
 * **ONE COPY, AND IT COPIES THE USABLE ARTIFACT.** The block used to show the token with its own
 * Copy beside a second Copy for a configuration that still said `<token>`, so the shortest path
 * ended with two copies for one credential and a hand edit. The configuration is the artifact a
 * client consumes; the token stays on screen as text for a reader who wants it, and the single
 * button copies the configuration with the real value in it.
 */
export function CreatedToken({
  created,
  onDismiss,
  dismissLabel = "Create another"
}: {
  created: Created;
  onDismiss?: () => void;
  dismissLabel?: string;
}) {
  const [copied, setCopied] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const fleet = tokenScope(created) === "fleet";
  const url = fleet
    ? `${location.origin}/mcp/all`
    : `${location.origin}/mcp/${created.device_id}`;
  const config = clientConfig("dsh", url).replace("<token>", created.token);

  const copy = async () => {
    if (await copyText(config)) {
      setCopied(true);
      setNotice(null);
    } else {
      setNotice(
        "Could not copy: the browser blocked the clipboard. Select the text and copy it manually, or allow clipboard access."
      );
    }
  };

  return (
    <div className="created-token">
      <p className="token-warning">Copy this token now. It is not shown again.</p>
      <div className="endpoint-row">
        <code className="endpoint mono">{created.token}</code>
      </div>
      {/* THE RESULT NAMES THE EXPIRY IT WAS GIVEN. The rotate dialog states the policy; this is
          the moment the server answered with. The list's date-only cell hides a change inside
          the same day, so the result states the day and the local clock, with the exact instant
          in the title and the UTC in `dateTime`. */}
      <p className="hint">
        {created.expires_at_ms == null ? (
          "This token never expires."
        ) : (
          <>
            This token expires{" "}
            <time
              dateTime={new Date(created.expires_at_ms).toISOString()}
              title={exactMoment(created.expires_at_ms)}
            >
              {isoDate(created.expires_at_ms)} {clockTime(created.expires_at_ms)}
            </time>
            .
          </>
        )}
      </p>
      <pre className="config">{config}</pre>
      {notice && <p className="error" role="alert">{notice}</p>}
      <div className="connect-actions">
        <button type="button" onClick={() => void copy()}>
          {copied ? "Copied" : "Copy client config"}
        </button>
        {onDismiss && (
          <button type="button" onClick={onDismiss}>
            {dismissLabel}
          </button>
        )}
      </div>
    </div>
  );
}
