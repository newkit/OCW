#!/usr/bin/env node
// The small plants beside the road of Open Cycling World from TreeGen Studio
// (threejs-tree-gen, MIT; spec 4.6.2 *Real plants near the camera*, realism
// plan stage G1): grass, dry stalks, ferns, bilberry, heather, a small shrub
// and a meadow flower.
//
//   node ground.mjs RECIPE.json… [--out DIR] [--report FILE]
//
// An offline tool like plantgen.mjs, whose helpers it uses. Per recipe
// (recipes/ground/*.json) it grows the plant in the generator's finest
// detail (`closeup`: real blades and fronds, thousands of triangles; no
// picture cards), reads the shapes back from it and builds a plant of a few
// dozen triangles from them:
//
// - `grass`: some of its blades, each a bent strip that ends in a point;
// - `stalks`: some of its flowering stems with their heads, and a few blades;
// - `flower`: some of its flowers on their stems, over blades of a grass;
// - `fern`: its fronds, each pinna a triangle (every few pinnae one);
// - `shrub`: its stems, its leaves gathered into folded leaves of two
//   triangles (`leaves.kind = "kite"`) round a dark core that hides what
//   lies behind, or thin upright twigs (`"twig"`, heather; some in flower)
//   out of a low, uneven dome (`cushion`, also bilberry's core).
//
// A plant is made for a bit of ground detail of the size `size_m` (its
// height, `ocw_render::ground_detail::Kind::size`) and drawn scaled by the
// bit's size. The files follow the model contract (artwork/3dmodels/README.md)
// with these slots: `leaf` (the bit's own colour by region, season and
// chance), `leaf_core` (the same, for the core), `bark` (woody stems) and
// `petal` (its vertex colours). The vertex colours of `leaf` are shading whose
// mean over the area is 1 (× `shade_scale`), so a plant has the colour of the
// simple bit it stands in for. Leaves are single sheets drawn from both
// sides; their normals lean up, like the simple bits' blades, so both take
// the same light.
//
// TEXCOORD_0.x is the height above the ground (the sway, the snow).
// TEXCOORD_1 is kept for pictures (stage TX18): u across the part (0 … 1),
// v along it from its foot to its tip, for every blade, pinna, leaf, shoot,
// petal and stem alike; the slot says which picture.

import { readFileSync, writeFileSync, mkdirSync } from 'node:fs'
import { dirname, join, basename, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { grow } from 'threejs-tree-gen'
import {
  GENERATOR, add, clamp, cross, dot, keepTubes, kmeans, leafPoints, len, lerp, lumpMesh, lumps, mul,
  mulberry32, norm, sub, tubes, woodMesh, writeGlb,
} from './plantgen.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const UP = [0, 1, 0]
const SHADE_SCALE = 1.6

// ------------------------------------------------- the generator's surfaces

// The surfaces of a grown herb: the generator draws every blade, stem, pinna
// and petal as one grid of (rows + 1) × (cols + 1) vertices, row by row from
// the foot to the tip. Returns them in the order they were drawn.
function sheets(g) {
  const pos = g.attributes.position.array,
    uv = g.attributes.uv.array,
    index = g.index.array
  const n = pos.length / 3
  // Where a grid ends: no triangle joins the vertices before and after.
  const reach = new Int32Array(n).fill(-1)
  for (let i = 0; i < index.length; i += 3) {
    const lo = Math.min(index[i], index[i + 1], index[i + 2]),
      hi = Math.max(index[i], index[i + 1], index[i + 2])
    reach[lo] = Math.max(reach[lo], hi)
  }
  const at = (i) => [pos[i * 3], pos[i * 3 + 1], pos[i * 3 + 2]]
  const out = []
  let start = 0
  while (start < n) {
    let end = reach[start]
    for (let i = start; i <= end; i++) end = Math.max(end, reach[i])
    if (end <= start) {
      start++
      continue
    }
    // The first triangles use the first two vertices of rows 0 and 1.
    const stride = strideOf(index, start, end)
    const rows = (end + 1 - start) / stride
    if (stride < 2 || !Number.isInteger(rows)) throw Error(`a surface of ${end + 1 - start} vertices is no grid of ${stride}`)
    const point = (j, i) => at(start + j * stride + i)
    const path = [],
      side = [],
      half = []
    let closed = true
    for (let j = 0; j < rows; j++) {
      const a = point(j, 0),
        b = point(j, stride - 1)
      let c = [0, 0, 0]
      for (let i = 0; i < stride; i++) c = add(c, point(j, i))
      path.push(mul(c, 1 / stride))
      side.push(norm(sub(b, a)))
      let w = 0
      for (let i = 0; i < stride; i++) w = Math.max(w, len(sub(point(j, i), path[j])))
      half.push(w)
      if (len(sub(a, b)) > 0.05 * w + 1e-7) closed = false
    }
    const U = (uv[start * 2] - 0.5) * 4,
      V = (uv[start * 2 + 1] - 0.5) * 4
    out.push({ panel: Math.floor(U) + 2 * Math.floor(V), closed, path, side, half, cols: stride - 1, points: Array.from({ length: end + 1 - start }, (_, i) => at(start + i)) })
    start = end + 1
  }
  return out
}

// Vertices per row of the grid from `start`: its first cell joins them.
let cursor = { index: null, first: null }
function strideOf(index, start, end) {
  if (cursor.index !== index) {
    const first = new Map()
    for (let i = 0; i < index.length; i += 3) {
      const t = [index[i], index[i + 1], index[i + 2]]
      const lo = Math.min(...t)
      for (const k of t) if (k > lo + 1) first.set(lo, Math.min(first.get(lo) ?? Infinity, k))
    }
    cursor = { index, first }
  }
  return Math.min(cursor.first.get(start) ?? end + 1, end + 1) - start
}

// The point, side and half width at `t` (0 – 1) along a surface.
function along(s, t) {
  const x = clamp(t, 0, 1) * (s.path.length - 1)
  const i = Math.min(s.path.length - 2, Math.floor(x)),
    f = x - i
  const mix = (a, b) => add(mul(a, 1 - f), mul(b, f))
  return { p: mix(s.path[i], s.path[i + 1]), side: norm(mix(s.side[i], s.side[i + 1])), half: lerp(s.half[i], s.half[i + 1], f) }
}
const lengthOf = (s) => s.path.reduce((l, p, i) => (i ? l + len(sub(p, s.path[i - 1])) : 0), 0)

// ------------------------------------------------------------- what we build

// Triangles by slot; every vertex with its place, normal, shade and picture
// coordinates.
class Plant {
  constructor() {
    this.slots = {}
  }
  slot(name) {
    return (this.slots[name] ??= { P: [], N: [], C: [], V: [], I: [] })
  }
  vertex(name, p, n, shade, uv) {
    const s = this.slot(name)
    s.P.push(p)
    s.N.push(norm(n))
    s.C.push(Array.isArray(shade) ? shade : [shade, shade, shade])
    s.V.push(uv)
    return s.P.length - 1
  }
  // A triangle whose front is where its normals point (the sheets are drawn
  // from both sides, but the contract asks for it).
  tri(name, a, b, c) {
    const s = this.slot(name)
    const n = cross(sub(s.P[b], s.P[a]), sub(s.P[c], s.P[a]))
    const want = add(add(s.N[a], s.N[b]), s.N[c])
    if (dot(n, want) < 0) s.I.push(a, c, b)
    else s.I.push(a, b, c)
  }
  triangles() {
    return Object.values(this.slots).reduce((t, s) => t + s.I.length / 3, 0)
  }
}

// A normal that leans up: `lean` of the way from up to `n`'s own direction.
const soft = (n, lean) => add(UP, mul([n[0], 0, n[2]], lean))

// A strip along a surface: `segs` pieces, the last ending in a point.
// `width` scales its half width, `min` is the least.
function strip(plant, slot, s, { segs, width = 1, min = 0, from = 0, to = 1, shade, tip = true, lean = 0.4, taper = null }) {
  const out = norm([...along(s, 1).p].map((v, i) => (i === 1 ? 0 : v - s.path[0][i])))
  const rows = []
  for (let k = 0; k <= segs; k++) {
    const t = from + ((to - from) * k) / segs
    const { p, side, half } = along(s, t)
    const u = k / segs
    const w = taper ? taper(u) : Math.max(half * width, min)
    const n = soft(out, lean)
    if (k === segs && tip) rows.push([plant.vertex(slot, p, n, shade(1), [0.5, 1])])
    else
      rows.push([-1, 1].map((q) => plant.vertex(slot, add(p, mul(side, q * w)), add(n, mul(side, q * 0.15)), shade(u), [q < 0 ? 0 : 1, u])))
  }
  for (let k = 0; k < segs; k++) {
    const [a, b] = [rows[k], rows[k + 1]]
    plant.tri(slot, a[0], a[1], b[0])
    if (b.length > 1) plant.tri(slot, a[1], b[1], b[0])
  }
}

// `n` of a list, spread evenly over it by the seed.
function spreadPick(list, n, rnd) {
  const out = []
  const k = Math.min(n, list.length)
  for (let i = 0; i < k; i++) out.push(list[Math.min(list.length - 1, Math.floor(((i + 0.15 + 0.7 * rnd()) / k) * list.length))])
  return out
}

const growHerb = (preset, seed, more = {}) => {
  const g = grow({ species: preset, seed, detail: 'closeup', ...more })
  const s = sheets(g.foliage)
  const top = Math.max(...s.map((x) => Math.max(...x.points.map((p) => p[1]))))
  g.wood.dispose()
  g.foliage.dispose()
  return { sheets: s, top }
}
const isBlade = (s, top) => !s.closed && s.panel === 0 && s.cols === 2 && lengthOf(s) > 0.16 * top
const isGround = (s, top) => Math.min(s.path[0][1], s.path[s.path.length - 1][1]) < 0.12 * top

function blades(plant, all, top, o, rnd) {
  const list = all.filter((s) => isBlade(s, top) && isGround(s, top))
  if (!list.length) throw Error('no blades')
  const long = Math.max(...list.map(lengthOf))
  for (const s of spreadPick(list, o.count, rnd)) {
    const j = 0.86 + 0.28 * rnd()
    // Short ones of a tuft drawn a little longer: few blades must fill it.
    strip(plant, 'leaf', s, {
      segs: o.segs,
      taper: (u) => o.half * long * (0.55 + 0.45 * j) * (1 - u ** 2.2) * (0.75 + 0.5 * Math.sin(Math.PI * Math.min(1, u + 0.25))),
      shade: (u) => j * lerp(o.root ?? 0.62, 1.22, Math.sqrt(u)),
    })
  }
}

// The flowering stems of a grass: the generator draws each in pieces of five
// sides from the ground up, its leaves, then the thinner parts of its head.
function culms(all, top) {
  const out = []
  for (const s of all) {
    if (s.closed && s.cols === 5 && isGround(s, top)) out.push({ foot: s.path[0], stem: [s], head: [] })
    else if (out.length && s.closed) out[out.length - 1][s.cols === 5 ? 'stem' : 'head'].push(s)
  }
  return out
}

function grass(recipe, rnd) {
  const plant = new Plant()
  const { sheets: all, top } = growHerb(recipe.preset, recipe.seed, recipe.recipe)
  blades(plant, all, top, recipe.blades, rnd)
  return plant
}

function stalks(recipe, rnd) {
  const plant = new Plant()
  const { sheets: all, top } = growHerb(recipe.preset, recipe.seed, recipe.recipe)
  const list = culms(all, top).filter((c) => c.head.length > 3)
  if (!list.length) throw Error('no stems with heads')
  for (const { foot, stem, head } of spreadPick(list, recipe.culms.count, rnd)) {
    const j = 0.86 + 0.28 * rnd()
    // The stem and on to the top of its head.
    const pts = [...stem, ...head].flatMap((s) => s.points)
    // Where the head begins: its lowest part.
    const neck = head.map((s) => s.path[0]).reduce((a, p) => (p[1] < a[1] ? p : a))
    const dir = norm(sub(neck, foot))
    const tipAt = pts.reduce((a, p) => (dot(sub(p, neck), dir) > dot(sub(a, neck), dir) ? p : a), neck)
    const a = rnd() * Math.PI
    const side = [Math.cos(a), 0, Math.sin(a)]
    const whole = { path: [foot, neck, tipAt], side: [side, side, side], half: [0, 0, 0] }
    const w = recipe.culms.half * top
    strip(plant, 'leaf', whole, { segs: 2, taper: (u) => w * (1 - 0.45 * u), shade: (u) => j * lerp(0.75, 1.05, u) })
    // The head: some of its spikelets, wider than they are, for all.
    const grains = head.filter((s) => lengthOf(s) > 0.012 * top)
    for (const s of spreadPick(grains.length ? grains : head, recipe.culms.head, rnd)) {
      const p = s.path[0],
        q = s.path[s.path.length - 1]
      const d = sub(q, p)
      const l = Math.max(len(d), recipe.culms.grain * top)
      const e = add(p, mul(norm(add(norm(d), mul(dir, 0.6))), l))
      const across = norm(cross(sub(e, p), [rnd() - 0.5, 0.2, rnd() - 0.5]))
      const hw = l * recipe.culms.fat
      const mid = add(p, mul(sub(e, p), 0.35))
      const n = soft(sub(e, p), 0.4)
      const v = [
        plant.vertex('leaf', add(mid, mul(across, -hw)), n, j * 0.95, [0, 0]),
        plant.vertex('leaf', add(mid, mul(across, hw)), n, j * 0.95, [1, 0]),
        plant.vertex('leaf', e, n, j * 1.2, [0.5, 1]),
      ]
      plant.tri('leaf', ...v)
    }
  }
  if (recipe.blades) blades(plant, all, top, recipe.blades, rnd)
  return plant
}

function flower(recipe, rnd) {
  const plant = new Plant()
  // The grass it stands in, at the flower's height × `grass.height`.
  const f = growHerb(recipe.preset, recipe.seed, recipe.recipe)
  const gr = growHerb(recipe.grass.preset, recipe.seed)
  const k = (f.top * recipe.grass.height) / gr.top
  const scaled = gr.sheets.map((s) => ({ ...s, path: s.path.map((p) => mul(p, k)), half: s.half.map((h) => h * k), points: s.points.map((p) => mul(p, k)) }))
  blades(plant, scaled, gr.top * k, recipe.blades, rnd)
  // Its flowers: the rings of petals (panel 1) that lie together.
  const petals = f.sheets.filter((s) => s.panel === 1)
  const heads = []
  for (const s of petals) {
    const p = s.path[0]
    const h = heads.find((h) => len(sub(h.at, p)) < 0.09 * f.top)
    if (h) h.petals.push(s)
    else heads.push({ at: p, petals: [s] })
  }
  const list = heads.filter((h) => h.petals.length >= 5)
  if (!list.length) throw Error('no flowers')
  for (const h of spreadPick(list, recipe.heads.count, rnd)) {
    const c = mul(h.petals.reduce((a, s) => add(a, s.path[0]), [0, 0, 0]), 1 / h.petals.length)
    const tips = h.petals.map((s) => s.path[s.path.length - 1])
    const r = (tips.reduce((a, p) => a + len(sub(p, c)), 0) / tips.length) * recipe.heads.size
    // The flower's axis: across its petals, upwards.
    let ax = [0, 0, 0]
    for (let i = 0; i < tips.length; i++) {
      const n = cross(sub(tips[i], c), sub(tips[(i + 1) % tips.length], c))
      ax = add(ax, n[1] < 0 ? mul(n, -1) : n)
    }
    ax = norm(add(norm(ax), mul(UP, 0.35)))
    const u = norm(cross(ax, [0.3, 0.1, 1])),
      w = cross(ax, u)
    const ring = (a, rr, lift) => add(add(c, mul(ax, lift)), add(mul(u, Math.cos(a) * rr), mul(w, Math.sin(a) * rr)))
    // Its stem, from the ground.
    const foot = [c[0] * 0.25, 0, c[2] * 0.25]
    const bend = add(mul(add(foot, c), 0.5), [c[0] * -0.08, 0, c[2] * -0.08])
    const a0 = rnd() * Math.PI
    const side = [Math.cos(a0), 0, Math.sin(a0)]
    strip(plant, 'leaf', { path: [foot, bend, c], side: [side, side, side], half: [0, 0, 0] }, { segs: 1, tip: false, taper: () => recipe.heads.stem * f.top, shade: (t) => lerp(0.7, 1, t) })
    const n = recipe.heads.petals
    const white = recipe.heads.colour,
      eye = recipe.heads.eye
    const turn = rnd() * Math.PI * 2
    for (let i = 0; i < n; i++) {
      const a = turn + (i / n) * Math.PI * 2
      const half = (Math.PI / n) * 0.8
      const g = 0.92 + 0.14 * rnd()
      const col = white.map((v) => v * g)
      plant.tri(
        'petal',
        plant.vertex('petal', c, ax, col.map((v) => v * 0.8), [0.5, 0]),
        plant.vertex('petal', ring(a - half, r, r * 0.12), ax, col, [0, 1]),
        plant.vertex('petal', ring(a + half, r, r * 0.12), ax, col, [1, 1]),
      )
    }
    const e = [0, 1, 2, 3, 4].map((i) => plant.vertex('petal', ring(turn + (i / 5) * Math.PI * 2, r * 0.3, r * 0.16), ax, eye, [0.5, 0.5]))
    for (const [i, k] of [[1, 2], [2, 3], [3, 4]]) plant.tri('petal', e[0], e[i], e[k])
  }
  return plant
}

function fern(recipe, rnd) {
  const plant = new Plant()
  const { sheets: all, top } = growHerb(recipe.preset, recipe.seed, recipe.recipe)
  // The fronds: each begins with its long rachis from the ground.
  const fronds = []
  for (const s of all) {
    if (s.closed && s.path.length > 20 && isGround(s, top)) fronds.push({ rachis: s, pinnae: [] })
    else if (fronds.length) {
      const f = fronds[fronds.length - 1]
      if (s.closed) f.pinnae.push({ axis: s, leaves: [] })
      else if (f.pinnae.length) f.pinnae[f.pinnae.length - 1].leaves.push(s)
      else f.pinnae.push({ axis: s, leaves: [s] })
    }
  }
  const o = recipe.fronds
  const whole = fronds.filter((f) => f.pinnae.length >= 2 * o.pairs)
  if (whole.length < o.count) throw Error(`only ${whole.length} fronds`)
  // The longest ones, in the order they grew round the plant.
  const pick = whole
    .map((f, i) => ({ f, i, l: lengthOf(f.rachis) }))
    .sort((a, b) => b.l - a.l)
    .slice(0, o.count)
    .sort((a, b) => a.i - b.i)
  for (const { f } of pick) {
    const j = 0.86 + 0.28 * rnd()
    const r = f.rachis
    const total = lengthOf(r)
    // Where a pinna leaves the rachis (0 – 1), and on which side.
    const placed = f.pinnae.map((p) => {
      const root = p.axis.path[0]
      let best = 0,
        d = Infinity
      for (let i = 0; i <= 60; i++) {
        const e = len(sub(along(r, i / 60).p, root))
        if (e < d) [d, best] = [e, i / 60]
      }
      const tan = norm(sub(along(r, Math.min(1, best + 0.02)).p, along(r, Math.max(0, best - 0.02)).p))
      const flat = norm(cross(UP, tan))
      const tip = p.axis.path[p.axis.path.length - 1]
      return { t: best, tan, sign: dot(sub(tip, root), flat) < 0 ? -1 : 1, root, tip }
    })
    const t0 = Math.min(...placed.map((p) => p.t))
    const step = (1 - t0) / (o.pairs + 0.6)
    const out = norm([along(r, 1).p[0] - r.path[0][0], 0, along(r, 1).p[2] - r.path[0][2]])
    for (const sign of [-1, 1]) {
      const own = placed.filter((p) => p.sign === sign)
      for (let k = 0; k < o.pairs; k++) {
        const t = t0 + step * (k + 0.5 + sign * 0.12)
        const near = own.reduce((a, p) => (Math.abs(p.t - t) < Math.abs(a.t - t) ? p : a))
        const root = along(r, t).p
        const dir = mul(sub(near.tip, near.root), o.reach)
        const n = add(soft(out, 0.4), mul(norm([dir[0], 0, dir[2]]), 0.25))
        const hw = (step * total * o.fill) / 2
        const a = add(root, mul(near.tan, -hw)),
          b = add(root, mul(near.tan, hw))
        const g = j * (0.9 + 0.2 * rnd()) * lerp(0.82, 1.08, t)
        plant.tri(
          'leaf',
          plant.vertex('leaf', a, n, g * 0.8, [0, 0]),
          plant.vertex('leaf', b, n, g * 0.8, [1, 0]),
          plant.vertex('leaf', add(root, dir), n, g * 1.15, [0.5, 1]),
        )
      }
    }
    // The tip and the bare foot of the frond.
    const side = norm(cross(UP, out))
    const flat = { path: r.path, side: r.path.map(() => side), half: r.half }
    strip(plant, 'leaf', flat, { segs: 1, from: 1 - step * 1.25, to: 1, taper: () => step * total * 0.5, shade: () => j * 1.05 })
    strip(plant, 'leaf', flat, { segs: 1, from: 0, to: t0 + step, taper: () => o.stem * total, shade: () => j * 0.6 })
  }
  return plant
}

function shrub(recipe, rnd) {
  const plant = new Plant()
  const g = grow({ species: recipe.preset, seed: recipe.seed, ...(recipe.recipe ?? {}) })
  const pts = leafPoints(g.foliage, g.leaves)
  let top = 0,
    foot = 1e9
  for (const p of pts) top = Math.max(top, p[1])
  const all = tubes(g.wood, 0.0)
  g.wood.dispose()
  g.foliage.dispose()
  // The stems that carry the most, three-sided.
  if (recipe.stems) {
    const kept = keepTubes(all.map((t) => ({ ...t, sides: 3, rings: [t.rings[0], t.rings[t.rings.length - 1]], tris: 6 })), recipe.stems.triangles)
    const wood = woodMesh(kept.map((t) => ({ ...t, rings: t.rings.map((r) => ({ c: r.c, r: Math.max(r.r * recipe.stems.fat, 0.006 * top) })) })))
    const at = (a, i) => [a[i * 3], a[i * 3 + 1], a[i * 3 + 2]]
    const ids = []
    for (let i = 0; i < wood.P.length / 3; i++) {
      const p = at(wood.P, i)
      ids.push(plant.vertex('bark', p, at(wood.N, i), lerp(0.55, 0.9, clamp(p[1] / top, 0, 1)), [(i % 3) / 2, clamp(p[1] / top, 0, 1)]))
    }
    for (let i = 0; i < wood.I.length; i += 3) plant.tri('bark', ids[wood.I[i]], ids[wood.I[i + 1]], ids[wood.I[i + 2]])
  }
  // The core: lumps round the inner leaves.
  const c = recipe.core
  const mid = [0, top * 0.42, 0]
  if (c) {
    const groups = kmeans(pts.map((p) => add(mid, mul(sub(p, mid), c.size))), c.lumps, recipe.seed)
    for (const l of lumps(groups, { spread: 1.35, leaf: 0.02 * top, flat: 0.55 }, recipe.seed)) {
      const m = lumpMesh(l)
      const ids = m.v.map((p) => {
        const q = [p[0], Math.max(0, p[1]), p[2]]
        const n = norm(sub(p, l.c))
        return plant.vertex('leaf_core', q, add(n, mul(UP, 0.3)), clamp(lerp(0.45, 0.85, q[1] / top), 0.4, 1), [0.5, clamp(q[1] / top, 0, 1)])
      })
      for (const t of m.tris) plant.tri('leaf_core', ...t.map((i) => ids[i]))
    }
  }
  // The leaves: one for each group of the generator's.
  const o = recipe.leaves
  const radius = Math.max(...pts.map((p) => Math.hypot(p[0], p[2])))
  // A cushion (heather): one low dome instead of the lumps, as wide each way
  // as the plant grew, closed to the ground.
  const q = recipe.cushion
  const dome = (d) => [d[0] * radius * q.radius, d[1] * top * q.height, d[2] * radius * q.radius]
  if (q) {
    const reach = [...Array(q.sides)].map((_, i) => {
      const a = (i / q.sides) * Math.PI * 2
      const own = pts.filter((p) => Math.cos(Math.atan2(p[2], p[0]) - a) > Math.cos(Math.PI / q.sides))
      const far = own.reduce((m, p) => Math.max(m, Math.hypot(p[0], p[2])), 0)
      return lerp(0.85, 1.05, far / radius)
    })
    // Three uneven rings: a rough outline, no ball.
    const rings = [0, 0.45, 1].map((h, k) =>
      reach.map((far, i) => {
        const a = ((i + k * 0.5) / q.sides) * Math.PI * 2
        const up = h * 1.05
        const rough = 1 + (rnd() - 0.5) * q.rough
        // (Drawn in at the ground: the lowest twigs hang over it.)
        const out = Math.cos(up) * far * rough * (h ? 1 : 0.8)
        const d = [Math.cos(a) * out, Math.sin(up) * rough, Math.sin(a) * out]
        const n = add([Math.cos(a) * 0.7, 0, Math.sin(a) * 0.7], mul(UP, 0.8 + h * 0.6))
        return { p: dome(d), n, g: (q.shade ?? 1) * lerp(0.5, 0.95, Math.sin(up)), v: clamp(d[1], 0, 1) }
      }),
    )
    const cap = { p: dome(UP), n: UP, g: 0.95 * (q.shade ?? 1), v: 1 }
    // Every face with a shade of its own: mottled like foliage, not smooth.
    const face = (...c) => {
      const g = 0.72 + 0.56 * rnd()
      plant.tri('leaf_core', ...c.map((c) => plant.vertex('leaf_core', c.p, c.n, c.g * g * (0.85 + 0.3 * rnd()), [0.5, c.v])))
    }
    for (let i = 0; i < q.sides; i++) {
      const j = (i + 1) % q.sides
      for (const [a, b] of [rings.slice(0, 2), rings.slice(1, 3)]) {
        face(a[i], a[j], b[i])
        face(a[j], b[j], b[i])
      }
      face(rings[2][i], rings[2][j], cap)
    }
  }
  const groups = kmeans(pts, o.count, recipe.seed + 1)
  // Over a cushion they lie evenly: each at its group's bearing, their
  // heights in the groups' order.
  const ways = new Map()
  if (q) {
    const at = groups.map((g) => [g, mul(g.reduce((a, p) => add(a, p), [0, 0, 0]), 1 / g.length)])
    at.sort((a, b) => a[1][1] - b[1][1])
    at.forEach(([g, m], i) => {
      const h = 0.04 + (0.94 * (i + 0.5)) / at.length
      const out = Math.sqrt(1 - h * h) / Math.max(1e-6, Math.hypot(m[0], m[2]))
      ways.set(g, [m[0] * out, h, m[2] * out])
    })
  }
  for (const group of groups) {
    const way = ways.get(group)
    let m = mul(group.reduce((a, p) => add(a, p), [0, 0, 0]), 1 / group.length)
    // On the outside of its group: the crown's skin is what one sees.
    const far = group.reduce((a, p) => (len(sub(p, mid)) > len(sub(a, mid)) ? p : a), group[0])
    m = add(mul(m, 0.45), mul(far, 0.55))
    // Drawn in a little, so that the big leaves hang together.
    m = add(mid, mul(sub(m, mid), o.pull ?? 1))
    if (q) m = mul(dome(way), 1.05 + 0.25 * rnd())
    const outward = norm([m[0], (m[1] - mid[1]) * 0.7, m[2]])
    const j = 0.82 + 0.36 * rnd()
    const high = clamp(m[1] / top, 0, 1),
      wide = clamp(Math.hypot(m[0], m[2]) / radius, 0, 1)
    const g = j * (0.72 + 0.34 * high + 0.12 * wide)
    const jitter = [rnd() - 0.5, rnd() - 0.5, rnd() - 0.5]
    if (o.kind === 'twig') {
      // A thin upright twig rooted in the cushion: one triangle. Some carry the flowers (`petal`: the
      // app gives them their colour while the plant blooms).
      const slot = way[1] > 0.3 && rnd() < o.flowers ? 'petal' : 'leaf'
      const base = mul(dome(way), 0.88)
      const axis = norm(add(add(mul(way, 0.55), mul(UP, o.rise)), mul(jitter, 0.7)))
      const turn = rnd() * 6.283
      const across = mul(norm(cross(axis, [Math.cos(turn), 0.1, Math.sin(turn)])), o.width * top)
      const side = add(mul([way[0], 0, way[2]], 0.7), mul(UP, 0.8))
      const t = plant.vertex(slot, add(base, mul(axis, o.length * top * j)), add(mul(UP, 0.8), outward), g * 1.25, [0.5, 1])
      plant.tri(slot, plant.vertex(slot, sub(base, across), side, g * 0.75, [0, 0]), plant.vertex(slot, add(base, across), side, g * 0.75, [1, 0]), t)
    } else {
      // A leaf folded along its middle.
      const axis = norm(add(add(outward, mul(UP, o.rise)), mul(jitter, 0.9)))
      const l = o.length * top * (0.75 + 0.5 * rnd()),
        w = l * o.width
      let across = norm(cross(axis, add(outward, mul(UP, 0.8))))
      if (!Number.isFinite(across[0])) across = [1, 0, 0]
      let face = norm(cross(across, axis))
      if (dot(face, add(outward, UP)) < 0) face = mul(face, -1)
      const base = sub(m, mul(axis, l * 0.5))
      const n = add(add(mul(outward, 0.75), mul(UP, 0.45)), mul(face, 0.25))
      const wide = add(add(base, mul(axis, l * 0.45)), mul(face, w * 0.35))
      const floor = (p) => [p[0], Math.max(0, p[1]), p[2]]
      const r = plant.vertex('leaf', floor(base), n, g * 0.78, [0.5, 0]),
        a = plant.vertex('leaf', floor(add(wide, mul(across, -w))), add(n, mul(across, -0.3)), g, [0, 0.45]),
        b = plant.vertex('leaf', floor(add(wide, mul(across, w))), add(n, mul(across, 0.3)), g, [1, 0.45]),
        t = plant.vertex('leaf', floor(add(base, mul(axis, l))), n, g * 1.18, [0.5, 1])
      plant.tri('leaf', r, a, t)
      plant.tri('leaf', r, t, b)
    }
  }
  return plant
}

// ------------------------------------------------------------------ the file

const KINDS = { grass, stalks, flower, fern, shrub }
// The slots' colours in the file (summer; the app tints `leaf`).
const SLOTS = {
  leaf: { roughness: 0.9 },
  leaf_core: { roughness: 0.95 },
  bark: { color: [0.115, 0.075, 0.045, 1], roughness: 0.9 },
  petal: { color: [1, 1, 1, 1], roughness: 0.8 },
}

function build(recipe) {
  if (recipe.generator?.version !== GENERATOR.version)
    throw Error(`${recipe.id}: made with threejs-tree-gen ${recipe.generator?.version}, installed ${GENERATOR.version}`)
  const rnd = mulberry32(recipe.seed ^ 0x3c6ef372)
  const plant = KINDS[recipe.kind](recipe, rnd)
  // Its size: `fit.height` and `fit.radius` for a bit of size 1, made for
  // one of `size_m`. The radius is that of 9 of 10 corners.
  let top = 0
  const rs = []
  for (const s of Object.values(plant.slots))
    for (const p of s.P) {
      top = Math.max(top, p[1])
      rs.push(Math.hypot(p[0], p[2]))
    }
  rs.sort((a, b) => a - b)
  const r90 = rs[Math.floor(rs.length * 0.9)]
  const sy = (recipe.fit.height / top) * recipe.size_m,
    sxz = (recipe.fit.radius / r90) * recipe.size_m
  // The leaves' mean shade over their area is 1.
  const area = (s) => {
    let sum = 0,
      shade = 0
    for (let i = 0; i < s.I.length; i += 3) {
      const [a, b, c] = [0, 1, 2].map((k) => s.I[i + k])
      const S = (p) => [p[0] * sxz, p[1] * sy, p[2] * sxz]
      const t = len(cross(sub(S(s.P[b]), S(s.P[a])), sub(S(s.P[c]), S(s.P[a])))) / 2
      sum += t
      shade += (t * (s.C[a][0] + s.C[b][0] + s.C[c][0])) / 3
    }
    return [sum, shade / sum]
  }
  const [leafArea, mean] = area(plant.slots.leaf)
  const prims = [],
    mats = []
  let vertices = 0
  for (const name of Object.keys(SLOTS)) {
    const s = plant.slots[name]
    if (!s) continue
    // (Heather's flowers are twigs of another colour.)
    const leafy = name === 'leaf' || name === 'leaf_core' || (name === 'petal' && !!recipe.petal)
    const k = leafy ? (recipe.shade ?? 1) / (name === 'leaf_core' ? 1 : mean) / SHADE_SCALE : 1 / SHADE_SCALE
    const out = { P: [], N: [], C: [], U: [], V: [], I: s.I }
    s.P.forEach((p, i) => {
      const y = Math.max(0, p[1]) * sy
      out.P.push(p[0] * sxz, y, p[2] * sxz)
      const n = norm([s.N[i][0] / sxz, s.N[i][1] / sy, s.N[i][2] / sxz])
      out.N.push(...(leafy ? s.N[i] : n))
      out.C.push(...s.C[i].map((v) => clamp(v * k, 0, 1)), 1)
      out.U.push(y, 0)
      out.V.push(...s.V[i])
    })
    // The scale across and up can turn a steep leaf over: wound again so
    // that every front is where its normals point.
    out.I = []
    const at = (a, i) => [a[i * 3], a[i * 3 + 1], a[i * 3 + 2]]
    for (let i = 0; i < s.I.length; i += 3) {
      const [a, b, c] = [s.I[i], s.I[i + 1], s.I[i + 2]]
      const n = cross(sub(at(out.P, b), at(out.P, a)), sub(at(out.P, c), at(out.P, a)))
      const want = add(add(at(out.N, a), at(out.N, b)), at(out.N, c))
      out.I.push(...(dot(n, want) < 0 ? [a, c, b] : [a, b, c]))
    }
    vertices += s.P.length
    prims.push(out)
    mats.push({ name, color: (name === 'petal' && recipe.petal) || (SLOTS[name].color ?? recipe.colour), roughness: SLOTS[name].roughness })
  }
  const extras = {
    ocw: {
      schema: 1,
      kind: 'plant',
      id: recipe.id,
      species: recipe.species,
      variant: recipe.variant,
      height_m: +(recipe.fit.height * recipe.size_m).toFixed(3),
      level: 'ground',
      size_m: recipe.size_m,
      shade_scale: SHADE_SCALE,
      generator: `threejs-tree-gen ${GENERATOR.version}`,
      preset: recipe.preset,
      seed: recipe.seed,
    },
  }
  const glb = writeGlb({ extras, mats, prims })
  return { glb, stats: { id: recipe.id, preset: recipe.preset, seed: recipe.seed, triangles: plant.triangles(), vertices, bytes: glb.length, leaf_area_per_size2: +(leafArea / recipe.size_m ** 2).toFixed(3) } }
}

function main() {
  const args = process.argv.slice(2)
  let out = resolve(here, '../../artwork/3dmodels/flora/ground')
  let report = null
  const recipes = []
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--out') out = resolve(args[++i])
    else if (args[i] === '--report') report = resolve(args[++i])
    else recipes.push(resolve(args[i]))
  }
  if (!recipes.length) {
    console.error('usage: node ground.mjs RECIPE.json… [--out DIR] [--report FILE]')
    process.exit(2)
  }
  mkdirSync(out, { recursive: true })
  const rows = []
  // A recipe file holds one plant and the seeds of its variants.
  for (const r of recipes) {
    const plant = JSON.parse(readFileSync(r, 'utf8'))
    for (const [variant, seed] of Object.entries(plant.seeds)) {
      const { glb, stats } = build({ ...plant, id: `${plant.id}-${variant}`, variant, seed })
      const file = join(out, basename(stats.id) + '.glb')
      writeFileSync(file, glb)
      rows.push(stats)
      console.log(`${file}: ${stats.triangles} triangles, ${stats.vertices} vertices, ${stats.bytes} B, leaf area ${stats.leaf_area_per_size2} × size²`)
    }
  }
  if (report) writeFileSync(report, JSON.stringify(rows, null, 1) + '\n')
}

main()
