# Distilled prose examples

Use these examples to identify the governing principle, not as text templates. "Balanced" preserves every load-bearing proposition with the least explanation needed at that location. Passages are illustrative, in this repository's domain; names and measurements are not API claims.

## Preserve every factual clause

**Original:** "The record writer serializes writes per process, flushes the journal before the reply leaves, and reports a refused write to the caller."

**Over-trimmed:** "The record writer serializes persistence."

**Balanced:** "The record writer serializes writes per process, flushes the journal before the reply leaves, and reports a refused write to the caller."

Remove decoration and repetition, not propositions. Actor, serialization scope, ordering, and failure visibility are separate facts.

## Explicit skill scope is functional

**Over-trimmed:** "Read the sources and use judgment."

**Balanced:** "This skill is guidance, not a complete checklist. Use judgment beyond the named checks; repository rules still apply."

**Over-detailed:** Several paragraphs defending why lists cannot replace independent reasoning.

Keep the explicit limitation because it changes how an agent applies the workflow. Trim repeated persuasion, not the guardrail.

## A runbook keeps action and verification

**Over-trimmed:** "Restart the hub and check health."

**Balanced:** "Stop the hub, replace the binary, start the service, then verify `/health` reports the new version and the public pointer still names the release you expect."

**Over-detailed:** A walkthrough of every process id, log line, and shell variable already visible in the commands.

Keep the required actions, the real entry path, and observable verification. Remove narration of commands the reader can see.

## Preserve ownership and timing

**Over-trimmed:** "The launcher swaps the binary."

**Balanced:** "The launcher is the only process that writes the app binary: it verifies the signed release first and swaps only after the running process has stopped, so an update cannot race the process it replaces."

**Over-detailed:** A chronological account of every PID check and file move implementing the swap.

Actor, exclusivity, order, and the failure the ordering prevents are separate facts.

## Rust docs preserve failures and preconditions

**Over-trimmed:** "Returns the merged journal view."

**Balanced:** "Returns the merged journal view. Fails when the caller's cursor is older than the retained window; the caller must reload from a snapshot before following again."

**Over-detailed:** The branch and helper calls that produce each error.

Errors, preconditions, and recovery are caller-visible contract, not implementation detail.

## Test comments explain the observation, not the walkthrough

**Over-trimmed:** "Tests the browser gate."

**Balanced:** "Runs the built page in real Chromium: a passing jsdom suite does not prove the embedded page path, so this gate signs in and reads a typed marker back from a pty."

**Over-detailed:** A step-by-step account of clicking each selector and asserting each DOM node.

Keep why the fixture, platform, or real entry path is necessary; let the test body show the steps.

## Orient a module without narrating it

**Over-trimmed:** "Mesh transport."

**Balanced:** "Owns the device-to-device mesh transport: pinned identities, frame encoding, and the signed route grant. The callee still makes the one authorization decision and writes the one audit row. See `docs/ARCHITECTURE.md` for the trust model."

**Over-detailed:** A paragraph-by-paragraph preview of the frames and functions below.

Keep the module's role, dependencies, and invariant; link architecture rationale and let the code show local control flow.

## Keep a concise implementation mapping

**Over-trimmed:** "Maps plugin tools."

**Balanced:** "Maps each plugin tool into the hub's advertised entry, preserving the namespace prefix and dropping plugin-only metadata the hub does not expose."

**Over-detailed:** A field-by-field restatement of assignments whose names already say the same thing.

Keep mapping details that explain where an adapter drops or changes information.

## Link the rationale while keeping the local contract

**Over-trimmed:** "The local page still works offline; see `docs/PRODUCT.md`."

**Balanced:** "The device's local page at `127.0.0.1` still works when the hub entry is unreachable, and it is the only surface that can say why the entry cannot. See `docs/PRODUCT.md` for the reachability model."

**Over-detailed:** Repeating the hub entry's whole transport design beside every call site.

Keep the behavior and guarantee where callers need them; link architecture and rationale. A link cannot replace the local contract.

## Implemented records retain verification contracts

**Over-trimmed:** Deleting the verification section once the feature shipped.

**Balanced:** "Unit tests cover the refusal before and after the switch; the real-browser gate covers the page path; live-device acceptance is deferred because no reachable machine runs this build."

**Over-detailed:** A file-by-file walkthrough of fixtures and assertions with no additional behavioral distinction.

Remove planning checklists, not the tiers, real entry path, or named coverage gaps.

## A security boundary may need one concrete example

**Over-trimmed:** "Plugins run with the host's authority."

**Balanced:** "A plugin runs with this machine's permissions; for example, it can read any file the device's service account can read, so installing one is trusting its code."

**Over-detailed:** A list of every service a plugin could misuse and every hypothetical exploit.

Keep one example when it makes an abstract limit operationally clear.

## Delete reasoning transcripts entirely

**Over-detailed:** "First the handler checks whether the cursor is absent. If it is absent, it returns the snapshot; otherwise it follows from that cursor, which is why the stream is consistent."

**Balanced:** No comment when the code already expresses those branches. If the early return protects a non-obvious invariant, state only the invariant, such as: "A follower may start from a snapshot cursor and miss nothing."

Do not compress a reasoning transcript into shorter narration; remove it.

## Configuration comments explain what the tree cannot

**Over-detailed:** "This job checks out the code, installs Node, runs the gate, then runs the layout check," when the steps already show that order.

**Balanced:** "The layout gate runs before the browser gate so a clipped first screen fails without spending the longer browser pass."

Keep load-order consequences, fail-closed behavior, surprising scope rules, and security boundaries. Let the configuration show its own inventory.

## Model-visible text follows ownership

**Over-trimmed:** "The tool returns an error when a call fails."

**Over-detailed:** Copying another component's tool schema and error strings into this document.

**Balanced:** Quote stable text this component owns; link the owning document for schemas and for text another component owns, and state only this component's conditions or deltas locally.

Wording that reaches a model is behavior, but duplication still drifts. Exactness belongs at the owner.

## Bilingual copy changes together

**Over-trimmed:** "Add the new label to the English page."

**Balanced:** "Add the new label to `landing/public/index.html` and the Chinese dictionary at the same key in the same pass; `node landing/check.mjs` refuses a string that exists on only one side."

**Over-detailed:** Repeating the whole dictionary beside every markup change.

Both sides are one contract; the checker enforces both directions.

## Generated artifacts trace to their owner

**Over-trimmed:** Editing the built `dist/index.html` or the content-addressed `lang-zh.*.js` to fix a sentence.

**Balanced:** "Edit the page source (or the landing page and dictionary), then rebuild and let the checker and fingerprint pass rewrite the committed artifact."

**Over-detailed:** Patching both the source and the built file by hand, so the next build silently reverts one.

Derived artifacts are outputs; the owner is the source and the rebuild command that produces them.

## Limitations are contracts, not debt inventories

**Over-trimmed:** Omitting that the lifecycle suite runs on Windows only, making a green Linux run look like full proof.

**Balanced:** "The lifecycle suite runs on Windows only; Linux `cargo test` proves the portable half, and `--windows` proves the Windows paths compile, not that they pass."

**Over-detailed:** Listing private cleanup helpers and unused test accessors with no caller or maintenance consequence.

Retain limits and non-obvious constraints that affect use or safe maintenance; leave ordinary cleanup in a TODO or design note.

## Do not trim for word count alone

**Current:** "The device resolves a service name inside one workspace only: exact device id first, then a unique device name, then a unique service; several machines offering the name are refused as ambiguous rather than guessed."

**Shorter but worse:** "The device resolves service names by device and service."

**Balanced decision:** Keep the current sentence unless a link or surrounding contract already lists the resolution order and ambiguity rule. The shorter version loses the precedence and the refusal consequence.

Remove decoration and repetition, not the distinctions a caller must rely on.

## Rules in AGENTS.md are load-bearing

**Over-trimmed:** "A page change is checked."

**Balanced:** "A page change runs `scripts/build-web.sh --check`; a stale committed `dist/index.html` fails the check."

**Over-detailed:** Repeating the one-line rule plus the page's whole CI job.

Keep the command, the condition, and the consequence. Rules are contracts, not summaries.
