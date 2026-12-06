# Round 36 release artifacts — C6 contract parity gate

The canonical C6 fixture is [`c6-contract-fixture.json`](./c6-contract-fixture.json).
It is now consumed in-tree by a dependency-free gate (no `node_modules`, no product code):
from the repository root,

```bash
node scripts/check-c6-contract.mjs                       # validate the fixture, exit 0/1
node --test scripts/check-c6-contract.test.mjs           # PASS + one FAIL mutation per rule
node scripts/check-c6-contract.mjs --fixture <path>      # validate another fixture
```

`scripts/check.sh` is intentionally **not** modified: it replays the commands read from
`.github/workflows/ci.yml`'s `device` job, so a step added only here would diverge from CI,
and editing CI risks unrelated jobs. Run the two commands above directly (cheap, deterministic).
The fixture's `parity_gate` block records the gate script and test path; the gate itself fails
if that block is flipped back to `"skipped"`.
