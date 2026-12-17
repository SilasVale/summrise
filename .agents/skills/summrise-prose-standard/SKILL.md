---
name: summrise-prose-standard
description: Use when writing, reviewing, restoring, trimming, or auditing prose in the summrise-product repo, including Markdown docs, Rust doc and module comments, TypeScript/React comments, test comments, prompts, tool descriptions, diagnostics, and UI or landing copy.
---

# Summrise prose standard

Write enough to preserve the contract, then remove reasoning transcripts, repetition, and decoration. A contract is an obligation, invariant, precondition, postcondition, or compatibility promise that a caller, callee, implementer, producer, or consumer relies on. This skill owns editorial judgment and required prose coverage. It is guidance, not a script.

The repository's standing rules outrank this skill. Commits, comments, and living docs are written in English, while operator conversation is Chinese (root `AGENTS.md`). Product truth is owned by `docs/PRODUCT.md`, the engineering map by `docs/ARCHITECTURE.md`, build and run instructions by `docs/OPERATIONS.md`, and the document index and living-versus-record split by `docs/README.md`. Link to an owner instead of restating it.

Treat words such as `contract`, `boundary`, `shape`, `surface`, `seam`, `gate`, `owner`, and `vocabulary` as terms to check before use, not banned words. First ask whether the exact rule, API, field set, type, validation, timing point, component split, or failure states the fact better. Keep the term when it names the exact technical subject, including caller/callee contracts and security or process boundaries.

Comments describe non-obvious contracts or rationale that code cannot express; they do not restate what code already implies.

## Inputs and exclusions

Require an explicit `scope`. If it is missing, report the required input and stop; do not infer a repository-wide scope or begin an interview.

Accept `mode: automatic | interactive`; default to `automatic`. Enter interactive mode only when the user explicitly asks for questions or calibration. `mode` controls questions, not write authority: review and audit tasks report findings without editing; explicitly requested write, fix, or trim tasks apply clear changes.

Always exclude:

- Dependency and build trees (`node_modules/`, `device/target/`, generated bundles and caches) and `device/vendor/`, even when the requested scope is the whole repository. Do not follow a link into vendor code.
- Local scratch and gitignored output: `.superpowers/` and any path the repository or a doc marks local-only.
- Existing records kept as written. `docs/README.md` owns the list (design records, `docs/superpowers/specs/`, `docs/superpowers/plans/`, `docs/release-notes-*.md`, addenda, reports); dated reviews, archived plans, captured verification baselines, and tracked dispatch evidence under `round18/` are history too. Inspect a record to understand what shipped or why a decision was made, but do not rewrite it for style. If a record contains a factual error, report it with the owning living source; correct the record through a dated forward note or addendum, as prior release notes do, unless the operator explicitly directs a rewrite and that direction is recorded in the report.

Treat generated artifacts as derivative. Trace every consumer before editing: source comments and page copy can feed the embedded page, the wasm logic artifact, the landing bundle, or a gate's documentation map. Edit the owning source first, then rebuild or check the derivative. Do not edit a built artifact's prose directly.

## Preserve the complete proposition

Before editing, identify every proposition in the passage. Preserve each relevant:

- actor and action;
- condition, timing, and ordering;
- modality such as must, may, or never;
- negative guarantee and exception;
- ownership, side effect, failure mode, and consequence.

Remove adjectives, repetition, and narration only when every factual clause survives and the result is clearer. A smaller word count alone is not an improvement. Rules in `AGENTS.md` and `docs/PRODUCT.md` are load-bearing contracts: a trimmed rule keeps its command, condition, and consequence, never a slogan that loses them.

Keep a complete local contract at the point of use: behavior, failure, ownership, and consequence that a caller or maintainer needs there. Link to the owning document for architecture, rationale, algorithms, history, or extended examples. One explanation has one home; essential contract facts may repeat locally.

Keep non-obvious rationale when omitting it could plausibly cause misuse or an incorrect simplification. Otherwise state the consequence and link the rationale home.

## Required coverage by prose location

This is not a one-way shortening pass. Add or restore prose when code, types, and structure do not communicate a required contract below. Do not add a comment when those facts are already obvious locally.

- **Public Rust docs (`///`):** document caller-visible return distinctions, errors and refused states, side effects, ownership, timing, cancellation, durability, and platform or privilege requirements.
- **Module docs (`//!`):** state the module's role, dependencies, responsibilities, and non-obvious architecture choices; link architecture choices to their owning doc or design record. `device/core/src/registry.rs` is a reference: it says a tool exists because a capability declares it, and what `None` means to every caller.
- **Internal comments:** orient non-local structure and complicated local structure, including invariants, ordering and race rules, ownership, trust boundaries (token scope, destructive gating, loopback versus mesh, signing and verification, Windows DACL), and surprising failure behavior. Delete control-flow narration and code restatement.
- **TypeScript and React (`device/console-page/web/src`):** use JSDoc for non-obvious contracts, especially state, URL, and navigation invariants and the boundary a guard test pins. Product copy follows `docs/PRODUCT.md` design rules 5 and 7 and `docs/ux-quality-bar.md`: every state has words and a next action, verb-first buttons, sentence case, no jargon before it is defined, no policy language, and an error names the next action. The page's shape is pinned by `layoutContract.test.ts`, its tokens by `cargo test -p summrise-console-page`, and its behavior by the real-browser gates; jsdom alone is not a browser proof.
- **Tests:** explain only non-obvious test design: why a fixture, platform accommodation, real entry path, or indirect observation is necessary. Delete walkthroughs and assertion inventories. Keep platform limits honest: the lifecycle suite runs on Windows only, Linux `cargo test` proves the portable half, the `--windows` compile check is not execution proof, and the macOS job is provisional.
- **Living docs and READMEs (`docs/`, `README.md`, `device/README.md`, crate and example READMEs):** include the consumer contract: prerequisites, real entry path, semantics, failures, limitations, extension points, and verification. One owner per fact: product statement in `docs/PRODUCT.md`, engineering map in `docs/ARCHITECTURE.md`, build and run in `docs/OPERATIONS.md`, the index in `docs/README.md`. A new living document needs its one-line row in `docs/README.md`; a crate's own contract stays in that crate's README.
- **Skills and agent instructions (`AGENTS.md`, `.agents/skills/`):** state behavioral guardrails and explicit scope limitations such as "guidance, not a script"; keep the workflow concise and link its source of truth. Inline code spans in `docs/PRODUCT.md` and `AGENTS.md` are mapped by `scripts/doc-gate-map.mjs`: a new path or command must exist and be a wired gate or an explained gap.
- **Design records, plans, release records, and incident reports:** when authoring or amending one, keep the decisions, rationale, alternatives, consequences, shipped verification evidence, and named coverage gaps. Implemented records state shipped reality in the present tense; remove planning checklists, not evidence of what pins the decision. Release notes state what changed, who must act, evidence, known limits, draft or published status, and the exact version and asset shape; never claim a gate, platform, or acceptance that did not run. Postmortems retain the incident sequence, evidence, causal chain, impact, and prevention.
- **Examples and configuration (`examples/`, `deploy/`, `scripts/`, `.github/workflows/`):** explain access limits, non-obvious wiring or load order, security stance, replay or fail-closed behavior, exceptions, and likely misuse. Do not narrate entries that the configuration already shows. A gate script's header states what the check proves, how to invoke it, and the meaning of non-obvious exit codes (see `scripts/check.sh`, `scripts/doc-gate-map.mjs`, `landing/check.mjs`).
- **Prompts, tool descriptions, diagnostics, and visible copy:** treat wording as behavior. Model-visible text—MCP tool names, descriptions and schemas, plugin-facing errors, and messages returned to clients—is owned by the code that emits it; change it together with the docs, tests, or fixtures that pin it. UI copy is owned by the page source. Landing copy is bilingual: English lives in `landing/public/index.html`, Chinese in the content-addressed `landing/public/assets/lang-zh.*.js`; change both sides in the same pass, then run `node landing/check.mjs`. Every visible state has words and a next action; diagnostics name the failing subject or path, the violated rule, and the correction when it is non-obvious. Remove internal execution narration.

## Workflow

1. Confirm the scope, mode, current branch, and applicable instructions. Read `docs/README.md` to classify each target as living or record, and read `docs/PRODUCT.md` ("Where the words live" and the design rules) when the passage touches the product, a surface, or UI copy. Do not inspect unrelated branches.
2. Read the owning code or document before judging a passage. For calibration or unfamiliar cases, read [the distilled examples](references/examples.md).
3. Inspect the requested scope, not only the largest files. Use searches and word counts to find candidates, then judge passages semantically.
4. Classify each candidate as keep, add, trim, restore, restructure, or defer. Apply clear changes only when the task authorizes edits; do not manufacture edits to satisfy a deletion target.
5. Update the owner before derivative artifacts. Re-check analogous passages after learning a new rule.
6. Run the narrow relevant checks:
   - `git diff --check` on every prose change.
   - `node scripts/doc-gate-map.mjs` when inline code spans in `docs/PRODUCT.md` or `AGENTS.md` change.
   - `node landing/check.mjs` for landing copy; when an asset or reference must be re-addressed, run `node fingerprint.mjs` in `landing/`, then the check again.
   - Page copy or UI behavior: `cd device/console-page/web && npm run typecheck && npm test && npm run build`, then `scripts/build-web.sh --check` from the repository root. Run `cargo test -p summrise-console-page` from `device/` when tokens or measured text pairs change, and the relevant real-browser gate (`npm run gate:browser`, `gate:device`, or `gate:destructive`) when visible behavior changes.
   - A command or gate named in docs must exist and be wired: verify it against `docs/OPERATIONS.md`, `scripts/check.sh`, or the workflow that runs it; never assert an operation from memory. For release prose, follow `docs/RELEASE.md` and `docs/RELEASE-FINALIZE.md`; do not invent assets, counts, or acceptance.
7. Verify the final diff excludes vendor, local scratch, generated artifacts edited directly, and existing records rewritten for style. Report any accidental match rather than claiming a clean exclusion history.
8. Report the inspected scope, changes, deliberate keeps, deferred cases, and the checks actually run.

Do not skip a check because the change seems prose-only: a command, path, cross-reference, translation key, or code span is behavior when a gate reads it.

## Borderline decisions

A case is borderline only when at least two versions satisfy the complete-proposition rule but trade accepted principles, and this skill does not already resolve the tradeoff. A rewrite with one proposition-preserving answer is not borderline.

In automatic mode, apply clear edits when authorized and report genuine borderline cases without asking questions. Do not weaken a proposition to make progress.

In interactive mode, group analogous passages under the governing principle. Present two or three viable versions, recommend one, and state the factual or structural difference. Do not offer inferior distractors. Use the user's requested channel. After the user decides, distill the principle and versions into [the examples](references/examples.md), without PR history or reviewer narration, and apply the learned rule to every analogous passage in scope.

## Provenance

Adapted for summrise-product from the DeepSeek Harness `dsh-prose-standard` skill (MIT), which defines the same editorial stance for the harness repository: [deepseek-harness/.agents/skills/dsh-prose-standard](https://github.com/deepseek-ai/deepseek-harness/blob/master/.agents/skills/dsh-prose-standard/SKILL.md). Scope, owners, exclusions, prose locations, examples, and checks are this repository's.
