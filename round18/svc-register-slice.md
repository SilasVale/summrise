# R31 service-registration slice (A3/A4, second slice)

## Identity
- Branch `feat/r31-service-register`, worktree `.superpowers/worktrees/r31-service-register`, single writer.
- Base `origin/main` = `9b9e6f56` ("fix(console-web): raise the segmented label to AA on the recessed track (#186)"), which carries the first slice `6b641bd0` (`ServiceName` + `ServiceDirectory`).
- Code commit `035fe05ba8bef04004f38d213f265e68a611d043`; PR #189 (<https://github.com/SilasVale/summrise/pull/189>); merge sha `PENDING` (CI run `47923903613` queued on the first head).

## Wire shape (device -> console)
The device's status frame - the unsolicited frame it already sends on connect and every 60 s - gains one
additive, optional member; no new frame kind and no new transport:

    {"host": {...}, "update": {...}, "channel_gap_ms": 41000,
     "services": {"v": 1, "names": ["browser", "files", "terminal", ...]}}

- `summrise_protocol::ServiceRegistration` (`device/protocol/src/service.rs`): `v: u8`
  (`SERVICE_REGISTRATION_VERSION = 1`, serde-defaulted) and `names: Vec<ServiceName>`
  (serde-defaulted, `deserialize_with = "bounded_names"`).
- Each name is a `ServiceName`, so it is re-validated on read, never trusted from the wire. The list
  is bounded at `MAX_SERVICES_PER_REGISTRATION = 64` while it is deserialized.
- **Both directions stay compatible.** An old device sends no `services` member: the console reads
  none and its row is exactly the row it served before. An old console ignores a member it does not
  know: `deliver` reads only the members it knows, and serde ignores unknown ones. A registration
  whose `v` this build does not know is ignored whole; a malformed name or an over-bound list refuses
  the whole registration (never half of it).
- The device's names are its capability groups, read from `summrise_core::registry::CAPABILITIES`
  (`files`, `memory`, `terminal`, `browser`, `monitor`, `runs`, `system`, `host`, `screen`,
  `forward`, `state`, `journal`, `plugins`, `txn`) - the device's one declaration of what it
  serves, not a second list that could drift.

## Lifecycle (console)
- `ChannelRegistry` holds `directory: Mutex<ServiceDirectory>` (`device/console/src/channels.rs`).
- A status frame's registration is applied by `register_services` only from the live channel
  generation (a late frame from a replaced socket cannot register). `ServiceDirectory::replace`
  makes the frame the device's whole claim: a reconnect that offers less keeps nothing old.
- `open` (a first channel or a replacement) clears the device's row; `close` (only when the closing
  generation was the live one) and `disconnect` (operator revoke) remove it.
- Expiry: a channel silent past the presence window is not online, so `services()` drops its row and
  serves nothing until the device speaks again - a half-open socket cannot keep serving names.
- Read-only listing: `GET /fleet`'s `DeviceView.services` (sorted, omitted when empty), fed from the
  directory. No new public route was invented; `/fleet` is the operator list that already serves the
  per-device channel facts.

## Tests
- Protocol: 5 new unit tests (`registration_is_a_versioned_bounded_list_of_names`,
  `registration_revalidates_every_name_on_read`, `registration_refuses_more_names_than_the_cap`,
  `registration_without_names_reads_as_empty`, `an_unknown_version_is_not_understood`).
- Directory: 4 new unit tests (`replace_is_the_whole_claim_not_an_extension`,
  `replace_with_nothing_removes_the_row`, `a_refused_replace_keeps_the_previous_set`,
  `remove_forgets_the_row_and_its_names`).
- Channels: 9 new unit tests (`a_status_frame_carries_a_service_registration`,
  `a_frame_without_services_is_an_older_device_not_an_error`,
  `an_old_reader_sees_the_old_sections_unchanged`, `a_malformed_name_refuses_the_whole_registration`,
  `an_unknown_registration_version_is_ignored`, `a_channel_registers_services_and_loses_them_on_close`,
  `a_reconnect_replaces_the_previous_registration`, `services_expire_with_presence`,
  `a_registration_over_the_cap_keeps_the_previous_set`).
- Device: 1 new host test (`the_frame_registers_the_capability_service_names`).
- Console integration (`console/tests/console.rs`):
  `a_device_registers_services_on_its_channel_and_they_leave_with_it` - an old-style host frame
  lists no services, a registration lists them on `/fleet`, a malformed one changes nothing, a
  replacement channel's claim replaces the old set, and a dropped socket takes them away.

## Acceptance
From `device/`, all exit 0:

- `cargo test -p summrise-protocol` - 20 unit + 5 golden, 0 failed.
- `cargo test -p summrise-console` - 384 lib + 315 integration (2 ignored) + 16 + 7 + 1, 0 failed.
- `cargo test -p summrise-device --bin summrise-device host::` - 39 passed, 0 failed.
- `cargo test -p summrise-device --bin summrise-device console::` - 43 passed, 0 failed.
- `cargo fmt --check` - clean.
- `cargo clippy -p summrise-console -p summrise-protocol -p summrise-device --all-targets -- -D warnings` - clean.

The full three-package run (`cargo test -p summrise-console -p summrise-protocol -p summrise-device`)
is green for console and protocol and for the device suites this slice touches, but the device
binary as a whole reports **1355 passed / 19 failed**: every failure is a browser-launch
environment failure (`chrome did not answer http://127.0.0.1:<port>/json/version within 60000 ms;
chrome is still running; no stderr output`) in `capabilities::browser`, `panel_browser_api` and one
`browser_tools_round_trip_through_mcp` - none of them reads the service registration, and two
Chrome processes from other worktrees were already running on the host. They are recorded as
pre-existing/environmental, not as this slice's state.

## Follow-ups
- A4: resolve a name to a device for routing, and scope the directory by workspace (§9: never return
  another workspace's nodes). `ServiceDirectory::resolve` is the primitive and has no caller yet.
- The page's device picker can read `/fleet`'s `services` to offer a name instead of an id.
