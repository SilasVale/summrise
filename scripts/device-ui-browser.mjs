// Acceptance for the device's actual Rust pages. No server, framework, or installed Node packages.
// The ignored Rust test owns the loopback server and its temporary registry. Exit 2 is a missing
// browser/runtime, never a successful skip. Reports contain geometry/status only, never tokens or
// request/terminal payloads. Controlled failures are explicitly labelled in each interaction.
//
// Architecture refactor R5: the implementation now lives by concern under
// scripts/browser/ — chrome.mjs (Chrome discovery and profile), cdp.mjs (CDP
// connection and page control), expectations.mjs (semantic expectations and
// page observations) and scenarios.mjs (acceptance scenario execution). This
// entry module is a re-export surface only, so every existing import path and
// the CLI invocation (`node scripts/device-ui-browser.mjs ...`) are unchanged.
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { main } from './browser/scenarios.mjs';

export { BROWSER_PROFILE_MIN_FREE_BYTES, browserCandidates, browserProfileRoot, browserSharedMemoryArgs } from './browser/chrome.mjs';
export { Cdp, applyVisualZoom, currentPageMarkerFailure, exceptionSignature, openBrowser, visualZoomFailure, waitForCurrentPageMarker } from './browser/cdp.mjs';
export { adaptPanelSemanticExpectation, assertSettledSemantic, browserObservation, captureCaseSemantic, filesDiffObservation, filesObservation, filesPreviewObservation, filesRootExpectation, operationsObservation, workspaceObservation } from './browser/expectations.mjs';
export { infraRetryReason, main, parseCli, retryReasonFromEvidence, runAcceptance, runWithInfraRetry, validateManifest } from './browser/scenarios.mjs';

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) process.exitCode = await main();
