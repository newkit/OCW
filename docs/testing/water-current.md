# Checking stream motion

The optional [detailed water](water-detail.md) builder records a
velocity in metres per second at each stream vertex. It follows the
fitted downhill tangent. The estimate rises with width and slope, up
to 1.8 m/s. It falls to 35% at a bank and zero where a fitted reach
meets the original stream. This is a visual estimate. There are no
measurements of discharge or changes to the rider simulation.

## Reproduce the renderer check

Run these commands from the repository root. The last test needs a
rendering adapter. A software Vulkan device works on Linux. No window,
local world files or game server are needed.

```sh
cargo test --locked --lib -p ocw-worldgen water::detail
cargo test --locked --lib -p ocw-render water
WGPU_BACKEND=vulkan cargo test --locked -p ocw-render --test water_current_gpu -- --ignored
```

The test draws four strips at 40 pixels per metre with wind turned off.
In 100 ms the two 1 m/s patterns must move four pixels in opposite
directions, within one pixel. The second strip is on a tile displaced
by 32 m east and 48 m south and rotated a quarter turn. Its local
negative Z velocity must become negative X in the ride. The translation
must leave its speed unchanged. Matching the shifted frames must reduce
the error. A pond and an older stream share the camera and must remain
still.

## Check in the pilot

For a native comparison, build the same enhanced Earth tiles once and
run the same client twice, first with `OCW_WATER_FLOW=off`, then with
the variable unset. The switch is read once per process. Both runs
retain the bed and the original wind effects. Compare at the same time
of day, camera, scale and weather.

* Follow the Rennbach in tile `32N/457/5404`, near 216 m east and
  332 m south of the northwest corner. Look for movement downstream
  even with the wind against the current. Check the banks at low
  speed. Old spans and the nearby pond retain the wind layer alone.
* Look down and along the reach. Watch through a bend, a quiet
  transition and a tile reload. The pattern uses session coordinates
  and the shared render clock. A rotation must turn a velocity. A
  change of origin must leave it unchanged.
* Check close up and from beyond 100 m. Current highlights fade with
  distance and pixel footprint. The fine layer disappears first.
  Compare frame times on a moving bike and check the graphics API on
  each test device before drawing conclusions about cost.

On a mixed tile the mesh uses one extra pair of floats per water
vertex. Zeros keep the pond and original spans still. A tile without
a fitted stream keeps the original vertex layout. The shader uses
the existing material and draw pass. No texture download, per-frame
mesh update or additional world request is needed.
