#!/usr/bin/env node
// The close plant models of Open Cycling World from TreeGen Studio
// (threejs-tree-gen, MIT; spec 4.6.1 *Close plant models*, stage T1).
//
//   node plantgen.mjs RECIPE.json… [--out DIR] [--models DIR] [--report FILE]
//
// An offline tool: it runs on a build machine with Node 22 (never in the
// app). Per recipe (tools/plantgen/recipes/*.json: species preset, seed,
// generator version, triangle budget, the basic model it matches) it
//
// 1. grows the tree with the generator (`grow`: the species preset and
//    seed, the recipe's overrides, the basic model's height, and the
//    crown's `spread` searched so that its width to height is the basic
//    model's);
// 2. rebuilds the wood in our low-poly look from the generator's own
//    branch tubes (`lodGrids`: rows × sides per tube): a few rings and
//    sides per tube by branch order, the finest twigs left out by their
//    score (length × radius²) until the wood budget is met;
// 3. merges the leaves into clusters (seeded k-means over the leaf
//    positions, `leafFrames`) and draws each cluster as one closed lump
//    (8 corners, 12 triangles, shared corners like the basic models) –
//    along the cluster's axes, or a level plate for conifers
//    (`lumps.upright`), inside the basic model's cone if asked
//    (`lumps.envelope = "cone"`); no leaf cards, no textures, no alpha;
//    a recipe with `crown.kind = "whorls"` (the Norway spruce) instead gets
//    tiers of drooping, flat-shaded branch fans on the basic model's
//    outline (`whorls` below), with the generator's trunk and bearings;
// 4. scales it to the height and crown size of the basic model it
//    matches (`artwork/3dmodels/flora/<stem>-<v>.glb`), so placement and
//    the road rules stay as they are;
// 5. writes a GLB by the model contract (artwork/3dmodels/README.md): +Y
//    up, metres, origin at the stem base, one node `plant` with the crown
//    slot (`leaf` / `needle`) and `bark`, flat grey vertex colours for the
//    shading (`COLOR_0`, ≤ 1, `extras.ocw.shade_scale`), `TEXCOORD_0.x` the
//    height above the foot (the wind sway), `extras.ocw` with kind,
//    species, variant, height and `level = "close"`.
//
// The generator's own LOD planner (`planTreeLODs`, profile `game` /
// `mobile`) is run for the report: it shows what the generator's reduced
// meshes would cost next to ours.
//
// The output is deterministic: the same recipe and generator version give
// byte-identical files.

import { readFileSync, writeFileSync, mkdirSync } from 'node:fs'
import { dirname, join, basename, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { createTree, grow, planTreeLODs } from 'threejs-tree-gen'

const here = dirname(fileURLToPath(import.meta.url))
const GENERATOR = JSON.parse(
  readFileSync(join(here, 'node_modules/threejs-tree-gen/package.json'), 'utf8'),
)

// ---------------------------------------------------------------- utilities

function mulberry32(seed) {
  let a = seed >>> 0
  return () => {
    a = (a + 0x6d2b79f5) >>> 0
    let t = a
    t = Math.imul(t ^ (t >>> 15), t | 1)
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61)
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

const sub = (a, b) => [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
const add = (a, b) => [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
const mul = (a, s) => [a[0] * s, a[1] * s, a[2] * s]
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
const len = (a) => Math.sqrt(dot(a, a))
const norm = (a) => {
  const l = len(a)
  return l > 1e-12 ? mul(a, 1 / l) : [0, 1, 0]
}
const clamp = (x, lo, hi) => Math.min(hi, Math.max(lo, x))

// Eigen decomposition of a symmetric 3×3 matrix (Jacobi); returns
// [values, vectors (columns as arrays)] sorted by value, largest first.
function eigen3(m) {
  const a = m.map((r) => r.slice())
  const v = [
    [1, 0, 0],
    [0, 1, 0],
    [0, 0, 1],
  ]
  for (let sweep = 0; sweep < 32; sweep++) {
    let off = 0
    for (let p = 0; p < 3; p++) for (let q = p + 1; q < 3; q++) off += a[p][q] * a[p][q]
    if (off < 1e-20) break
    for (let p = 0; p < 3; p++)
      for (let q = p + 1; q < 3; q++) {
        if (Math.abs(a[p][q]) < 1e-20) continue
        const theta = (a[q][q] - a[p][p]) / (2 * a[p][q])
        const t = Math.sign(theta || 1) / (Math.abs(theta) + Math.sqrt(theta * theta + 1))
        const c = 1 / Math.sqrt(t * t + 1),
          s = t * c
        for (let k = 0; k < 3; k++) {
          const akp = a[k][p],
            akq = a[k][q]
          a[k][p] = c * akp - s * akq
          a[k][q] = s * akp + c * akq
        }
        for (let k = 0; k < 3; k++) {
          const apk = a[p][k],
            aqk = a[q][k]
          a[p][k] = c * apk - s * aqk
          a[q][k] = s * apk + c * aqk
        }
        for (let k = 0; k < 3; k++) {
          const vkp = v[k][p],
            vkq = v[k][q]
          v[k][p] = c * vkp - s * vkq
          v[k][q] = s * vkp + c * vkq
        }
      }
  }
  const out = [0, 1, 2].map((i) => [a[i][i], [v[0][i], v[1][i], v[2][i]]])
  out.sort((x, y) => y[0] - x[0])
  return [out.map((o) => Math.max(0, o[0])), out.map((o) => o[1])]
}

// ------------------------------------------------------- the reference model

function readGlb(path) {
  const b = readFileSync(path)
  if (b.readUInt32LE(0) !== 0x46546c67) throw Error(`${path}: not a GLB (an LFS pointer? git lfs pull)`)
  const jl = b.readUInt32LE(12)
  const json = JSON.parse(b.subarray(20, 20 + jl).toString('utf8'))
  // The binary chunk (after the JSON chunk and its 8-byte header).
  Object.defineProperty(json, 'bin', { value: b.subarray(20 + jl + 8), enumerable: false })
  return json
}

// The float VEC3s of an accessor.
function vec3s(j, index) {
  const a = j.accessors[index]
  const v = j.bufferViews[a.bufferView]
  const off = (v.byteOffset ?? 0) + (a.byteOffset ?? 0)
  const stride = v.byteStride ?? 12
  const out = []
  for (let i = 0; i < a.count; i++) {
    const o = off + i * stride
    out.push([j.bin.readFloatLE(o), j.bin.readFloatLE(o + 4), j.bin.readFloatLE(o + 8)])
  }
  return out
}

// The outline of a crown seen from the side: the upper hull of its
// corners' (height, distance from the stem) from the widest low corner to
// the tip, as a function radius(height) (0 above the tip).
function outline(pts, top) {
  const yr = pts.map((p) => [p[1], Math.hypot(p[0], p[2])])
  yr.push([top, 0])
  // Start at the widest corner (the lowest of the widest), then the upper
  // hull to the tip: from each point the next one with the smallest drop
  // in radius per metre of height.
  let start = yr[0]
  for (const p of yr) if (p[1] > start[1] + 1e-6 || (Math.abs(p[1] - start[1]) <= 1e-6 && p[0] < start[0])) start = p
  const hull = [start]
  let cur = start
  while (cur[0] < top - 1e-6) {
    let best = null,
      slope = -Infinity
    for (const p of yr) {
      if (p[0] <= cur[0] + 1e-3) continue
      const s = (p[1] - cur[1]) / (p[0] - cur[0])
      if (s > slope + 1e-9 || (Math.abs(s - slope) <= 1e-9 && p[0] > best[0])) {
        slope = s
        best = p
      }
    }
    hull.push(best)
    cur = best
  }
  return (y) => {
    if (y <= hull[0][0]) return hull[0][1]
    for (let i = 1; i < hull.length; i++)
      if (y <= hull[i][0]) {
        const [a, b] = [hull[i - 1], hull[i]]
        return a[1] + ((b[1] - a[1]) * (y - a[0])) / Math.max(1e-6, b[0] - a[0])
      }
    return 0
  }
}

// The basic model's size: its near node's height, the crown's extent and
// its materials (the slot colours are kept as the defaults).
function reference(models, id) {
  const j = readGlb(join(models, id + '.glb'))
  const node = j.nodes.find((n) => n.name === 'plant')
  const mesh = j.meshes[node.mesh]
  let top = 0
  let crown = null
  const slots = {}
  for (const p of mesh.primitives) {
    const a = j.accessors[p.attributes.POSITION]
    top = Math.max(top, a.max[1])
    const mat = j.materials[p.material]
    slots[mat.name] = mat
    if (mat.name !== 'bark') crown = { min: a.min, max: a.max, slot: mat.name, pts: vec3s(j, p.attributes.POSITION) }
  }
  const radius = (crown.max[0] - crown.min[0] + crown.max[2] - crown.min[2]) / 4
  return {
    top,
    radius,
    crownBase: crown.min[1],
    crownSlot: crown.slot,
    outline: outline(crown.pts, top),
    slots,
    extras: j.asset.extras.ocw,
  }
}

// ------------------------------------------------------------------- wood

// Ring centre and mean radius of a tube's row (the generator's layout:
// (rows + 1) × (sides + 1) vertices per tube, the last of a row repeats
// the seam).
function ring(pos, offset, sides) {
  let c = [0, 0, 0]
  for (let j = 0; j < sides; j++) c = add(c, [pos[(offset + j) * 3], pos[(offset + j) * 3 + 1], pos[(offset + j) * 3 + 2]])
  c = mul(c, 1 / sides)
  let r = 0
  for (let j = 0; j < sides; j++)
    r += len(sub([pos[(offset + j) * 3], pos[(offset + j) * 3 + 1], pos[(offset + j) * 3 + 2]], c))
  return { c, r: r / sides }
}

// Our tube resolution per branch order: [rows, sides].
const TUBE = [
  [7, 8],
  [3, 5],
  [2, 4],
  [1, 3],
]

// `low`: branches that stay below it are left out (m; 0 for a small shrub).
function tubes(g, low = 0.6) {
  const grids = g.lodGrids
  const pos = g.attributes.position.array
  const out = []
  let offset = 0
  for (let i = 0; i < grids.length; i += 3) {
    const rows = grids[i],
      sides = grids[i + 1],
      level = grids[i + 2]
    const start = offset
    offset += (rows + 1) * (sides + 1)
    const [want, s] = TUBE[Math.min(level, TUBE.length - 1)]
    const n = Math.min(want, rows)
    const rings = []
    for (let k = 0; k <= n; k++) rings.push(ring(pos, start + Math.round((k / n) * rows) * (sides + 1), sides))
    let length = 0
    for (let k = 1; k < rings.length; k++) length += len(sub(rings[k].c, rings[k - 1].c))
    if (length < 1e-4) continue
    // Surface roots and shoots along the ground: below the grass, and
    // they would move the stem base (the origin) off the trunk.
    if (level > 0 && Math.max(...rings.map((r) => r.c[1])) < low) continue
    out.push({ level, sides: s, rings, score: length * rings[0].r * rings[0].r, tris: 2 * n * s })
  }
  return out
}

// The tubes kept for `budget` triangles: the trunk always, then by score.
function keepTubes(all, budget) {
  const order = all.map((t, i) => i)
  order.sort((a, b) => {
    const ta = all[a].level === 0 ? 0 : 1,
      tb = all[b].level === 0 ? 0 : 1
    return ta - tb || all[b].score - all[a].score || a - b
  })
  const keep = new Set()
  let tris = 0
  for (const i of order) {
    if (tris + all[i].tris > budget && all[i].level > 0) continue
    keep.add(i)
    tris += all[i].tris
  }
  return all.filter((t, i) => keep.has(i))
}

function woodMesh(list) {
  const P = [],
    N = [],
    I = []
  for (const t of list) {
    const s = t.sides
    // A frame along the tube, carried from ring to ring.
    let dir = norm(sub(t.rings[1].c, t.rings[0].c))
    let u = norm(cross(Math.abs(dir[1]) < 0.9 ? [0, 1, 0] : [1, 0, 0], dir))
    const base = P.length / 3
    for (let k = 0; k < t.rings.length; k++) {
      const next = t.rings[Math.min(k + 1, t.rings.length - 1)].c,
        prev = t.rings[Math.max(k - 1, 0)].c
      const d = norm(sub(next, prev))
      // Parallel transport of u.
      u = norm(sub(u, mul(d, dot(u, d))))
      dir = d
      const w = cross(dir, u)
      const r = Math.max(t.rings[k].r, 0.004)
      for (let j = 0; j < s; j++) {
        const a = (j / s) * Math.PI * 2
        const n = add(mul(u, Math.cos(a)), mul(w, Math.sin(a)))
        const p = add(t.rings[k].c, mul(n, r))
        // Nothing below the ground: the stem base is the origin (a tilted
        // foot ring or a root would reach under it).
        p[1] = Math.max(0, p[1])
        P.push(...p)
        N.push(...n)
      }
    }
    for (let k = 0; k + 1 < t.rings.length; k++)
      for (let j = 0; j < s; j++) {
        const a = base + k * s + j,
          b = base + k * s + ((j + 1) % s),
          c = a + s,
          d = b + s
        // Counter-clockwise seen from outside: (b − a) × (c − a) is the
        // outward radius (the ring turns about the tube's direction).
        I.push(a, b, c, b, d, c)
      }
  }
  return { P, N, I }
}

// ----------------------------------------------------------------- foliage

// The leaves' centres: per leaf the generator records its index, its base,
// its turn (a quaternion), width and length; the centre is half a length
// along the blade's own +Y.
function leafPoints(foliage, leaves) {
  const f = foliage.leafFrames
  const stride = f.length / leaves
  if (!Number.isInteger(stride) || stride < 10) throw Error(`unexpected leafFrames layout (${f.length} / ${leaves})`)
  const pts = []
  for (let i = 0; i < f.length; i += stride) {
    const [x, y, z, w] = [f[i + 4], f[i + 5], f[i + 6], f[i + 7]]
    const up = [2 * (x * y - w * z), 1 - 2 * (x * x + z * z), 2 * (y * z + w * x)]
    const half = f[i + 9] / 2
    pts.push([f[i + 1] + up[0] * half, f[i + 2] + up[1] * half, f[i + 3] + up[2] * half])
  }
  return pts
}

// The crown's height and radius (the leaves' extent across, as the
// basic model's crown).
function crownSize(pts) {
  let lo = [Infinity, Infinity],
    hi = [-Infinity, -Infinity],
    top = 0
  for (const p of pts) {
    lo = [Math.min(lo[0], p[0]), Math.min(lo[1], p[2])]
    hi = [Math.max(hi[0], p[0]), Math.max(hi[1], p[2])]
    top = Math.max(top, p[1])
  }
  return { top, radius: (hi[0] - lo[0] + hi[1] - lo[1]) / 4 }
}

// The generator's tree at the basic model's height, its `spread` searched
// (bisection, within the generator's limits) so that the crown's width to
// height is the basic model's; returns the input and the grown geometry.
function growFitted(recipe, ref) {
  const base = { species: recipe.preset, seed: recipe.seed, height: ref.top, ...(recipe.recipe ?? {}) }
  const make = (input) => {
    const g = grow(input)
    const pts = leafPoints(g.foliage, g.leaves)
    return { input, g, pts, size: crownSize(pts) }
  }
  if (recipe.fit === 'none') return make(base)
  const want = ref.radius / ref.top
  let lo = 0.05,
    hi = 1.5,
    best = null
  for (let it = 0; it < 12; it++) {
    const mid = (lo + hi) / 2
    const r = make({ ...base, spread: +mid.toFixed(4) })
    const ratio = r.size.radius / r.size.top
    if (!best || Math.abs(ratio - want) < Math.abs(best.size.radius / best.size.top - want)) best = r
    else {
      r.g.wood.dispose()
      r.g.foliage.dispose()
    }
    if (ratio > want) hi = mid
    else lo = mid
  }
  return best
}

// Seeded k-means++ with a fixed number of Lloyd steps.
function kmeans(pts, k, seed) {
  const rnd = mulberry32(seed)
  const n = pts.length
  const d2 = new Float64Array(n).fill(Infinity)
  const centres = [pts[Math.floor(rnd() * n)]]
  while (centres.length < k) {
    const c = centres[centres.length - 1]
    let sum = 0
    for (let i = 0; i < n; i++) {
      const p = pts[i]
      const d = (p[0] - c[0]) ** 2 + (p[1] - c[1]) ** 2 + (p[2] - c[2]) ** 2
      if (d < d2[i]) d2[i] = d
      sum += d2[i]
    }
    let x = rnd() * sum,
      pick = n - 1
    for (let i = 0; i < n; i++) {
      x -= d2[i]
      if (x <= 0) {
        pick = i
        break
      }
    }
    centres.push(pts[pick])
  }
  const label = new Int32Array(n)
  let cs = centres.map((c) => c.slice())
  for (let it = 0; it < 24; it++) {
    for (let i = 0; i < n; i++) {
      const p = pts[i]
      let best = 0,
        bd = Infinity
      for (let j = 0; j < k; j++) {
        const c = cs[j]
        const d = (p[0] - c[0]) ** 2 + (p[1] - c[1]) ** 2 + (p[2] - c[2]) ** 2
        if (d < bd) {
          bd = d
          best = j
        }
      }
      label[i] = best
    }
    const sum = cs.map(() => [0, 0, 0, 0])
    for (let i = 0; i < n; i++) {
      const s = sum[label[i]]
      s[0] += pts[i][0]
      s[1] += pts[i][1]
      s[2] += pts[i][2]
      s[3]++
    }
    cs = cs.map((c, j) => (sum[j][3] ? [sum[j][0] / sum[j][3], sum[j][1] / sum[j][3], sum[j][2] / sum[j][3]] : c))
  }
  const groups = cs.map(() => [])
  for (let i = 0; i < n; i++) groups[label[i]].push(pts[i])
  return groups.filter((g) => g.length > 0)
}

// One lump per cluster: a hexagonal bipyramid with jittered corners (8
// corners, 12 triangles), its axes along the cluster's principal axes.
function lumps(groups, opts, seed) {
  const rnd = mulberry32(seed ^ 0x9e3779b9)
  const out = []
  for (const g of groups) {
    let c = [0, 0, 0]
    for (const p of g) c = add(c, p)
    c = mul(c, 1 / g.length)
    const m = [
      [0, 0, 0],
      [0, 0, 0],
      [0, 0, 0],
    ]
    for (const p of g) {
      const d = sub(p, c)
      for (let i = 0; i < 3; i++) for (let j = 0; j < 3; j++) m[i][j] += d[i] * d[j]
    }
    for (let i = 0; i < 3; i++) for (let j = 0; j < 3; j++) m[i][j] /= g.length
    const [vals, vecs] = eigen3(m)
    // Half extents: the spread of the leaves plus a leaf, flattened at
    // most to `flat` of the longest axis.
    const r0 = opts.spread * Math.sqrt(vals[0]) + opts.leaf
    const ext = vals.map((v) => clamp(opts.spread * Math.sqrt(v) + opts.leaf, r0 * opts.flat, r0))
    // The bipyramid's axis is the cluster's thinnest direction (usually
    // about vertical: leaves lie in layers), its ring the other two.
    let ax = [vecs[0], vecs[1], vecs[2]]
    let e = [ext[0], ext[1], ext[2]]
    if (opts.upright) {
      // Conifers: flat plates, level like the tiers of a spruce or the
      // tufts of a pine – the ring across (the spread in x and z, along
      // the cluster's longest level direction), the axis up.
      const [hv, hd] = [m[0][0] + m[2][2], Math.atan2(2 * m[0][2], m[0][0] - m[2][2]) / 2]
      const l0 = (m[0][0] + m[2][2]) / 2 + Math.hypot((m[0][0] - m[2][2]) / 2, m[0][2])
      const l1 = Math.max(0, hv - l0)
      const rx = opts.spread * Math.sqrt(l0) + opts.leaf
      const rz = clamp(opts.spread * Math.sqrt(l1) + opts.leaf, rx * 0.6, rx)
      ax = [
        [Math.cos(hd), 0, Math.sin(hd)],
        [-Math.sin(hd), 0, Math.cos(hd)],
        [0, 1, 0],
      ]
      e = [rx, rz, clamp(opts.spread * Math.sqrt(m[1][1]) + opts.leaf * 0.5, rx * 0.15, rx * opts.flat)]
    }
    if (ax[2][1] < 0) ax[2] = mul(ax[2], -1)
    const corners = []
    const turn = rnd() * Math.PI * 2
    for (let j = 0; j < 6; j++) {
      const a = turn + (j / 6) * Math.PI * 2
      const rr = 0.85 + 0.3 * rnd()
      const h = (j % 2 ? 0.22 : -0.22) * e[2] + (rnd() - 0.5) * 0.2 * e[2]
      corners.push(add(c, add(add(mul(ax[0], Math.cos(a) * e[0] * rr), mul(ax[1], Math.sin(a) * e[1] * rr)), mul(ax[2], h))))
    }
    const top = add(c, add(mul(ax[2], e[2] * (0.9 + 0.3 * rnd())), mul(ax[0], (rnd() - 0.5) * 0.3 * e[0])))
    const bottom = add(c, mul(ax[2], -e[2] * (0.75 + 0.25 * rnd())))
    out.push({ c, corners, top, bottom, jitter: (rnd() - 0.5) * 2 })
  }
  return out
}

// A lump's corners (6 around, the top, the bottom) and its 12 triangles,
// wound outwards from its centre.
function lumpMesh(l) {
  const v = [...l.corners, l.top, l.bottom]
  const tris = []
  for (let j = 0; j < 6; j++) {
    const k = (j + 1) % 6
    tris.push([j, k, 6], [k, j, 7])
  }
  for (const t of tris) {
    const [a, b, c] = t.map((i) => v[i])
    const n = cross(sub(b, a), sub(c, a))
    const mid = mul(add(add(a, b), c), 1 / 3)
    if (dot(n, sub(mid, l.c)) < 0) [t[1], t[2]] = [t[2], t[1]]
  }
  return { v, tris }
}

// ----------------------------------------------------------- conifer whorls

// A conifer's crown as tiers of branch whorls (`crown.kind = "whorls"`,
// spec 4.6.1 *Conifer crowns*): from the lowest tier at the basic model's
// crown base up to a pointed leader, each tier 4 – 7 drooping branches, the
// widest at the bottom, every branch's tip on the basic model's outline
// (`ref.outline`), so the close model keeps the basic model's cone. The
// whorls turn as the generator's own branches do along the trunk (their
// bearings at the same height in the crown), the trunk is the generator's
// (its rings, fitted to the height), and every branch has a short limb in
// `bark` under its needles.
//
// A branch's needles are one closed, drooping fan: three cross sections
// along the branch (a ridge on top and two edges hanging down at the
// sides) and the tip, 16 flat-shaded triangles.

// The generator's first-order branches: height on the trunk (0 – 1 of the
// branched part) and bearing; the trunk's rings.
function generatorLayout(g) {
  const grids = g.lodGrids
  const pos = g.attributes.position.array
  const at = (o) => [pos[o * 3], pos[o * 3 + 1], pos[o * 3 + 2]]
  const branches = []
  let trunk = null
  let offset = 0
  for (let i = 0; i < grids.length; i += 3) {
    const rows = grids[i],
      sides = grids[i + 1],
      level = grids[i + 2]
    if (level === 0 && !trunk) {
      trunk = []
      for (let k = 0; k <= rows; k++) trunk.push(ring(pos, offset + k * (sides + 1), sides))
    } else if (level === 1) {
      const a = at(offset),
        b = at(offset + rows * (sides + 1))
      // Surface roots (at the foot) are not branches of the crown.
      if (a[1] > 0.5) branches.push({ y: a[1], bearing: Math.atan2(b[2] - a[2], b[0] - a[0]) })
    }
    offset += (rows + 1) * (sides + 1)
  }
  branches.sort((p, q) => p.y - q.y || p.bearing - q.bearing)
  const y0 = branches.length ? branches[0].y : 0,
    y1 = branches.length ? branches[branches.length - 1].y : 1
  for (const b of branches) b.u = (b.y - y0) / Math.max(1e-6, y1 - y0)
  return { trunk, branches }
}

// The bearing of the generator's branch nearest to `u` (0 – 1 up the
// branched part), or null.
function bearingAt(branches, u) {
  let best = null
  for (const b of branches) if (!best || Math.abs(b.u - u) < Math.abs(best.u - u)) best = b
  return best ? best.bearing : null
}

const lerp = (a, b, t) => a + (b - a) * t

// A closed solid from consecutive cross sections (each `n` corners, the
// same order) and a tip: triangles wound outwards (each checked against the
// middle of its own segment), returned as flat-shaded corners.
function sectionSolid(sections, tip) {
  const n = sections[0].length
  const tris = []
  const centre = (pts) => mul(pts.reduce((a, p) => add(a, p), [0, 0, 0]), 1 / pts.length)
  const face = (a, b, c, inside) => {
    const nrm = cross(sub(b, a), sub(c, a))
    const mid = mul(add(add(a, b), c), 1 / 3)
    tris.push(dot(nrm, sub(mid, inside)) < 0 ? [a, c, b] : [a, b, c])
  }
  // The cap at the trunk.
  face(sections[0][0], sections[0][1], sections[0][2], centre([...sections[0], ...sections[1]]))
  for (let k = 0; k + 1 < sections.length; k++) {
    const [s0, s1] = [sections[k], sections[k + 1]]
    const inside = centre([...s0, ...s1])
    for (let j = 0; j < n; j++) {
      const m = (j + 1) % n
      face(s0[j], s0[m], s1[j], inside)
      face(s0[m], s1[m], s1[j], inside)
    }
  }
  const last = sections[sections.length - 1]
  const inside = centre([...last, tip])
  for (let j = 0; j < n; j++) face(last[j], last[(j + 1) % n], tip, inside)
  return tris
}

function whorls(recipe, ref, g) {
  const o = recipe.crown
  const rnd = mulberry32(recipe.seed ^ 0x5bd1e995)
  const { trunk, branches } = generatorLayout(g)
  const top = ref.top
  const base = ref.crownBase
  const span = top - base
  const R = ref.outline
  // The tiers' tip heights: from the crown base to `o.top` of the crown,
  // closer together towards the top (`o.closer`), each moved by up to
  // `o.jitter` of its gap.
  const n = o.tiers
  const heights = []
  for (let i = 0; i < n; i++) {
    const u = Math.pow(i / (n - 1), o.closer)
    heights.push(base + span * o.top * u)
  }
  for (let i = 1; i < n - 1; i++) heights[i] += (rnd() - 0.5) * 2 * o.jitter * (heights[i + 1] - heights[i - 1]) / 2
  const fans = []
  const limbs = []
  const up = [0, 1, 0]
  let turn = rnd() * Math.PI * 2
  for (let i = 0; i < n; i++) {
    const t = i / (n - 1)
    // Branches per tier: `o.branches` [bottom, top], ±1 by the seed.
    const k = clamp(Math.round(lerp(o.branches[0], o.branches[1], t) + (rnd() - 0.5) * 1.6), 4, 7)
    // The whorl's turn: the generator's branch at this height in the crown,
    // else a golden-angle step.
    const gb = bearingAt(branches, t)
    turn = gb !== null ? gb : turn + 2.39996
    // The tier's branches hang down over the gap to the tier below (the
    // basic model's stacked cones): `o.droop` of that gap.
    const gap = i > 0 ? heights[i] - heights[i - 1] : heights[1] - heights[0]
    const drop0 = lerp(o.droop[0], o.droop[1], t) * gap
    const rise = lerp(o.rise[0], o.rise[1], t)
    for (let b = 0; b < k; b++) {
      const bearing = turn + (b / k) * Math.PI * 2 + (rnd() - 0.5) * (Math.PI / k) * o.spin
      const dir = [Math.cos(bearing), 0, Math.sin(bearing)]
      const side = [-dir[2], 0, dir[0]]
      // The tip on the outline (a little in or out by the seed), the
      // attachment higher by the droop.
      const yTip = heights[i] + (rnd() - 0.5) * o.jitter * 0.6
      const fill = 1 - o.ragged * rnd()
      let reach = R(yTip) * fill
      reach = Math.max(reach, o.min_reach * span)
      const drop = drop0 * (0.9 + 0.2 * rnd())
      const lift = rise * reach
      const attach = [0, yTip + drop, 0]
      // The branch's line: out along `dir`, a slight arch (`rise`), then
      // down to the tip (`curve` 1: straight like a cone's side, 2: a dome).
      const P = (s) => add(add(attach, mul(dir, reach * s)), mul(up, lift * s - (drop + lift) * Math.pow(s, o.curve)))
      const W = reach * clamp((Math.PI / k) * o.width, 0.18, 0.7)
      const H = reach * lerp(o.hang[0], o.hang[1], t)
      const th = reach * o.thick
      const section = (s, w, h, ridge) => {
        const c = P(s)
        return [add(c, mul(up, ridge)), add(add(c, mul(side, w)), mul(up, -h)), add(add(c, mul(side, -w)), mul(up, -h))]
      }
      const sections = [
        section(0, W * 0.12, H * 0.15, th * 1.2),
        section(0.45, W, H * 0.8, th),
        section(0.8, W * 0.8, H, th * 0.6),
      ]
      const tip = add(P(1), mul(up, -H * 0.35))
      fans.push({ tris: sectionSolid(sections, tip), jitter: (rnd() - 0.5) * 2 })
      // The limb under the needles: from the trunk to half the branch.
      const lr = Math.max(0.02, reach * o.limb)
      limbs.push({
        level: 1,
        sides: 3,
        rings: [
          { c: add(P(0), mul(up, -H * 0.05)), r: lr },
          { c: add(P(0.5), mul(up, -H * 0.3)), r: lr * 0.4 },
        ],
      })
    }
  }
  // The leader: a slim spike from the top tier's tips to the tip, as wide
  // there as the outline.
  const lb = heights[n - 1]
  const lr = Math.max(0.12, R(lb) * 0.8)
  const leaderBase = [0, 1, 2, 3, 4].map((j) => {
    const a = turn + (j / 5) * Math.PI * 2
    return [Math.cos(a) * lr, lb, Math.sin(a) * lr]
  })
  const leaderBelow = [0, lb - lr * 0.6, 0]
  {
    const tris = []
    const inside = [0, (lb + top) / 2, 0]
    for (let j = 0; j < 5; j++) {
      const [a, b] = [leaderBase[j], leaderBase[(j + 1) % 5]]
      for (const [p, q, r, c] of [
        [a, b, [0, top, 0], inside],
        [b, a, leaderBelow, [0, lb - lr * 0.5, 0]],
      ]) {
        const nrm = cross(sub(q, p), sub(r, p))
        const mid = mul(add(add(p, q), r), 1 / 3)
        tris.push(dot(nrm, sub(mid, c)) < 0 ? [p, r, q] : [p, q, r])
      }
    }
    fans.push({ tris, jitter: 0.5 })
  }
  // The trunk: the generator's rings, fitted to end inside the leader;
  // `o.trunk` scales its girth.
  const tLast = trunk[trunk.length - 1]
  const tTop = tLast.c[1]
  const sy = (lb + (top - lb) * 0.3) / tTop
  const keep = [0, 1, 2, 3, 4, 5, 6, 7].map((k) => trunk[Math.round((k / 7) * (trunk.length - 1))])
  const stem = {
    level: 0,
    sides: 8,
    // Its lean taken out (the top over the foot, under the leader), `o.bend`
    // of its curve kept.
    rings: keep.map((r) => {
      const u = r.c[1] / tTop
      const x = (r.c[0] - keep[0].c[0] - u * (tLast.c[0] - keep[0].c[0])) * o.bend
      const z = (r.c[2] - keep[0].c[2] - u * (tLast.c[2] - keep[0].c[2])) * o.bend
      return { c: [x, r.c[1] * sy, z], r: r.r * o.trunk }
    }),
  }
  return { fans, wood: woodMesh([stem, ...limbs]) }
}

// ------------------------------------------------------------------ build

function build(recipe, models) {
  if (recipe.generator?.version !== GENERATOR.version)
    throw Error(`${recipe.id}: made with threejs-tree-gen ${recipe.generator?.version}, installed ${GENERATOR.version}`)
  const ref = reference(models, recipe.matches)
  const fitted = growFitted(recipe, ref)
  // The generator's own LOD planner, for the report.
  const tree = createTree(fitted.input)
  const plans = {}
  for (const profile of ['game', 'mobile']) {
    const plan = planTreeLODs(tree, { profile, count: 4, system: 'none' })
    plans[profile] = plan.levels.map((l) => l.triangles)
  }
  const budget = recipe.triangles
  // What the search left of the crown's shape is fitted by a scale, before
  // the lumps are made (so they keep their own proportions): across by
  // the crown radius, up by the height.
  const pre = { y: ref.top / fitted.size.top, xz: ref.radius / fitted.size.radius }
  const P0 = (p) => [p[0] * pre.xz, p[1] * pre.y, p[2] * pre.xz]
  let wood, faces, clusters
  const whorled = recipe.crown?.kind === 'whorls'
  if (whorled) {
    // A conifer's tiers of branch whorls, built on the basic model's
    // outline (already at its size: no pre-scale).
    const w = whorls(recipe, ref, fitted.g.wood)
    wood = w.wood
    faces = w.fans.map((f) => ({ flat: true, tris: f.tris, v: f.tris.flat(), jitter: f.jitter }))
    clusters = w.fans.length
  } else {
    // Wood.
    const all = tubes(fitted.g.wood).map((t) => ({
      ...t,
      rings: t.rings.map((r) => ({ c: P0(r.c), r: r.r * pre.y })),
    }))
    wood = woodMesh(keepTubes(all, budget.wood))
    // Foliage: clusters of leaves.
    const pts = fitted.pts.map(P0)
    const k = Math.floor(budget.foliage / 12)
    const groups = kmeans(pts, k, recipe.seed)
    const ls = lumps(groups, recipe.lumps, recipe.seed)
    faces = ls.map(lumpMesh).map((f, i) => ({ ...f, jitter: ls[i].jitter }))
    clusters = ls.length
  }
  // A spruce's cone (`lumps.envelope = "cone"`): no lump corner beyond the
  // basic model's cone at its height, so the crown tapers to the tip like
  // the basic model's.
  if (recipe.lumps?.envelope === 'cone') {
    const span = Math.max(1, ref.top - ref.crownBase)
    for (const l of faces)
      for (const v of l.v) {
        const rmax = ref.radius * 1.1 * clamp((ref.top - v[1]) / span, 0.06, 1)
        const r = Math.hypot(v[0], v[2])
        if (r > rmax) {
          v[0] *= rmax / r
          v[2] *= rmax / r
        }
      }
  }
  // The exact fit to the basic model: height (stem base to top) and crown
  // radius.
  let top = 0
  for (let i = 1; i < wood.P.length; i += 3) top = Math.max(top, wood.P[i])
  let lo = [Infinity, Infinity],
    hi = [-Infinity, -Infinity],
    crownLo = Infinity
  for (const l of faces)
    for (const v of l.v) {
      top = Math.max(top, v[1])
      crownLo = Math.min(crownLo, v[1])
      lo = [Math.min(lo[0], v[0]), Math.min(lo[1], v[2])]
      hi = [Math.max(hi[0], v[0]), Math.max(hi[1], v[2])]
    }
  const radius = (hi[0] - lo[0] + hi[1] - lo[1]) / 4
  const sy = ref.top / top
  const sxz = ref.radius / radius
  const S = (p) => [p[0] * sxz, p[1] * sy, p[2] * sxz]
  // Normals under a non-uniform scale: the inverse transpose.
  const SN = (n) => norm([n[0] / sxz, n[1] / sy, n[2] / sxz])
  const H = ref.top
  const crownBase = crownLo * sy
  // Shading (flat grey vertex colours times the slot colour; ≤ 1 in the
  // file, × shade_scale when drawn).
  const shadeScale = 1.1
  const crown = { P: [], N: [], C: [], U: [], I: [] }
  const shadeOf = (p, n, jitter) => {
    const h = clamp((p[1] - crownBase) / Math.max(1e-3, H - crownBase), 0, 1)
    const out = clamp(Math.hypot(p[0], p[2]) / Math.max(0.1, ref.radius), 0, 1.2)
    // Lighter at the top and outside, darker underneath and inside.
    const shade = clamp(
      0.56 + 0.24 * h + 0.12 * out + 0.12 * Math.max(0, n[1]) - 0.1 * Math.max(0, -n[1]) + 0.05 * jitter,
      0.35,
      shadeScale,
    )
    return shade / shadeScale
  }
  faces.forEach((l) => {
    if (l.flat) {
      // Flat-shaded triangles: their own corners and the face's normal.
      for (const t of l.tris) {
        const v = t.map(S)
        const n = norm(cross(sub(v[1], v[0]), sub(v[2], v[0])))
        for (const p of v) {
          const g = shadeOf(p, n, l.jitter)
          crown.I.push(crown.P.length / 3)
          crown.P.push(...p)
          crown.N.push(...n)
          crown.C.push(g, g, g, 1)
          crown.U.push(Math.max(0, p[1]), 0)
        }
      }
      return
    }
    const v = l.v.map(S)
    const vn = v.map(() => [0, 0, 0])
    for (const t of l.tris) {
      const n = cross(sub(v[t[1]], v[t[0]]), sub(v[t[2]], v[t[0]]))
      for (const i of t) vn[i] = add(vn[i], n)
    }
    const base = crown.P.length / 3
    v.forEach((p, i) => {
      const n = norm(vn[i])
      const g = shadeOf(p, n, l.jitter)
      crown.P.push(...p)
      crown.N.push(...n)
      crown.C.push(g, g, g, 1)
      crown.U.push(Math.max(0, p[1]), 0)
    })
    for (const t of l.tris) crown.I.push(...t.map((i) => base + i))
  })
  const bark = { P: [], N: [], C: [], U: [], I: wood.I }
  for (let i = 0; i < wood.P.length; i += 3) {
    const p = S([wood.P[i], wood.P[i + 1], wood.P[i + 2]])
    bark.P.push(...p)
    bark.N.push(...SN([wood.N[i], wood.N[i + 1], wood.N[i + 2]]))
    // Darker at the foot and inside the crown, lighter on the lit side.
    const g = clamp(0.72 + 0.2 * Math.min(1, p[1] / 3) + 0.06 * wood.N[i + 1], 0.5, 1) / shadeScale
    bark.C.push(g, g, g, 1)
    bark.U.push(Math.max(0, p[1]), 0)
  }
  const id = recipe.id
  const extras = {
    ocw: {
      schema: 1,
      kind: 'plant',
      id,
      species: recipe.species,
      variant: recipe.variant,
      height_m: ref.extras.height_m,
      level: 'close',
      matches: recipe.matches,
      shade_scale: shadeScale,
      generator: `threejs-tree-gen ${GENERATOR.version}`,
      preset: recipe.preset,
      seed: recipe.seed,
    },
  }
  const mats = [
    { name: ref.crownSlot, color: ref.slots[ref.crownSlot].pbrMetallicRoughness.baseColorFactor, roughness: 0.85 },
    { name: 'bark', color: ref.slots.bark.pbrMetallicRoughness.baseColorFactor, roughness: 0.9 },
  ]
  const glb = writeGlb({ extras, mats, prims: [crown, bark] })
  const stats = {
    id,
    preset: recipe.preset,
    seed: recipe.seed,
    triangles: crown.I.length / 3 + bark.I.length / 3,
    crown_triangles: crown.I.length / 3,
    wood_triangles: bark.I.length / 3,
    vertices: crown.P.length / 3 + bark.P.length / 3,
    bytes: glb.length,
    height: +H.toFixed(3),
    scale_y: +(sy * (whorled ? 1 : pre.y)).toFixed(3),
    scale_xz: +(sxz * (whorled ? 1 : pre.xz)).toFixed(3),
    clusters,
    spread: fitted.input.spread ?? null,
    generator_full: tree.stats.triangles,
    generator_leaves: tree.stats.leaves,
    generator_game: plans.game,
    generator_mobile: plans.mobile,
  }
  tree.traverse?.((o) => o.geometry?.dispose?.())
  fitted.g.wood.dispose()
  fitted.g.foliage.dispose()
  return { glb, stats }
}

// --------------------------------------------------------------- the writer

function f32(arr) {
  return Buffer.from(new Float32Array(arr).buffer)
}

function writeGlb({ extras, mats, prims }) {
  const views = [],
    accessors = [],
    chunks = []
  let offset = 0
  const push = (buf, target) => {
    const pad = (4 - (buf.length % 4)) % 4
    views.push({ buffer: 0, byteLength: buf.length, byteOffset: offset, target })
    chunks.push(buf, Buffer.alloc(pad))
    offset += buf.length + pad
    return views.length - 1
  }
  const primitives = prims.map((p, m) => {
    const n = p.P.length / 3
    const min = [Infinity, Infinity, Infinity],
      max = [-Infinity, -Infinity, -Infinity]
    const pf = new Float32Array(p.P)
    for (let i = 0; i < pf.length; i++) {
      min[i % 3] = Math.min(min[i % 3], pf[i])
      max[i % 3] = Math.max(max[i % 3], pf[i])
    }
    const acc = (view, type, count, extra = {}) => {
      accessors.push({ bufferView: view, componentType: 5126, count, type, ...extra })
      return accessors.length - 1
    }
    const POSITION = acc(push(f32(p.P), 34962), 'VEC3', n, { max, min })
    const NORMAL = acc(push(f32(p.N), 34962), 'VEC3', n)
    const COLOR_0 = acc(push(f32(p.C), 34962), 'VEC4', n)
    const TEXCOORD_0 = acc(push(f32(p.U), 34962), 'VEC2', n)
    // The picture coordinates (the ground plants, ground.mjs).
    const TEXCOORD_1 = p.V ? acc(push(f32(p.V), 34962), 'VEC2', n) : undefined
    const big = n > 65535
    const ib = big ? Buffer.from(new Uint32Array(p.I).buffer) : Buffer.from(new Uint16Array(p.I).buffer)
    accessors.push({ bufferView: push(ib, 34963), componentType: big ? 5125 : 5123, count: p.I.length, type: 'SCALAR' })
    return { attributes: { COLOR_0, NORMAL, POSITION, TEXCOORD_0, TEXCOORD_1 }, indices: accessors.length - 1, material: m }
  })
  const json = {
    accessors,
    asset: {
      copyright:
        'Open Cycling World contributors; generated with TreeGen Studio (threejs-tree-gen), Copyright (c) 2026 SamG-Coder and contributors; licence MIT',
      extras,
      // The contract's writer name (the generator and its version are in
      // extras.ocw), so a re-import leaves the file as it is.
      generator: 'ocw-assets (Open Cycling World)',
      version: '2.0',
    },
    bufferViews: views,
    buffers: [{ byteLength: offset }],
    materials: mats.map((m) => ({
      name: m.name,
      pbrMetallicRoughness: { baseColorFactor: m.color, metallicFactor: 0, roughnessFactor: m.roughness },
    })),
    meshes: [{ name: 'plant', primitives }],
    nodes: [{ mesh: 0, name: 'plant' }],
    scene: 0,
    scenes: [{ nodes: [0] }],
  }
  let js = Buffer.from(JSON.stringify(json), 'utf8')
  js = Buffer.concat([js, Buffer.alloc((4 - (js.length % 4)) % 4, 0x20)])
  const bin = Buffer.concat(chunks)
  const header = Buffer.alloc(12)
  header.writeUInt32LE(0x46546c67, 0)
  header.writeUInt32LE(2, 4)
  header.writeUInt32LE(12 + 8 + js.length + 8 + bin.length, 8)
  const jh = Buffer.alloc(8)
  jh.writeUInt32LE(js.length, 0)
  jh.writeUInt32LE(0x4e4f534a, 4)
  const bh = Buffer.alloc(8)
  bh.writeUInt32LE(bin.length, 0)
  bh.writeUInt32LE(0x004e4942, 4)
  return Buffer.concat([header, jh, js, bh, bin])
}

// ------------------------------------------------------------------- main

function main() {
  const args = process.argv.slice(2)
  let out = resolve(here, '../../artwork/3dmodels/flora/close')
  let models = resolve(here, '../../artwork/3dmodels')
  let report = null
  const recipes = []
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--out') out = resolve(args[++i])
    else if (args[i] === '--models') models = resolve(args[++i])
    else if (args[i] === '--report') report = resolve(args[++i])
    else recipes.push(resolve(args[i]))
  }
  if (!recipes.length) {
    console.error('usage: node plantgen.mjs RECIPE.json… [--out DIR] [--models DIR] [--report FILE]')
    process.exit(2)
  }
  mkdirSync(out, { recursive: true })
  const rows = []
  for (const r of recipes) {
    const recipe = JSON.parse(readFileSync(r, 'utf8'))
    const t0 = Date.now()
    const { glb, stats } = build(recipe, models)
    const file = join(out, basename(recipe.id) + '.glb')
    writeFileSync(file, glb)
    stats.ms = Date.now() - t0
    rows.push(stats)
    console.log(`${file}: ${stats.triangles} triangles (crown ${stats.crown_triangles}, wood ${stats.wood_triangles}), ${stats.vertices} vertices, ${stats.bytes} B, height ${stats.height} m, scale y ${stats.scale_y} xz ${stats.scale_xz}`)
  }
  if (report) writeFileSync(report, JSON.stringify(rows, null, 1) + '\n')
}

// (ground.mjs imports the helpers.)
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main()

export { GENERATOR, add, clamp, cross, dot, keepTubes, kmeans, leafPoints, len, lerp, lumpMesh, lumps, mul, mulberry32, norm, sub, tubes, woodMesh, writeGlb }
