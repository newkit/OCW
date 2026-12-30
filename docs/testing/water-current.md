# Checking stream motion

The optional [detailed water](water-detail.md) builder records a
velocity in metres per second at each stream vertex. It follows the
fitted downhill tangent. The estimate rises with width and slope, up
to 1.8 m/s. The builder stores 35% of the centre speed at a bank and
zero on the last row of a fitted bed.

The renderer estimates a current on narrow `WATR` stream lines using
the same speed limit and bank ratio. Both adjoining legs must fall in
the mapped direction. A flat spot, a rise or a turn back on itself can
stop the current. At a tile cut the two sides meet halfway along
the repeated span. Both know the same slope there, even when both
samples lie on one side of the border. At a corner with several
possible neighbours they can instead meet at the sample and slow
to rest there. If either tile leaves the view or has yet to arrive,
the other covers the part of the shared span on its own ground.
At a shallow angle this can include a bank beyond the midpoint.
While waiting, an exposed tip fades at the last known sample.
A true spring keeps its first span when both tiles are present.
Over the last four metres of a fitted bed the current blends into
that of the adjoining line. The renderer follows the distance along
the bed so both banks blend together on a bend. This is a visual
estimate. No measurement of discharge or rider physics is involved.

## Reproduce the renderer check

Run these commands from the repository root. The last test needs a
rendering adapter. A software Vulkan device works on Linux. No window,
local world files or game server are needed.

```sh
cargo test --locked --lib -p ocw-worldgen water::detail
cargo test --locked --lib -p ocw-render water
WGPU_BACKEND=vulkan cargo test --locked -p ocw-render --test water_current_gpu -- --ignored
```

The test draws five strips at 40 pixels per metre with wind turned off.
In 100 ms the two 1 m/s patterns must move four pixels in opposite
directions, within one pixel. The second strip is on a tile displaced
by 32 m east and 48 m south and rotated a quarter turn. Its local
negative Z velocity must become negative X in the ride. The translation
must leave its speed unchanged. Matching the shifted frames must reduce
the error. A pond and a wide river share the camera and must remain
still. In the fifth strip the fitted stream meets a separate mesh with
no velocity data. The GPU must draw water on both sides. The mean RGB
step across the shared edge in the centre must stay below two levels
per channel on an 8-bit target.

With snow on the ground, the test changes the colour behind that
strip from black to white. The centre of the water should change
by less than 36 levels per channel on average. At the outer edge
more than 192 levels of contrast should remain. This catches snow
showing through a bed end and a bank that no longer fades out.

## Check in the pilot

For a native comparison, build the same enhanced Earth tiles once and
run the same client twice, first with `OCW_WATER_FLOW=off`, then with
the variable unset. The switch is read once per process. Both runs
retain the bed and the original wind effects. Compare at the same time
of day, camera, scale and weather.

* Follow the Rennbach in tile `32N/457/5404`, near 216 m east and
  332 m south of the northwest corner. Look for movement downstream
  even with the wind against the current. Check the banks at low
  speed. Check for moving light on the falling spans on either side of the
  join. The nearby pond retains the wind layer alone.
* Look down and along the reach. Watch through a bend, a quiet
  transition and a tile reload. The pattern uses session coordinates
  and the shared render clock. A rotation must turn a velocity. A
  change of origin must leave it unchanged.
* Check close up and from beyond 100 m. Current highlights fade with
  distance and pixel footprint. The fine layer disappears first.
  Compare frame times on a moving bike and check the graphics API on
  each test device before drawing conclusions about cost.

A tile with a current uses one extra pair of floats per water
vertex. Zeros keep nearby ponds and wide rivers still. A tile with
only calm ribbons and no fitted stream keeps the original vertex
layout. The shader uses the existing material and draw pass. No texture
download, per-frame mesh update or additional world request is needed.
