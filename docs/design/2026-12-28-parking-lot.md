# Creative / distributed ideas — parking lot (2026-12-27)

**Status:** parked. Not planned, not scheduled, not part of v2.2.16. Recorded so the ideas are
not lost; they are not commitments. See `2026-12-28-phase2-iteration-plan.md` §1.2 and §11.

**The bar to leave the parking lot:** (1) a named user in a real pilot has the problem; (2) it
answers one of the five product questions (connect / work / watch-stop / explain / recover);
(3) we can say what existing path it removes or what we will not build instead. Until then the
answer is no. A pilot requirement gets the smallest visible behavior as an experiment, not a
platform.

## Distributed / ecosystem (2026-12-27 discussion)

- Federated node network / Task Mesh: node identity, capability publication, cross-group scoped
  grants, self-hostable relay/STUN; a directory is discovery only, never authority.
- Task handoff: signed envelope + environment manifest + checkpoint reference + receipt chain;
  L0 control handoff (environment stays), L1 declarative capsule, L2 state checkpoint.
- Portable machine capsule; content-addressed checkpoints; offline / sneakernet sync.
- Task Receipt as a portable signed artifact (black box / DVR); offline verification.
- Task Contract (pre-execution terms) + subcontracted tasks / bidding; witness quorum /
  notarised receipts; node attestation; dead-man switch / group brake.
- Portable agent passport / cross-node reputation; change provenance ("birth certificate").
- AI-operations insurance / guarantee; MCP firewall / BYO agent; fleet mission control; signed
  runbook packs; policy lab; time machine / reversible tasks; receipt to runbook flywheel.
- Third-party plugin marketplace.
## Parked from the 2.2.15 review / plan

- D5 diagnostics bundle (build only if a pilot asks).
- C4 Phase 2 beyond the checks rerun every release.
- Remote break-glass (only if a pilot needs unattended recovery).
- Any approval UI (the v2.2.16 default is no approval UI; revisit only with a real pilot).
