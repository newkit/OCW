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

31 December 2026, 21:42 UTC. The [v0.2.18 GitHub prerelease](https://github.com/newkit/OCW/releases/tag/v0.2.18) was published at 20:11 UTC from the annotated tag at 5764d1ec1. Verified the expected names, sizes and SHA-256 digests of all nine assets both before and after publication. Downloaded every asset again from public GitHub URLs and verified the bytes against SHA256SUMS. The latest tag was advanced to the same commit without force.

[OCW files](https://ocw-files.newk.it/releases/v0.2.18/) lists v0.2.18 as latest. The server verified eight hashes. The [home page](https://ocw.newk.it/) now links to this version on GitHub and the mirror. The home page and the ride page have separate deployment steps. Downloaded SHA256SUMS and the eight mirrored files independently and verified all hashes, sizes and URLs. The release notes link to the mirror. [PR #43](https://github.com/newkit/OCW/pull/43) updates the README download link in a single line.

The [test ride](https://ocw-test.newk.it/ride/), [workshop](https://ocw-test.newk.it/workshop/) and [XR](https://ocw-test.newk.it/ride/xr/) serve 0.2.18. Verified all five compressed WebAssembly modules by comparing the uncompressed bytes with the site archive. Live WebKit passed 111/111 checks. An isolated localhost preview encountered cross-origin font and sign-in restrictions. Use the actual test origin for those checks.

The eight payloads total 2,231,241,088 bytes. Release checks cover Linux screenshots from both formats, four Windows executables, both macOS disk images, all 123 standalone UI checks each on WebGPU and WebGL 2, and the portrait worker with a simulated local service. Three older portrait fixtures failed. All nine rendered outputs matched the verified 0.2.17 binary byte-for-byte on the same renderer.

Chromium joined all four live test rooms (main, Vaduz, Andorra la Vella and Teide) in both WebGL 2 and WebGPU. The page and canvas checks passed in all eight cases. WebKit skipped room joins because this build lacks WebTransport.

The workshop passed all 132 Chromium checks, and all 82 simulated WebXR checks passed. These included six headset and rendering combinations. The standalone ZIP references a production font. For isolated phone checks use the deployed test configuration, including its font URL. The original software-rendered phone run timed out on a tap. The retest used Chromium with Vulkan.

The 76 WebKit and 85 Chromium location checks passed with simulated locations. Chromium included a loopback shared ride using the exact Linux release server. This case checked the stay and leave choices and checked for location data in the requests, diagnostics, links, stored values and server log. The WebKit test browser cannot run this multiplayer case.

[PR #42](https://github.com/newkit/OCW/pull/42) corrects browser test assumptions and stays separate from the release. All five one-minute WebKit workshop checks kept the rider complete. The test samples the visible 3D viewport above the phone controls and uses a phone draw-count minimum calibrated against four intact runs.

The [latest test commit](https://github.com/newkit/OCW/commit/d27a28ed3520d5db62be09ffbcd394ba4cad21fe) waits for intercepted map reads before tearing down the browser context. 109 script tests passed. The first Chromium orientation series passed 110/111. The Android camera comparison used a flat road before looking around and textured asphalt afterwards. The memory log showed a texture eviction when the simulated GPU budget was exceeded by 1.1 MB. The final change checks texture readiness around both captures. The full reruns passed 111/111 in Chromium and 100/100 in WebKit. All four final camera differences were between 0.62 and 1.11 against the unchanged limit of 3.

## Handoff

Both follow-up runs passed all five applicable GitHub jobs. The macOS application job is skipped on these PR builds. See [#42 test checks](https://github.com/newkit/OCW/actions/runs/53035671578) and [#43 README checks](https://github.com/newkit/OCW/actions/runs/53033052362). The release itself already passed all six checks on main. Both PRs are open for review. Keep the release pinned to the original tag. The public ride site was still on 0.2.17 at last check. Confirm the new version and repeat room-image checks there after its coordinated rollout.
