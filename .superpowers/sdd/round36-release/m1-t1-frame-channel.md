# M1-T1 — frame channel evidence (task-592)

- Owner: `m1-t1-frame-channel`. Worktree: `.superpowers/worktrees/m1-t1-frame-channel`, branch `feat/m1-t1-frame-channel`, base green main `b107b8b3836f8e37815739fd99b27609382ec101`. Commit only, **no push**.
- Write scope honoured: new `device/device/src/browse/ops_frames.rs`, `device/console/src/ops/frames.rs` (M0 stub replaced), plus one-line module registration in `device/device/src/browse/mod.rs` (required for the new Rust module to compile). **No `http.rs` router file touched** (`git diff --cached --name-only | grep -c http.rs` = 0). M0-T4's registered `.route("/ops/frames", get(ops::frames::handle))` delegates unchanged.

## Diff stat (staged)

```
 device/console/src/ops/frames.rs       | 513 ++++++++++++++++++-
 device/device/src/browse/mod.rs        |   1 +
 device/device/src/browse/ops_frames.rs | 907 +++++++++++++++++++++++++++++++++
 3 files changed, 1410 insertions(+), 11 deletions(-)
```

## What shipped

- **Device** (`ops_frames.rs`): CDP `Page.startScreencast` driver (native resolution `maxWidth/maxHeight=0`, `everyNthFrame=1`, bounded ack/start/stop); 2 MiB **encoded** frame ceiling (decoded RGBA is memory-only, not the ceiling); 1 GiB RSS guard; 4 decoded / 16 encoded in-flight rings; every drop emits explicit `gap` + `degraded.reason`; four labelled fallback tiers (`webcodecs-h264 → ws-h264-annexb → ws-jpeg → poll-1500`, last labelled "polled, not live"); pinned pack resolver (`158.0.8120.0`, `<install>/browser/current/chrome-headless-shell[.exe]`) whose absence is E6 `no-managed-chrome`. No artificial low-fps cap; measured fps/drop/bandwidth/RSS struct published alongside frames.
- **Console** (`ops/frames.rs`): WS `/ops/frames` relay in the already-registered namespaced module; bounded (256) in-module broadcast hub with one `gap` on lag; re-checks the `/ops` capability gate (`capability::authorize`) and redacts at publish for `ops:view:redacted` (blanked `frame.data`, `blank:true`, `redacted:["frame.data"]`); takeover (`ops:takeover`) rechecked at use time for `{target:...}`; E6 relayed then clean close. The M0-T4 middleware performs the durable audit for every subscribe/refusal; legacy paths remain pass-through. A plain non-upgraded GET keeps the M0 `not_implemented` 501 answer (M0-T4 router test stays green).

## Gates (all serialized: `CARGO_BUILD_JOBS=1 nice -n 10`, `--offline`)

| Gate | Command | Result |
| --- | --- | --- |
| Device new module | `cargo test --offline -p summrise-device browse::ops_frames` | 10/10 pass |
| Device browse suite (new + existing) | `cargo test --offline -p summrise-device browse::` | 39/39 pass (10 new + 29 existing) |
| Console new module | `cargo test --offline -p summrise-console ops::frames` | 9/9 pass (8 new + 1 M0 stub) |
| M0 router regressions | `cargo test --offline -p summrise-console real_router_resumes_only_the_requested_device` / `... stubs_keep_route_semantics_without_frame_bytes` | 1/1 + 1/1 pass (plain GET still 501) |
| Format | `cargo fmt --all && cargo fmt --all -- --check` | exit 0 |
| Clippy | `cargo clippy --offline -p summrise-device -p summrise-console --all-targets -- -D warnings` | exit 0, no warnings |

Logs: `/tmp/m1t1-device-browse-tests.log`, `/tmp/m1t1-console-tests.log`, `/tmp/m1t1-final-tests.log`, `/tmp/m1t1-fmt-clippy.log`.

## Honest partials

- No Chrome, no real device and no fps measurement here (M1-T3 owns 9VH92BJ/84T3LIN). The ≈25–30 fps@1080p HW-H.264 figure remains a hypothesis; no local number is device-verified.
- The CDP driver's wire parameters and budget decisions are unit-tested without a browser; a real `Page.startScreencast` handshake/frame pump is not exercised locally (Chrome-only). On non-Unix hosts local RSS reads `0` ("unknown"); the 1 GiB guard is enforced on injected measured RSS.
- The console relay hub is process-local/bounded and forgets everything on restart; the upstream device feed is attached by later M1 wiring (no router/state edits in this task). The WS upgrade handshake is not driven locally; protocol logic, capability, gap/lag and E6 paths are pure-tested, and the M0 router test covers the plain-GET path.

## Exact frame-message contract for M1-T2

Transport: `WS(S) /ops/frames?target=<session|page>&mode=live&codec=h264|jpeg`, subprotocol `ops.frames.v1`. Text frames, JSON. Frame bytes never ride the event channel.

Server → viewer (one JSON text frame; matches master §6 `frame:{frame_id,ts,keyframe,gen,w,h,codec,bytes}` plus explicit `gap`/`degraded`):

```json
{
  "frame": {
    "frame_id": "dev:1:42", "ts": 1700000000000, "seq": 42,
    "keyframe": true, "gen": 7, "w": 1920, "h": 1080,
    "codec": "h264", "bytes": 1048576, "data": "<base64 of the encoded frame bytes>"
  },
  "transport": "webcodecs-h264",
  "label": "live · WebCodecs H.264",
  "gap": null,
  "degraded": null,
  "empty_state": null
}
```

- `ts` = epoch ms (u64); `seq` = u64 monotonic within `gen`; `gen` changes on target switch (discard late frames, dedup by `frame_id`); `bytes` = **encoded** length ≤ 2097152 (2 MiB); `data` is base64 of encoded bytes.
- `transport` ∈ `webcodecs-h264 | ws-h264-annexb | ws-jpeg | poll-1500`; `label` is the operator-facing text; `poll-1500` label is exactly `polled, not live · 1.5 s`. `codec` ∈ `h264 | jpeg | none`.
- `gap` (present only when frames are missing): `{"from_seq":2,"to_seq":4,"count":3,"reason":"frame-gap|frame-overrun|rss-guard|encoded-ring-full|decoded-ring-full"}`; relay-only lag/rejection gaps: `{"count":<n>,"reason":"relay_lag"}` or `{"reason":"relay_rejected","detail":"frame_malformed|frame_overrun"}`.
- `degraded` (present only with a step-down): `{"reason":"memory-pressure|encoded-frame-ceiling|backpressure","transport":"<new tier>","label":"<new label>"}`.
- A dropped frame is sent as `gap`+`degraded` with `frame.bytes=0` and empty `frame.data` — never a silent omission.
- Redacted viewer gets `frame.data=""`, `frame.bytes=0`, plus `blank:true`, `redacted:["frame.data"]`, `viewer:<id>`, `transport_gate:"ops_view_granted"`.
- First message is `{"hello":{"route":"/ops/frames","viewer":..,"redacted":bool,"queued":256,"target":..,"protocol":"ops.frames.v1"}}`.

Viewer → relay: `{"keyframe":true}` (request keyframe), `{"pause":true|false}` (relay stops/starts forwarding), `{"target":"<id>"}` (needs `ops:takeover`, else `{"error":"capability_refused","required":"ops:takeover"}`). Ack: `{"control":"keyframe|pause|target","applied":true}`.

Missing pack: instead of frames, one `{"empty_state":{"code":"E6-no-managed-chrome","key":"E6","detail":"No managed Chrome pack on this machine. Install the pack to see a live viewport.","remedy":"How to install"},"transport":"none","label":"no managed Chrome pack"}` then a clean close. UI must render the install empty state — no dead buttons. Device `/ops/frame` seam already returns HTTP 503 `E6-no-managed-chrome` in M0. A plain HTTP GET of `/ops/frames` (no WS upgrade) remains 501 `not_implemented` per M0-T4.
