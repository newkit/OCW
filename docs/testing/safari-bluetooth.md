# Safari Bluetooth checks

Follow [issue #6](https://github.com/newkit/OCW/issues/6) separately
from Safari WebGPU or image problems. The ride uses WebGL 2. The
[extension](https://beacio.com/docs) supplies the browser's standard
Bluetooth API. Neither the app nor the automated test requires a vendor
SDK. No background access or website pass is requested.

## Automated checks

Run these commands from the repository root.

```sh
make deps-web deps-webkit deps-browser
cargo test --locked --lib -p ocw-devices
cargo test --locked --lib -p ocw-web -p ocw-client -- devices heart_rate
make test-web-ble-webkit test-web-ble test-web-hr test-web-ble-emulation test-web-webkit
```

The WebKit Bluetooth test starts a local Hills ride with a simulated
iPhone viewport. It supplies the existing fake GATT services to the real
WebAssembly client and saves screenshots under `test-output/web`.
Check that a late chooser appears, a partial API leaves the buttons
disabled and all requests retain user activation. A missing availability
probe or permission list must still allow manual pairing.

Both loss of permission and resuming a tab must leave control disabled.
While away, revoke only the trainer's grant and check that the strap
keeps its existing listener. Check that five seconds without power
readings clears the displayed watts and cadence and ends control.
Return a permission list captured before a new pairing and verify that
the new device stays connected. Tap Stop during a pending FTMS write
and check that its completion cannot start a second command.
Select two trainers with the same advertised name. Check that the
number beside each power reading matches its control button and that
only the approved trainer receives commands.
Inspect the FTMS writes and indications as well as telemetry. A rejected
control request must leave readings available. Check both an in-session
drop and a full reload. Also simulate losing permission with the link
still up. Both an FTMS Control Not Permitted response to a target and a
[Control Permission Lost status](https://files.bluetooth.com/wp-content/uploads/dlm_uploads/2024/10/FTMS.TS_.p6.pdf#page=51)
must leave readings live and stop automatic control requests. Test this
even with a successful indication queued behind a pending write. If a
trainer advertises the status characteristic but the subscription fails,
it stays read-only. Devices without it can still report a denial on
the control point. Check the existing Chromium tests separately,
including Wahoo control and restoration of the previous target.

## Physical device checks

Use the [setup guide](../../README.md#bluetooth-in-safari). Test on
iPhone and iPad in regular Safari tabs. Record the OS, Safari and extension
versions, sensor models and firmware. Test the same hardware in Chromium,
one controller at a time. Test macOS separately if an adapter is available.

| Step | Evidence |
|---|---|
| Disable the extension, then allow it for the site | Virtual power and the sensor bridge are available. The next tap can open the chooser after setup. |
| Cancel, deny access, turn Bluetooth off and restore it | The ride continues and a deliberate retry works. |
| Pair a strap, then a trainer | Heart rate, watts and cadence change together for ten minutes. The trainer receives no resistance command. |
| Opt in for this trainer | Verify a small reversible gradient change and low ERG target with the rider's consent. Check the FTMS indication and the physical response. Restore the original mode. |
| Stop control, switch trainers, leave the foreground or go out of range | Confirm no new resistance commands. Check fresh readings before allowing control again. |
| Reload with and without site permission and with strap reconnect off | Restore only permitted, remembered devices, once each. No automatic chooser or resistance replay. Manual pairing still works. |

If rendering fails, record the graphics failure separately. For a
Bluetooth failure, record the failing API, error name and elapsed time.
Keep device IDs, names, account details, private URLs and biometric
samples out of issue reports.
