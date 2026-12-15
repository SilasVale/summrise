// Flag-off preservation guard: the legacy return subtree may only be one of the tails accepted
// below, and every accepted tail names the commit that justifies it. The hash covers the whole
// tail from the legacy shell return to EOF, so no copy or helper drift can pass silently.
//
// R40 replaced the single pinned hash with this ledger: R36 a11y S3 (the breadcrumb becomes a
// named navigation landmark) and R37 workspace admin (WorkspaceAdmin mounts on the Access page)
// each changed the legacy page on purpose, and one constant turned both PRs red and made them
// fight over one line. Adding an entry is the deliberate act a rebaseline requires; prune an
// entry once its tail is no longer reachable from main.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const here = path.dirname(fileURLToPath(import.meta.url));
const MARKER = '  return (\n    <div className="shell workspace-frame"';

// Each tail is the sha256 of App.tsx from MARKER to EOF. Keep the list ordered oldest first and
// put the commit that justifies a new tail in `why`, not just a PR number.
const ACCEPTED_TAILS: readonly { sha: string; why: string }[] = [
  {
    sha: "4a27b7e44f9cc4503152c92ba50e0e8d5afba5464293d1d8d3931aa66d9585a4",
    why: "C6 base, rebaselined by the round-21 one-noun sweep (device -> machine copy only)",
  },
  {
    sha: "9f04a64d4c4a3a9e0ef53a7b156127710d9eabf92b90bd32c52c896ec3fbfb62",
    why: "R36 a11y S3: the breadcrumb is a named navigation landmark (role=navigation) - 090ab56c",
  },
  {
    sha: "dae93214e88f508da74fc169830bcbc4c14922e8714b6f6b172c1b6b58ccbefb",
    why: "R37 workspace admin: the Access page mounts WorkspaceAdmin - 834d6069",
  },
  {
    sha: "fe4a38a4488d13a910687f836e38d0f4eb0bc9204e926d711c018090f664527d",
    why: "R36 a11y S3 (#198) rebased over R37 workspace admin (#202): named breadcrumb navigation + WorkspaceAdmin on Access - cc210cc6",
  },
  {
    sha: "70defa8354ae318194e70f09d93b8708bf5c50b79a528ccf7799bbfbb1214189",
    why: "R48 B3 service namespace: the page parses mcp:// selections and refuses a scheme at the wrong door (one alert strip for a refused selection) - 444f139d",
  },
  {
    sha: "73df66440ec24df7cd053e6d8ae548fb82812566767cfaffb86721d759e1bac8",
    why: "R48 C4-6 console web: the machine's page draws the workspace epoch, control delivery and the bounded windows from /health and /fleet - bfd745eb",
  },
  {
    sha: "dfb9c5fb0c10c8bedcc11096f47ee52a97bb11cd6b20aad87a0b0fde64c11d85",
    why: "Device 8->6: Overview and Memory are no longer tabs (Overview's facts moved to Machine/Home, Memory into Tools) and the tab strip no longer draws hidden-edge chevrons - fix/device-shell",
  },
  {
    sha: "87b472dcce268c653a9b4fb1e452637bd5d11abf909993bdd8ac0a9cee278016",
    why: "R48 a11y (b8200966) merged over R48 C4-6 console web (bfd745eb): the activity tab panel is not a tab stop of its own, and the machine page draws the epoch",
  },
  {
    sha: "d4231aa023d581def211b4078614a479e428fd7aec0b9aa2ae667ea13605d7ad",
    why: "Global MonitorChip mounts in the topbar and browserNotify opt-in alerts (3d2dbbc9)",
  },
  {
    sha: "12272b64d2cdcba600c6654a7bad91fb41c0f34a215bef383997851bba2091e2",
    why: "panel S3.5: the #updates deep link hands SystemPage its one-shot reveal request - task-158",
  },
  {
    sha: "e69f2873201f00e54939ff6d78d44b017289eff6f2c5af6c744476be010167eb",
    why: "Home's Connect a client opens the Clients and tokens half (fix/access-revoke)",
  },
  {
    sha: "bba667522410d2c8fdf603788fafaa2a067d3e1de3d9c8bf36ed3b37a9bacc24",
    why: "Device 8->6 (fix/device-shell a56e2a00) merged over the Stage 1 integration (flow-gate's Home Connect hunk): Overview and Memory are no longer tabs, Memory is a Tools section, and the tab strip draws no hidden-edge chevrons - integration/stage1",
  },
  {
    sha: "d71416deea10b8f26ff99ed2e5c0725dcdc97e462dd903c4a8386e08dc8a6bf1",
    why: "page-slots: Activity marks its header, status, error and content slots and adds the destination's purpose sentence (refactor/page-slots)",
  },
  {
    sha: "f6ebe348935c6015612038bd357e8c06bb4b4ad8e92749eda16068b92f207130",
    why: "page-slots on the integration after device-shell: the Device h1 names the destination and the machine is the status line, plus the slot markers - integration/stage1",
  },
  {
    sha: "2aab2051df1b83dff2564af7529e603576e732f20779ee0e6b6d6e20d3730170",
    why: "home first screen: the installer card moves to Access and Home's selected-machine summary is deleted - 25c96f73",
  },
  {
    sha: "308a5331fccd6ce182e9f7ef1efc1cf9e061bddd7a149c55e37827f06c3a7c17",
    why: "home-first-screen on the integration after device-shell and page-slots: the installer card moved to Access, Home's selected-machine summary is deleted, and the summary's Open door is gone - integration/stage1",
  },
  {
    sha: "3f221f53c2cac32ce408cd375b7adf4c49d7c7a23b51643d3b8922af4238894d",
    why: "the realtime push lane (refactor/realtime-push): the audit window is owned by /events, the fleet and token reads follow events with one documented fallback, and the token sheet tells the page its copy changed",
  },
  {
    sha: "f2489e0341ac4040a6a5ad5c27239ab3b55dda677259ad4a94b3ce1c19a405c9",
    why: "integration/stage3: realtime-push merged over the Stage 2 page (the 5 s sampler replaced by the event-driven fleet/token reads; the retired Overview render is gone)",
  },
  {
    sha: "d320cbe878c1dc38ad59495ce46acd19acd8f9e553534f3063cb1845b546e822",
    why: "copy-clarity batch 1: Access in plain words, machine/device nouns, and the Activity table's empty record offers Connect a client",
  },
  {
    sha: "a7b2d364d21270a272d38a542de8f00a1fec199b13b9a3ea53261ddf5574bf43",
    why: "copy-clarity batch 2: the empty states name an action, and the device shell passes Add a machine through",
  },
  {
    sha: "477f8ca4dd1695064b155d91f59f915dcd0dc60424c13a3b48c647817cb105f5",
    why: "copy-clarity batch 5: one noun for the machine and the token, the sign-in sentence in Activity, and verb-first chips",
  },
  {
    sha: "29fc391bcd68c2cd330473e5562f502fab50ecd31b0f363678297d1e5f8985f7",
    why: "integration/stage3: copy-clarity merged over the Stage 2 page (plain-word copy replayed on the final structure; Ops copy hunks dropped with the retired tree)",
  },
  {
    sha: "1c43de1de3ea832fe04eeba5205e35b0250e0087a5ad1bc185bd0bba8724d9dc",
    why: "history navigation: one address writer (doors push, switchers replace), the machine rides the fragment, the skip link focuses without an entry, overlays close on a position change - a04e7d93",
  },
  {
    sha: "66a2f6bf93eec9f57e8343ae2896499fefd474d2cd6a3160cef698b2b5303477",
    why: "integration/stage3: history-nav merged over the Stage 2 page (address writer and Back restore on the six-tab Device; the retired Overview tab's entries adapted to Terminal)",
  },
  {
    sha: "b44c673fbca096594752bd7ab1fa8893862dc1f6c4802b37e76c6e9f545f88dd",
    why: "the failure filters keep the day their count counted: the hub's day-failure door opens the exact scope it counted, and the table is handed the day's cut - c0c6a025",
  },
  {
    sha: "186169128317a09f945aea89b83a2b128a76050747f7391ab83835f9b508f377",
    why: "integration/stage3: failures-filter merged over the Stage 2 page (the day-failure doors keep the branch's full filter reset through enterActivity; the day window is half-open [midnight, now)) - fix/failures-filter 1e06451a",
  },
  {
    sha: "bde6afbed0720dc810e46f5228c6acb859dabdadb1eb14a19877bf270b833414",
    why: "fix/terminal-a11y: the phone bottom bar drops its aria-current while the drawer covers it, so one visible navigation set carries one marker - 56258070",
  },
  {
    sha: "6944eb0a7ad9a318e304724dcfc913039dbde04271558c8542bafed1a11ab3eb",
    why: "integration/stage3: terminal-a11y merged over the Stage 2 page (the bottom bar keeps PRIMARY_PAGES and drops its marker while the drawer covers it; screenReaderMode and the dialog fixes land on the surviving tree) - fix/terminal-a11y b22b7ec1",
  },
  {
    sha: "47a72ee048ec75fd0d9d18a0ff5b2a3f33fe5a43d6d5e1c9bfa8400f175d6a20",
    why: "activity-anatomy merged into integration/stage1 (stage4 6/18, tip 4936ea2c): Activity draws one status slot and a primary slot whose primary follows the state, and its filter fields are one disclosure (refactor/activity-anatomy)",
  },
  // The device-rest merge leaves App.tsx byte-identical to the activity base above: its tail is
  // already accepted. The branch's own tail is no longer reachable from the merged tree, and the
  // header says to prune an entry once its tail is unreachable, so no new entry is added.
  {
    sha: "dcc5de5f6bd65f5e9893ddd239900134c6a2b098489510c938af3b016f67636f",
    why: "Access page skeleton on the activity+device stack (refactor/access-anatomy eb98078a): PageHeading carries the policy status slot and the Allow a machine primary, WorkspaceAdmin reports its policy and opens the grant form on ask, onTokensChanged and AccessSetupCard kept - prep/access-anatomy",
  },
  {
    sha: "fea81be7763bbd24154c4fbc0b6736846b1d4be9316c10507e26bba3d236b9e4",
    why: "transplant/keyboard-nav: the phone drawer focuses the machine workspace when the rail has no current marker on a device page - 286366ab (fix/keyboard-nav) merged into integration/stage1 (stage4 16/18)",
  },
  {
    sha: "be05538f86a4d749d45a470aae1e3d2b2ac471366a22047bfa8f34f4a454de2e",
    why: "transplant/connect-single-path: Connect is a sheet only and AccessPage owns the credential registry (Connect a client door and the Access skeleton kept); the sheet opens on the credential half - 8e3689c0 (77a8401b transplanted) merged into integration/stage1 (stage4 17/18)",
  },
  {
    sha: "2bea3719279fa50f352fc9bc04a7a876d34b09a6d6793e74673d8188e1267632",
    why: "C5c-4 Access hub-only: local scope omits Access from the navigation and direct #access draws the hub-only card instead of mounting AccessPage - feat/c5c-4-access",
  },
];

describe("flag-off legacy page", () => {
  it("keeps the legacy return subtree on a reviewed tail", () => {
    const source = readFileSync(path.join(here, "App.tsx"), "utf8");
    const at = source.indexOf(MARKER);
    expect(at, "the legacy shell return still exists").toBeGreaterThan(0);
    const hash = createHash("sha256").update(source.slice(at)).digest("hex");
    const accepted = ACCEPTED_TAILS.find((tail) => tail.sha === hash);
    expect(
      accepted,
      `the legacy subtree changed to ${hash}; if the change is intended, add it to ACCEPTED_TAILS with the commit that justifies it`,
    ).toBeDefined();
  });
});
