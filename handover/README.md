# OCW 0.2.18 release handover

This branch is a progress record for the release operator. It has no application changes. Check the timestamps and the live release before continuing.

## Integration is complete

- [PR #41](https://github.com/newkit/OCW/pull/41) integrated the remaining work from #24 through #40. #27 had already landed. Earlier work from #17 through #22 landed in #23.
- The release source is [5764d1ec1](https://github.com/newkit/OCW/commit/5764d1ec1bf3189658a4de35583fb9c3d5f054e0). Its [main CI run](https://github.com/newkit/OCW/actions/runs/52989006268) passed all six jobs. The workspace run reported 8,370 passed and 64 skipped.
- The workspace already has version 0.2.18. Keep the release on that pinned commit. A later branch tip or an experimental browser performance build would change what was tested.

## Release procedure

1. Check for an existing tag, draft, published release and mirror. Never overwrite an existing version. Use the existing job results when resuming.
2. Check both Linux formats, the portable Windows ZIP, the two arm64 disk images, the local web ZIP, the site ZIP and the portrait worker. The MSI is outside this release. Verify all eight payloads against the builder digests and the public SHA256SUMS file before publishing.
3. Check the site in Chromium and WebKit and the workshop and simulated XR flows. Verify the served application version and the streamed rooms on the test site.
4. Publish the checked draft as a development pre-release. Verify sizes and hashes on GitHub and the download mirror. Confirm that the release links, browser pages and streamed rooms refer to the intended build after the operator completes rollout.
5. Update the README download link in a separate PR. Keep deployment records and any production details out of this public repository.

## Limits

The macOS builds use ad hoc signatures without notarisation. Simulated sensor and headset checks do not establish physical-device compatibility. Detailed stream banks depend on the tile data. No Earth rebuild is part of this software release.

## Release status

31 December 2026, 20:27 UTC. The [v0.2.18 GitHub prerelease](https://github.com/newkit/OCW/releases/tag/v0.2.18) was published at 20:11 UTC from the annotated tag at 5764d1ec1. Verified the expected names, sizes and SHA-256 digests of all nine assets both before and after publication. Downloaded every asset again from public GitHub URLs and verified the bytes against SHA256SUMS. The latest tag was advanced to the same commit without force.

[OCW files](https://ocw-files.newk.it/releases/v0.2.18/) lists v0.2.18 as latest. The server verified eight hashes. The [home page](https://ocw.newk.it/) now links to this version on GitHub and the mirror. The home page and the ride page have separate deployment steps. Downloaded SHA256SUMS and the eight mirrored files independently and verified all hashes, sizes and URLs. The release notes link to the mirror. [PR #43](https://github.com/newkit/OCW/pull/43) updates the README download link in a single line.

The [test ride](https://ocw-test.newk.it/ride/), [workshop](https://ocw-test.newk.it/workshop/) and [XR](https://ocw-test.newk.it/ride/xr/) serve 0.2.18. Verified all five compressed WebAssembly modules by comparing the uncompressed bytes with the site archive. Live WebKit passed 111/111 checks. An isolated localhost preview encountered cross-origin font and sign-in restrictions. Use the actual test origin for those checks.

The eight payloads total 2,231,241,088 bytes. Release checks cover Linux screenshots from both formats, four Windows executables, both macOS disk images, all 123 standalone UI checks each on WebGPU and WebGL 2, and the portrait worker with a simulated local service. Three older portrait fixtures failed. All nine rendered outputs matched the verified 0.2.17 binary byte-for-byte on the same renderer.

Chromium joined all four live test rooms (main, Vaduz, Andorra la Vella and Teide) in both WebGL 2 and WebGPU. The page and canvas checks passed in all eight cases. WebKit skipped room joins because this build lacks WebTransport.

[PR #42](https://github.com/newkit/OCW/pull/42) corrects browser test assumptions and stays separate from the release. All 106 script tests passed. On Apple silicon all five one-minute WebKit workshop checks kept the rider complete. The test now samples the visible 3D viewport above the phone controls and uses a phone draw-count minimum calibrated against four intact runs.

## Follow-up verification

The standalone ZIP references a production font. For isolated phone checks use the deployed test configuration, including its font URL. WebKit also reproduced an intermittent test failure on a new browser context when the previous page closed during a map read. The location check outside the map passed all eight assertions in isolation. Rechecking the full sequences with a change to the test harness that waits for pending reads. The change passed 108 script tests. Simulated XR and phone tests are still running.
