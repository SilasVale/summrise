# Protocol reference: the versioned wire shapes

The versioned shapes the console, the device and the plugin host share, one section per
shape. The source of truth is the code, not this page: the types live in
`device/protocol/src/` (`service.rs`, `enrollment.rs`, `lib.rs`, `resolve.rs`, `route.rs`,
`principal.rs`), and the golden fixtures in `device/protocol/tests/fixtures/` are the byte
shapes both ends build against (`device/protocol/tests/golden.rs`). Where this page and the
code disagree, the code wins.

All shapes are JSON objects unless a section says otherwise. Optional members are omitted
when absent, never written as `null` - a `null` is a value a reader cannot tell from a
member it has not learned yet. Ids are lowercase hex of an exact length; uppercase, short
and long forms are all refused. Every reader re-validates on read: `serde` is the
transport, not the check, so a wire value cannot smuggle an unvalidated id, name or
unbounded list past the type.

The fixture excerpts below are abridged with `…`; the files in
`device/protocol/tests/fixtures/` are the exact bytes.

## Versioning rules

Every versioned shape carries a `v` member. Two rules decide what a reader does:

- **A missing `v` is decided per shape.** A *dual-read wrapper* carries the legacy shape
  unchanged when `v` is absent; a shape that only exists inside a member that is itself new
  refuses it, because there is no legacy spelling to fall back to.
- **An unknown `v` is refused whole.** A reader never partially decodes a shape it does not
  know: it does not read today's members into a shape whose meaning may have changed.

| Shape | Where `v` lives | `v` absent | Well-typed `v` that is not 1 |
|---|---|---|---|
| ServiceRef | the object | `Malformed` (no serde default; Resolve/RouteGrant report it) | accepted by serde; `understood()` is `false` |
| Enrollment | `enrollment.v` | legacy value carried unchanged; a non-object `enrollment` member is `Malformed` | `UnsupportedVersion` |
| TokenScope | the object | legacy scope, no claims | `UnsupportedVersion` |
| ControlState v1 | the object | `Malformed` | `UnsupportedVersion` |
| Resolve request | the object | legacy bare name | `UnsupportedVersion` |
| Resolve reply | the object | `Malformed` | `UnsupportedVersion` |
| RouteGrant v1 | the object | `Malformed` | `UnsupportedVersion` |
| PrincipalAssertion | the object | `UnsupportedVersion` | `UnsupportedVersion` |
| HolderProof | the object | `UnsupportedVersion` | `UnsupportedVersion` |

A `v` of the wrong JSON type is refused too; each section states the exact error. The
per-shape sections are authoritative for the details this table compresses.

## The `grant_epoch` sentinel

`grant_epoch` names the workspace's revocation epoch, and `0` is the deliberate
"no epoch claim" spelling, not a missing member: a signer that predates the field writes
it, so it keeps verifying.

- Enrollment, ControlState and RouteGrant accept `0` with no range check.
- TokenScopeClaims and PrincipalAssertion refuse it as `Malformed`: a token or a principal
  must name the epoch it was minted at.
- The device honours the sentinel: the grant's canonical message omits the signed epoch
  line for `0` (`device/core/src/grant.rs`), epoch admission returns before any pin check
  (`admit_epoch`, `device/device/src/node.rs`), and the maximum-age rule is skipped
  (`device/device/src/remote.rs`) - a credential that makes no revocation claim can be
  neither stale nor outlive one.

## ServiceUri and ServiceRef v1

`ServiceUri` is the canonical **text** spelling of a service address and carries no
version; `ServiceRef` is its versioned JSON form. The console parses a `ServiceUri` from
the aggregate MCP `device` argument and turns it into a `ServiceRef` before a resolve.

### ServiceUri

```
scheme://authority
```

- `scheme` is `mcp` or `panel`, matched ASCII case-insensitively and written lowercase.
- `authority` is a `ServiceName` (below).
- The canonical spelling is `scheme://authority` with the lowercase scheme; the authority
  is kept exactly as sent (it is already lowercase by the `ServiceName` rules).
- The characters `/ ? # @ % :` are reserved in the authority for a later version and are
  refused now, as is an empty authority.
- A value with no `://` is `NotAUri` - it is a bare name, not a broken URI, and the caller
  takes the legacy path.

Examples (from `service_uri.json`):

```
mcp://terminal
mcp://gpu-0.node-1
panel://0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
```

### ServiceName

The authority is one DNS-like name: lowercase ASCII letters, digits, `-` and `.`, at most
64 bytes (`MAX_SERVICE_NAME_LEN`). `.` separates segments and no segment may be empty, so
`..`, a leading dot and a trailing dot are all refused - a directory keys and joins by
these names, and a traversal-shaped name is exactly the input that must never reach it.

### ServiceRef

One versioned spelling of a service: `{ "v", "scheme", "name" }`.

| Member | Type | Required | Rule |
|---|---|---|---|
| `v` | u8 | yes | The shape's version. Deserialization does not check it; a consumer must call `understood()`. The shape has no legacy spelling, so an absent `v` fails deserialization and the enclosing shape reports `Malformed`. |
| `scheme` | string | yes | `mcp` or `panel`, case-insensitively; serialized lowercase. |
| `name` | string | yes | A `ServiceName`; revalidated on read. |

`ServiceRef::new` writes `v: 1`. `understood()` is `v == SERVICE_REF_VERSION` (`1`).

Fixture (`service_uri.json`):

```json
{ "v": 1, "scheme": "mcp", "name": "terminal" }
{ "v": 1, "scheme": "panel", "name": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef" }
```

### Error taxonomy

`ServiceNameError` (closed, carries the rejected value's shape, never another workspace's
data):

| Variant | Raised when |
|---|---|
| `Empty` | the name has no characters. |
| `TooLong { len }` | it is longer than 64 bytes. |
| `InvalidChar { index, ch }` | a character is outside `[a-z0-9.-]`. |
| `EmptySegment { index }` | a dot-separated segment is empty (leading, trailing or doubled dot). |

`ServiceUriError`:

| Variant | Raised when |
|---|---|
| `NotAUri` | the value contains no `://`. |
| `UnknownScheme { scheme }` | the scheme before `://` is not `mcp` or `panel`; the variant carries it as sent. |
| `MissingAuthority` | `://` is present and nothing follows it. |
| `ReservedPart { part }` | the authority contains the first of `/ ? # @ % :`. |
| `Authority(ServiceNameError)` | the authority is not a service name; the inner error is the whole reason. |

`ServiceRef` has no error type of its own: its serde error is the `UriScheme`/`ServiceName`
parse error or a missing `v` (which `ResolveRequestV1` and `RouteGrantV1` both report as
`Malformed`), and a version it does not know is not an error - it is `understood() ==
false`, which the enclosing shape turns into its own refusal (both raise
`UnsupportedVersion` for an un-understood nested ref).

## Enrollment v1

The inert, signed `(workspace, node, peer key)` credential the console mints and the device
verifies. It is a wire type only in this crate: the authority check and the audit row stay
in the device's dispatch seam.

### Body: EnrollmentV1

| Member | Type | Required | Rule |
|---|---|---|---|
| `v` | u8 | yes | Must be `1` (`ENROLLMENT_VERSION`). |
| `workspace` | string | yes | Exactly 32 lowercase hex characters. |
| `node` | string | yes | Exactly 64 lowercase hex characters. |
| `peer_key` | string | yes | Exactly 64 lowercase hex characters, and equal to `node` (`NodeMismatch` otherwise). |
| `grant_epoch` | u64 | yes | The epoch floor at issue; `0` is the no-epoch-claim sentinel. No range check here. |
| `issued_at_ms` | u64 | yes | Unix milliseconds. No range check here. |

### Envelope

`{ "enrollment": <EnrollmentV1>, "signature": "<128 lowercase hex>" }`. The signature is
the console grant key's Ed25519 signature over `EnrollmentV1::canonical_message`.

### Dual read

`Enrollment` is the wrapper a reader sees:

- `Legacy(Value)` - the value is not an object, has no `enrollment` member, or
  `enrollment` is an object with no `v`. It is carried unchanged, byte for byte (today's
  registration response is this shape).
- `V1(EnrollmentEnvelope)` - `enrollment.v` is `1`.
- `Malformed` - an `enrollment` member is present but is not an object: the member is the
  new shape's marker, so a non-object one is a broken v1, not a legacy value to carry
  blind (the legacy shape has no such member).
- Any other `v` under `enrollment` is `UnsupportedVersion` (a non-number too).

### Canonical message and signing

One field per line, in this order, with no trailing newline:

```
enrollment
<v>
<workspace>
<node>
<peer_key>
<grant_epoch>
<issued_at_ms>
```

### Error taxonomy

`EnrollmentError` (closed and fieldless - no variant carries an id, a workspace or a
signature):

| Variant | Raised when |
|---|---|
| `UnsupportedVersion` | a version was present but is not 1. |
| `Malformed` | a required member is missing, mistyped or not lowercase hex of the exact length; a present non-object `enrollment` member; `EnrollmentV1`'s own `v` missing or not a u64 (the wrapper reads a missing `v` as legacy and any other present `v` as `UnsupportedVersion`). |
| `BadSignature` | the envelope's signature is not exactly 128 lowercase hex characters. |
| `NodeMismatch` | `node` and `peer_key` name two different identities. |
| `KeyMismatch` | the device verifier's key did not match `peer_key`: the device's enroll path raises it when `peer_key` is not its own id; the wire type never does. |

Fixture (`enrollment_v1.json`):

```json
{"enrollment":{"grant_epoch":1,"issued_at_ms":1700000000000,
 "node":"1111…","peer_key":"1111…","v":1,
 "workspace":"00112233445566778899aabbccddeeff"},
 "signature":"abab…"}
```

## TokenScope v1

A permanent token's scope as the console's authenticated channel forwards it on the
frame's `token` member. The v1 claims are **additive**: the legacy members are still read
and written, and a v1 value carries both.

### Legacy members (always required)

| Member | Type | Required | Rule |
|---|---|---|---|
| `token_id` | string | yes | The token record's id, never the `srm_` secret. |
| `device_id` | string | yes | The device the console resolved the token to. |
| `scopes` | array of strings | yes | The tools the token allows. |
| `allow_destructive` | bool | yes | The record's destructive consent. |
| `expires_at_ms` | u64 | no | Omitted when absent; `null` on read is absent too. |

### v1 claims (TokenScopeClaims, present only when `v` is on the wire)

| Member | Type | Required | Rule |
|---|---|---|---|
| `v` | u8 | yes | Must be `1` (`TOKEN_SCOPE_VERSION`). |
| `workspace` | string | yes | Exactly 32 lowercase hex characters. |
| `role` | string | yes | `member`, `operator` or `admin` - the console's lowercase words. |
| `grant_epoch` | u64 | yes | The epoch the token was minted at; must not be zero. |
| `services` | array of strings | no | Service names projected from the record's tools; each a `ServiceName`, at most 64 and no duplicates. Absent means no narrowing; present is default-deny and never widens `scopes`. `null` is `Malformed`, not absent. |

### Compatibility

- `v` absent: today's scope, byte for byte, with `claims: None`.
- `v: 1`: the claims are parsed and every rule above is re-applied. A partial v1 is
  `Malformed`.
- Any other `v`: refused whole (`UnsupportedVersion`).
- Optional members are omitted, never `null`: `services: null` is `Malformed` (as in
  `PrincipalAssertion`); only this shape's legacy `expires_at_ms: null` reads as absent.
- An old device never sees a claim it must enforce: adding a member to the frame changes
  no authorization path in this crate.

Serialization order is `token_id`, `device_id`, `scopes`, `allow_destructive`,
`expires_at_ms` (when present), then `v`, `workspace`, `role`, `grant_epoch`, `services`
(when present); the manual `Serialize` exists so both shapes stay byte-stable for the
golden fixtures.

### Error taxonomy

`TokenScopeError` (closed and fieldless):

| Variant | Raised when |
|---|---|
| `UnsupportedVersion` | a version was present but is not 1 (a present non-number `v` lands here too). |
| `Malformed` | a required member is missing, mistyped, out of range, or not a valid service name; also a numeric `v` that is not a u64. |

Fixture (`token_scope.json`):

```json
{"token_id":"tok-1","device_id":"ab12cd34","scopes":["terminal.read","files.read"],
 "allow_destructive":false,"expires_at_ms":1700000000000,
 "v":1,"workspace":"00112233445566778899aabbccddeeff","role":"operator",
 "grant_epoch":3,"services":["terminal","files"]}
```

## ControlState v1

A signed current-epoch fact, carried on the frame's `control` member. It is the console's
statement of the workspace's grant epoch; the device verifies it against the console key it
already pins and raises its monotonic `(workspace, epoch)` pin. It is not a call.

### ControlStateV1

| Member | Type | Required | Rule |
|---|---|---|---|
| `v` | u8 | yes | Must be `1` (`CONTROL_STATE_VERSION`). |
| `workspace` | string | yes | Exactly 32 lowercase hex characters. |
| `grant_epoch` | u64 | yes | The signer's current epoch for that workspace; `0` is the no-epoch-claim sentinel. No range check. |
| `issued_at_ms` | u64 | yes | Unix milliseconds when the console signed it. No range check. |
| `signature` | string | yes | Exactly 128 lowercase hex characters: the console grant key's Ed25519 signature. |

### Frame placement

A control-only frame carries `id` and `control` and no `mcp`, `subscribe`, `events`,
`unsubscribe`, `grant`, `token`, `principal` or `trace`. It writes no answer, no audit row
and no journal row; every verification failure is silent for the same reason. A frame that
mixes `control` with a call (or any of those members) is dropped as malformed, so no caller
can hide work behind a control section. The device advertises that it understands the
member as `features.control_state: 1`.

### Canonical message and signing

The exact bytes the console grant key signs - one field per line, no trailing newline:

```
control
<v>
<workspace>
<grant_epoch>
<issued_at_ms>
```

The signature is over this message and is carried beside it, not inside it.

### Compatibility

`v` missing or not a number is `Malformed` (there is no legacy control state: the member
itself is new). A well-typed `v` that is not 1 is `UnsupportedVersion`, refused whole.

### Error taxonomy

`ControlStateError`:

| Variant | Raised when |
|---|---|
| `UnsupportedVersion` | `v` is a number but not 1. |
| `Malformed` | `v` is missing or not a number, or a member is missing/mistyped, or `workspace`/`signature` is not the exact lowercase hex length. |

Fixture (`control_state_v1.json`):

```json
{"control":{"grant_epoch":3,"issued_at_ms":1700000000000,
 "signature":"1111…","v":1,"workspace":"abab…"},"id":0}
```

## Resolve v1

The versioned request a console router reads and the bounded reply it writes. Neither
shape is ever sent to a device. The caller's workspace is never on this wire: it comes from
the verified principal, so a client cannot name, guess or probe one.

### Request

`ResolveRequestV1`:

| Member | Type | Required | Rule |
|---|---|---|---|
| `v` | u8 | yes | Must be `1` (`RESOLVE_VERSION`). |
| `service` | ServiceRef | yes | Its `v` must be understood (`UnsupportedVersion` otherwise). `panel` is a well-formed value here; `wrong_door()` is true for it and the router refuses it before any lookup. |

Dual read, `ResolveRequest`:

- `Legacy(Value)` - the value is not an object, or the object has no `v` member. Carried
  byte for byte (the legacy bare name).
- `V1(ResolveRequestV1)` - the object has a `v` member; it is parsed and may be refused.

### Reply

`ResolveReply`:

| Member | Type | Required | Rule |
|---|---|---|---|
| `v` | u8 | yes | Must be `1`. |
| `resolution` | string | yes | One of `resolved`, `ambiguous`, `unknown`, `policy_denied`. |
| `device` | string | no | 64 lowercase hex. Present only for `resolved` and `policy_denied`. Omitted from the wire when absent. |
| `holders` | array of ResolveHolder | no | At most 10 (`MAX_RESOLVE_HOLDERS`). Present only for `resolved` and `ambiguous`. Omitted from the wire when empty. |
| `truncated` | bool | no | Defaults to `false` on read; always written. `true` requires exactly 10 holders. |

`ResolveHolder`: `{ "id": <64 lowercase hex>, "name"?: <string>, "online": <bool> }`.
A v1 writer emits only `online: true`; a reader that sees `false` collapses the whole reply
to `unknown`, because a v1 reader never routes to a device it cannot see.

`Resolution` is the closed v1 set and is deliberately smaller than the router's reasons:
`OutOfScope`, `Offline` and `CrossWorkspace` have no spelling here and all read as
`unknown`, because a distinct answer would be a cross-workspace oracle.

The reply's own rules (checked on construction and on read): `device` is present exactly
for `resolved`/`policy_denied`; `holders` is non-empty for `resolved`, at least two for
`ambiguous`, empty for `unknown`/`policy_denied`; `truncated` implies the list was capped.

### Compatibility

The request is dual-read (above). The reply is always versioned: a missing `v` is
`Malformed`, and there is no legacy reply spelling.

### Error taxonomy

`ResolveWireError` (closed and fieldless - no device id or name from another workspace
comes back to a caller):

| Variant | Raised when |
|---|---|
| `UnsupportedVersion` | a version was present but is not 1 (including a numeric `v` that is not a u64). |
| `Malformed` | a version is missing or not a number, a member is missing, mistyped, out of bounds, not a lowercase hex id, or the reply breaks one of its own rules. |

Fixture (`resolve_v1.json`) carries one request and four replies, one per resolution:

```json
{"request":{"service":{"name":"terminal","scheme":"mcp","v":1},"v":1}}
{"replies":[{"device":"0123…","holders":[{"id":"0123…","name":"desk","online":true}],
             "resolution":"resolved","truncated":false,"v":1},
            {"holders":[…10…],"resolution":"ambiguous","truncated":true,"v":1},
            {"resolution":"unknown","truncated":false,"v":1},
            {"device":"0123…","resolution":"policy_denied","truncated":false,"v":1}]}
```

## RouteGrant v1

The signed fact that says *where* one peer may dial another: a route binding, never an
authorization decision. It names the caller, the target and the service, and the callee
checks it as a fact inside the one admission pass that already decides the call. It never
substitutes for a grant or token.

### Body: RouteGrantV1

| Member | Type | Required | Rule |
|---|---|---|---|
| `v` | u8 | yes | Must be `1` (`ROUTE_VERSION`). |
| `id` | string | yes | Exactly 16 lowercase hex characters (the one-shot route id). |
| `workspace` | string | yes | Exactly 32 lowercase hex characters. |
| `caller` | string | yes | Exactly 64 lowercase hex characters. |
| `target` | string | yes | Exactly 64 lowercase hex characters, and different from `caller`. |
| `service` | ServiceRef | yes | Its `v` must be understood (`UnsupportedVersion`), and its scheme must be `mcp` (`WrongDoor`). |
| `grant_epoch` | u64 | yes | The epoch floor at issue; `0` is the no-epoch-claim sentinel. |
| `issued_at_ms` | u64 | yes | Unix milliseconds. |
| `expires_at_ms` | u64 | yes | Strictly after `issued_at_ms` and at most `MAX_ROUTE_TTL_MS` (60 000 ms) later; an empty or inverted lifetime is `Malformed`. |
| `candidates` | array of RouteCandidate | yes | At least one and at most 8 (`MAX_ROUTE_CANDIDATES`); the dialer tries them in order. |

`RouteCandidate`: `{ "kind": "udp" | "tcp", "addr": "<host:port>" }`. `addr` is refused
when it is empty, contains a control, whitespace or `,` character (they could move a byte
across the canonical message's separators), or is not `host:port` with a non-empty host and
a `u16` port.

### Envelope

`{ "route_grant": <RouteGrantV1>, "signature": "<128 lowercase hex>" }`. The signature is
the console grant key's Ed25519 signature over `RouteGrantV1::canonical_message`; the
crate is crypto-free and carries it without checking it.

### Canonical message and signing

One field per line, no trailing newline; candidates in order as `kind:addr`, joined by `,`:

```
route
<v>
<id>
<workspace>
<caller>
<target>
<scheme>
<name>
<grant_epoch>
<issued_at_ms>
<expires_at_ms>
<kind:addr>,<kind:addr>,…
```

### Compatibility

`v` missing or not a number is `Malformed` (there is no legacy route grant). A well-typed
`v` that is not 1 is `UnsupportedVersion`, refused whole.

### Error taxonomy

`RouteError` (closed and fieldless - no workspace, peer id, address or path comes back):

| Variant | Raised when |
|---|---|
| `UnsupportedVersion` | a version was present but is not 1 (the body's or the nested ServiceRef's). |
| `Malformed` | a member is missing, mistyped, out of bounds, not lowercase hex of the exact length, the lifetime is empty or inverted or longer than `MAX_ROUTE_TTL_MS`, the candidate list is empty or too long, a candidate is invalid, or `caller == target`. |
| `BadSignature` | the envelope's signature is not 128 lowercase hex characters. |
| `EpochStale` | the grant's epoch is below the callee's monotonic pin (later slice; this inert type never raises it). |
| `Expired` | the grant's expiry has passed (later slice). |
| `TargetMismatch` | the grant names another target than the authenticated peer (later slice). |
| `CallerMismatch` | the grant names another caller than the channel peer (later slice). |
| `WrongDoor` | the grant's service is the panel door's, not this one's. |

Fixture (`route_v1.json`):

```json
{"route_grant":{"caller":"a1a1…","candidates":[{"addr":"10.0.0.2:51820","kind":"udp"},
 {"addr":"10.0.0.2:443","kind":"tcp"}],"expires_at_ms":1700000000060,
 "grant_epoch":3,"id":"0011223344556677","issued_at_ms":1700000000000,
 "service":{"name":"terminal","scheme":"mcp","v":1},"target":"b2b2…","v":1,
 "workspace":"0123…"},"signature":"cdcd…"}
```

## PrincipalAssertion v1 and HolderProof v1

The wire shapes of a portable principal identity. The console mints an assertion, the
client signs a proof with a holder key it keeps, and the device verifies both. An
assertion is an identity and workspace-membership fact, never a second policy; the one
`summrise_core::auth::authorize` call at the target stays the only authorization decision.

Three rules hold for every reader here:

- An unknown `v` is refused whole. Inside a present principal member an absent `v` is not
  the legacy shape - the member itself is new, so it is `UnsupportedVersion`, not a value
  to guess at.
- Serde is not the check: every field is revalidated on read.
- One authority credential per frame: an assertion together with a grant or a token is
  `Malformed`; dual read is either shape or the other, never both.

### PrincipalAssertion

| Member | Type | Required | Rule |
|---|---|---|---|
| `v` | u8 | yes | Must be `1` (`ASSERTION_VERSION`). |
| `workspace` | string | yes | Exactly 32 lowercase hex characters. |
| `principal` | string | yes | Exactly 32 lowercase hex characters (the owner is 32 zeros). |
| `role` | string | yes | `member`, `operator` or `admin`. |
| `services` | array of strings | no | When present: non-empty, at most 128 (`MAX_SERVICES`), each a `ServiceName`, no duplicates. Present means default-deny; absent means no narrowing. |
| `grant_epoch` | u64 | yes | Must not be zero. `< pin` is stale, `== pin` current, `> pin` a signed fact that may raise the pin. |
| `issued_at_ms` | u64 | yes | Unix milliseconds. |
| `expires_at_ms` | u64 | yes | Strictly after `issued_at_ms`, and at most `MAX_ASSERTION_TTL_MS` (one hour) later. |
| `audience` | string | yes | `workspace`, `device:<64 lowercase hex>` or `service:<service name>`; anything else is `Malformed`. |
| `policy` | string | yes | `open` or `strict`; it can only restrict what the workspace allows. |
| `holder` | string | yes | Exactly 64 lowercase hex: the holder's Ed25519 public key. |
| `allow_destructive` | bool | yes | The principal's destructive consent; it is signed. |
| `nonce` | string | yes | Exactly 32 lowercase hex, one random value per mint. |

### HolderProof

| Member | Type | Required | Rule |
|---|---|---|---|
| `v` | u8 | yes | Must be `1` (`PROOF_VERSION`). |
| `assertion_hash` | string | yes | Exactly 64 lowercase hex: the hash of the assertion this proof is for. |
| `nonce` | string | yes | Exactly 32 lowercase hex; replay protection keys on it. |
| `issued_at_ms` | u64 | yes | Unix milliseconds. |
| `target` | string | yes | `mcp:<64 hex>`, `panel:<64 hex>`, `ops:<64 hex>` or `page:<32 hex>`; any other door or id shape is `Malformed`. |
| `request_hash` | string | yes | Exactly 64 lowercase hex: the hash binding the proof to one request. |

### Envelopes and the credential

- `AssertionEnvelope`: `{ "assertion": <PrincipalAssertion>, "signature": "<128 lowercase hex>" }`.
- `ProofEnvelope`: `{ "proof": <HolderProof>, "signature": "<128 lowercase hex>" }`.
- `PrincipalCredential`: `{ "assertion": <AssertionEnvelope>, "proof": <ProofEnvelope> }`.
  Its serialized JSON must be at most 8192 bytes (`MAX_CREDENTIAL_BYTES`).
- `AuthorityCredential` reads a frame-like object and accepts **at most one** of
  `principal`, `grant`, `token`: none is `Ok(None)`, one is that variant, two or more is
  `Malformed` - never "the first one wins", so a frame cannot be authorized twice by two
  different readers.

### Canonical messages and signing

`PrincipalAssertion::canonical_message` - one field per line, no trailing newline. The
`services` line is always written (empty when the claim is absent), so no claim can be
moved across a line boundary into another field:

```
principal-assertion
<v>
<workspace>
<principal>
<role>
<service>,<service>,…
<grant_epoch>
<issued_at_ms>
<expires_at_ms>
<audience>
<policy>
<holder>
<allow_destructive>
<nonce>
```

`HolderProof::canonical_message` - one field per line, no trailing newline:

```
holder-proof
<v>
<assertion_hash>
<nonce>
<issued_at_ms>
<target>
<request_hash>
```

The assertion is signed by the workspace root; the proof is signed by the holder key.

### Canonical JSON

`canonical_json` is the byte rule both ends of a holder proof hash:

- object members ordered by key, compared as UTF-8 bytes (ASCII keys compare the same in
  JavaScript);
- arrays keep their order - they are data, not sets;
- no whitespace;
- scalars use serde_json's spelling; integers are exact, and a proof should carry no
  floats because JSON has no single spelling for them across languages.

### Compatibility

- `v` absent: `UnsupportedVersion` for both assertion and proof (the member is new, so
  there is no legacy spelling).
- `v` present but not a number: `Malformed`.
- `v` a number that is not 1 (or not a u64): `UnsupportedVersion`.

### Error taxonomy

`PrincipalWireError` (closed and fieldless - no id, workspace, role, service or signature
comes back to a caller):

| Variant | Raised when |
|---|---|
| `UnsupportedVersion` | a version was present but is not the one shape this build knows; also a missing `v` inside the principal member. |
| `Malformed` | a member is missing, mistyped, out of bounds, or not the exact lowercase hex/id shape; a policy/role/audience/target outside its closed set; a bad lifetime or service list; a credential over 8192 bytes; two authority members at once. |
| `BadSignature` | a signature member is not exactly 128 lowercase hex characters. |

Fixtures: `principal_assertion_v1.json`, `holder_proof_v1.json`, `canonical_json.json`.

## Where the shapes ride

| Shape | Carrier |
|---|---|
| `ServiceUri` | The aggregate MCP `device` argument (text), parsed by the console. |
| `ServiceRef` | Nested in the Resolve request and the RouteGrant body; built by the console from a parsed `ServiceUri`. |
| `Enrollment` | The enrollment credential the console mints; the device reads it dual-read at enroll. |
| `TokenScope` | The frame's `token` member (the console's authenticated channel forwards it). |
| `ControlStateV1` | The frame's `control` member (a control-only frame). |
| `ResolveRequest` / `ResolveReply` | The console router's wire; never sent to a device. |
| `RouteGrantEnvelope` | The peer-to-peer route binding; checked by the callee. |
| `PrincipalCredential` | The frame's `principal` member; it carries both the assertion envelope and the holder proof envelope. |
