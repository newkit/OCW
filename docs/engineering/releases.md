# Release checklist

Use this for planning and authorized handoffs under the [shared rules](../../AGENTS.md).
The private hosting kit owns deployment. An instruction to build, test or
review a version leaves publication and production decisions with the
maintainer. Confirm the approved version, destinations, regions and any
kiosk scope separately. See spec 11.6 and 11.7.

## Prepare one release

1. Confirm upstream CI, the release commit, any existing tag, draft,
   published files and mirror. Check `make -s version`, `make release-check`
   and [test-release-version.sh](../../scripts/test-release-version.sh).
   Keep one immutable source revision across builders. Never overwrite an
   existing version or substitute a later branch tip.
2. Check Linux, Windows, macOS, the browser app, site, workshop and other
   agreed artifacts. Record tests on the actual deliverables, including
   omitted formats, signing status, simulations and untested hardware.
   Exercise streamed rooms and [capture evidence](testing.md).
3. For Windows use [the release script](../../scripts/release-windows.ps1)
   and [the WiX sources](../../packaging/windows/). Preserve the UpgradeCode
   and check [layout.txt](../../packaging/windows/layout.txt), third-party
   notices and the [uninstaller's data rules](../../apps/uninstall/src/data.rs).
   Use [the installer tests](../../scripts/test_windows_installer.py) and
   [Windows installation checks](../../scripts/windows-installer-test.ps1).
   A portable ZIP test does not verify an MSI installation.
4. Verify names, sizes and SHA-256 digests against `SHA256SUMS`. Keep
   private binaries and operational records out of the public release.
   Hand the approved operator the exact tag, artifacts and test results.

Review the [release recipes](../../Makefile) before use. `release-prepare`
can commit and push to the default branch. `release-publish` can publish
a release, force-update a tag and push the README to the default branch.
Do not use these side effects to bypass the branch or approval rules.
Use a reviewed PR for the README download link. The operator verifies the
release tag, `latest`, GitHub assets, release notes, download links and
file mirror against the same commit and checksums.

## Production handoff

The public [game service](../../services/server/) supplies the shared game
logic. The separate private repository pins this source and contains the
hosted additions, accounts and deployment kit. Keep that dependency one-way.
The private checkout has its own instructions, tests and output. Never
publish its configuration, test media or deployment records in OCW.

For an approved production release, plan the following as a coordinated
set. Identify any component outside the granted scope before the handoff.
Use published, checksum-verified artifacts from the release or mirror.
If a required artifact is missing, resolve that in the release process.
Production must not rebuild it from source.

| Component | Confirmation from the release operator |
| --- | --- |
| Game and accounts | Private kit pins the release, services are healthy, recovery checks passed where applicable. |
| Streamed worlds | Approved roots, room list, start points and version links agree with the intended data. Record retained pins when only software changes. |
| Home and downloads | Website, README, GitHub and mirror refer to the same version. |
| Ride and XR | Verify reported build, compressed Wasm content, room joins and [room images](../../scripts/test-web-room-image.py) on both browser renderers. |
| Workshop | Confirm the version, complete rider and functioning controls on the deployed site. |

Record the test site separately. A test-site update or a map rebuild gives
no authority to replace live tiles. Provide the affected region's images
and validation results for the map publication decision.

## Kiosks

Keep existing user sessions, world selection and autostart state intact.
An installation can restart an already running kiosk. Confirm the target
and timing before handoff. The operator checks the installed version and
world data, preserving identical checksums for any copied files. Never
enable an autostart task, start an unattended kiosk or change a user's
screen settings without an explicit request.

See [Linux](../../scripts/ocw-kiosk.sh), [Windows](../../scripts/ocw-kiosk.ps1)
and [macOS](../../scripts/ocw-kiosk-macos.sh) launchers and the
[configuration guide](../../config/README.md). A macOS LaunchAgent needs
an active desktop session for its account. Respect the user's visible
desktop and the builder's battery and priority rules.
