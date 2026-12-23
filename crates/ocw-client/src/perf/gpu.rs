//! The GPU's time per pass in the frame-time recorder (spec 11.4.2 *GPU
//! pass times*), filled by `ocw_ui::perf` from timestamp queries: only in a
//! run that asked for it, on a GPU, driver and browser that have them. The
//! times of a frame come back a few frames late and are kept by the frame's
//! own number.
//!
//! What was not measured is never a time of 0: a summary says *not asked*,
//! *not available* (with the reason) or *no times arrived*, and passes the
//! platform cannot time are listed by name.

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use super::{CounterStat, percentile};

/// The groups a frame's passes are summed in, in `frames.json`'s order.
pub const GPU_GROUPS: [&str; 9] = [
    "shadow",
    "prepass",
    "opaque",
    "transparent",
    "sky",
    "post",
    "ui",
    "compute",
    "other",
];

/// Single passes kept by name (more are counted in their group only).
const NAMES_KEPT: usize = 96;

/// The group of a pass by its path (`main_opaque_pass_3d`,
/// `per_view_shadow_pass/shadow_directional_light_0_cascade_1`).
pub fn gpu_group(path: &str) -> usize {
    let name = path.rsplit('/').next().unwrap_or(path);
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    let group = if has(&[
        "preprocessing",
        "unpacking",
        "allocation",
        "clustering",
        "sparse",
    ]) {
        "compute"
    } else if path.contains("shadow") {
        "shadow"
    } else if has(&["prepass", "deferred"]) {
        "prepass"
    } else if has(&["opaque"]) {
        "opaque"
    } else if has(&["transparent", "transmissive", "oit"]) {
        "transparent"
    } else if has(&["atmosphere", "sky", "lightprobe"]) {
        "sky"
    } else if name == "ui" {
        "ui"
    } else if has(&[
        "tonemapping",
        "upscaling",
        "bloom",
        "aa",
        "msaa",
        "postprocessing",
        "ssao",
        "sharpening",
        "exposure",
        "blur",
        "depth_of_field",
    ]) {
        "post"
    } else if has(&["mip generation"]) {
        "compute"
    } else {
        "other"
    };
    GPU_GROUPS.iter().position(|g| *g == group).unwrap_or(8)
}

/// The passes without others inside them, each path once with its times
/// summed (two cameras draw the same pass twice). A span around others and
/// Bevy's bracket around the views without a camera would count twice.
pub fn leaf_passes(passes: &[(String, f32)]) -> BTreeMap<&str, f32> {
    let mut out: BTreeMap<&str, f32> = BTreeMap::new();
    for (path, ms) in passes {
        let around = passes.iter().any(|(o, _)| {
            o.strip_prefix(path.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
        });
        if !around && path != "auxiliary_views" {
            *out.entry(path).or_default() += ms;
        }
    }
    out
}

/// The GPU's times of one recorded frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GpuTimes {
    /// The recorder's frame index ([`super::Frame::index`]).
    pub frame: u64,
    /// By [`GPU_GROUPS`] (ms; `None`: no pass of the group was timed).
    pub groups: [Option<f32>; GPU_GROUPS.len()],
    /// From the first pass's begin to the last one's end (ms).
    pub total: f32,
}

/// Whether GPU times are taken.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum GpuState {
    /// Nobody asked (a normal ride): no queries, no cost.
    #[default]
    NotAsked,
    /// Asked, but this GPU, driver or browser cannot (why).
    NotAvailable(String),
    On,
}

/// One name's times over the recording.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct NameSum {
    ms: f64,
    max: f32,
    frames: u64,
}

/// The recorder's GPU part.
#[derive(Debug, Clone, Default)]
pub struct GpuRecord {
    pub state: GpuState,
    frames: VecDeque<GpuTimes>,
    names: BTreeMap<String, NameSum>,
    untimed: BTreeMap<String, u64>,
}

impl GpuRecord {
    pub fn clear(&mut self) {
        self.frames.clear();
        self.names.clear();
        self.untimed.clear();
    }

    pub fn frames(&self) -> impl ExactSizeIterator<Item = &GpuTimes> {
        self.frames.iter()
    }

    /// A frame's times came back. `count_names`: after the warm-up.
    pub(super) fn push(
        &mut self,
        frame: u64,
        passes: &[(String, f32)],
        untimed: &[String],
        total: f32,
        cap: usize,
        count_names: bool,
    ) {
        for u in untimed {
            if let Some(n) = self.untimed.get_mut(u) {
                *n += 1;
            } else if self.untimed.len() < NAMES_KEPT {
                self.untimed.insert(u.clone(), 1);
            }
        }
        let leaves = leaf_passes(passes);
        if leaves.is_empty() {
            return;
        }
        let mut groups = [None; GPU_GROUPS.len()];
        for (path, ms) in &leaves {
            *groups[gpu_group(path)].get_or_insert(0.0) += ms;
            if !count_names {
                continue;
            }
            let name = path.rsplit('/').next().unwrap_or(path);
            if !self.names.contains_key(name) {
                if self.names.len() == NAMES_KEPT {
                    continue;
                }
                self.names.insert(name.to_string(), NameSum::default());
            }
            if let Some(n) = self.names.get_mut(name) {
                n.ms += f64::from(*ms);
                n.max = n.max.max(*ms);
                n.frames += 1;
            }
        }
        if self.frames.len() >= cap {
            self.frames.pop_front();
        }
        self.frames.push_back(GpuTimes {
            frame,
            groups,
            total,
        });
    }

    /// The summary over the frames from index `from` on (after the
    /// warm-up).
    pub fn summary(&self, from: u64) -> GpuSummary {
        let mut s = GpuSummary {
            status: match self.state {
                GpuState::NotAsked => "not asked",
                GpuState::NotAvailable(_) => "not available",
                GpuState::On => "measured",
            }
            .into(),
            ..GpuSummary::default()
        };
        if let GpuState::NotAvailable(why) = &self.state {
            s.why = why.clone();
        }
        if self.state != GpuState::On {
            return s;
        }
        let counted: Vec<&GpuTimes> = self.frames.iter().filter(|f| f.frame >= from).collect();
        if counted.is_empty() {
            s.status = "no times arrived".into();
            return s;
        }
        let stat = |v: Vec<f64>| {
            let mut v = v;
            v.sort_by(f64::total_cmp);
            v.last().copied().map(|max| CounterStat {
                p50: percentile(&v, 0.5),
                p95: percentile(&v, 0.95),
                max,
                frames: v.len() as u64,
            })
        };
        s.frames = counted.len() as u64;
        s.total = stat(counted.iter().map(|f| f64::from(f.total)).collect());
        for (i, name) in GPU_GROUPS.iter().enumerate() {
            let v = counted.iter().filter_map(|f| f.groups[i]).map(f64::from);
            if let Some(st) = stat(v.collect()) {
                s.groups.insert((*name).to_string(), st);
            }
        }
        for (name, n) in &self.names {
            s.passes.insert(
                name.clone(),
                PassMean {
                    mean: n.ms / n.frames.max(1) as f64,
                    max: f64::from(n.max),
                    frames: n.frames,
                },
            );
        }
        // A pass without a time in any frame (one that had one is not
        // missing from the numbers).
        s.untimed = self
            .untimed
            .keys()
            .map(|p| p.rsplit('/').next().unwrap_or(p).to_string())
            .filter(|n| !self.names.contains_key(n))
            .collect();
        s
    }
}

/// One pass over the frames it was timed in (ms).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct PassMean {
    pub mean: f64,
    pub max: f64,
    pub frames: u64,
}

/// The GPU's times in `perf.json` (`summary.gpu_times`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GpuSummary {
    /// `measured`, `not asked`, `not available` or `no times arrived`.
    pub status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// The frames whose times came back (after the warm-up).
    #[serde(default)]
    pub frames: u64,
    /// First pass's begin to the last one's end (ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<CounterStat>,
    /// By [`GPU_GROUPS`]; a group without a timed pass is left out.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub groups: BTreeMap<String, CounterStat>,
    /// Every single pass (each shadow cascade).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub passes: BTreeMap<String, PassMean>,
    /// Passes that ran but could not be timed here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub untimed: Vec<String>,
}

impl GpuSummary {
    /// "GPU 7.9 ms (p95 8.8): shadow 1.20, opaque 4.10 …", or why there is
    /// none.
    pub fn line(&self) -> String {
        let Some(total) = self.total else {
            let why = if self.why.is_empty() {
                String::new()
            } else {
                format!(" ({})", self.why)
            };
            return format!("GPU pass times: {}{why}", self.status);
        };
        let groups: Vec<String> = GPU_GROUPS
            .iter()
            .filter_map(|g| Some(format!("{g} {:.2}", self.groups.get(*g)?.p50)))
            .collect();
        let untimed = if self.untimed.is_empty() {
            String::new()
        } else {
            format!("; not timed here: {}", self.untimed.join(", "))
        };
        format!(
            "GPU {:.2} ms (p95 {:.2}): {}{untimed}",
            total.p50,
            total.p95,
            groups.join(", ")
        )
    }
}

/// `frames.json`'s `gpu`: a row per frame whose times came back, `null`
/// for a group not timed in it.
pub(super) fn gpu_json(g: &GpuRecord) -> serde_json::Value {
    let mut columns = vec!["frame"];
    columns.extend(GPU_GROUPS);
    columns.push("total");
    let ms = |v: f32| (f64::from(v) * 1000.0).round() / 1000.0;
    let rows: Vec<serde_json::Value> = g
        .frames
        .iter()
        .map(|f| {
            let mut row = vec![serde_json::json!(f.frame)];
            row.extend(f.groups.iter().map(|v| serde_json::json!(v.map(ms))));
            row.push(serde_json::json!(ms(f.total)));
            row.into()
        })
        .collect();
    serde_json::json!({ "status": g.summary(0).status, "columns": columns, "frames": rows })
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;

    fn passes(p: &[(&str, f32)]) -> Vec<(String, f32)> {
        p.iter().map(|(n, ms)| (n.to_string(), *ms)).collect()
    }

    #[test]
    fn passes_are_grouped_by_bevys_names() {
        for (path, group) in [
            (
                "per_view_shadow_pass/shadow_directional_light_0_cascade_1",
                "shadow",
            ),
            ("prepass", "prepass"),
            ("main_opaque_pass_3d", "opaque"),
            ("main_transparent_pass_3d", "transparent"),
            ("atmosphere_luts", "sky"),
            ("render_sky", "sky"),
            ("tonemapping", "post"),
            ("upscaling", "post"),
            ("ui", "ui"),
            ("early_mesh_preprocessing", "compute"),
            ("mip generation pass 1", "compute"),
            ("a_new_pass", "other"),
        ] {
            assert_eq!(GPU_GROUPS[gpu_group(path)], group, "{path}");
        }
    }

    #[test]
    fn a_span_around_others_is_not_counted_twice_and_two_cameras_add_up() {
        let p = passes(&[
            ("shadows", 3.0),
            ("shadows/cascade_0", 2.0),
            ("shadows/cascade_1", 0.9),
            ("auxiliary_views", 0.1),
            ("ui", 0.2),
            ("ui", 0.3),
        ]);
        let l = leaf_passes(&p);
        assert_eq!(
            l.keys().copied().collect::<Vec<_>>(),
            ["shadows/cascade_0", "shadows/cascade_1", "ui"]
        );
        assert!((l["ui"] - 0.5).abs() < 1e-6);
    }

    fn recorder(state: GpuState) -> Recorder {
        let mut rec = Recorder::new(100, 100);
        rec.gpu.state = state;
        for _ in 0..60 {
            rec.frame(FrameSample {
                dt_ms: 500.0,
                ..FrameSample::default()
            });
        }
        rec
    }

    /// The times come late and go to the frame they are of; the warm-up is
    /// left out; a group is only there where one of its passes was timed.
    #[test]
    fn late_times_are_kept_by_their_frame() {
        let opts = SummaryOptions::for_app(PerfApp::Desktop, false);
        let mut rec = recorder(GpuState::On);
        let slow = passes(&[("main_opaque_pass_3d", 90.0)]);
        rec.gpu_times(10, &slow, &[], 95.0);
        for i in 40..60 {
            let p = passes(&[
                ("main_opaque_pass_3d", 4.0),
                ("s/shadow_directional_light_0_cascade_0", 1.0),
                ("s/shadow_directional_light_0_cascade_1", 0.5),
            ]);
            rec.gpu_times(i, &p, &["atmosphere_luts".to_string()], 6.0);
        }
        // A frame no longer kept (or of an earlier recording) is dropped.
        rec.gpu_times(1000, &slow, &[], 95.0);
        let g = rec.summary(&opts).gpu_times.unwrap();
        assert_eq!((g.status.as_str(), g.frames), ("measured", 20));
        assert_eq!(g.groups["shadow"].p50, 1.5);
        assert_eq!(g.groups["opaque"].max, 4.0, "the warm-up is left out");
        assert_eq!(g.total.unwrap().p50, 6.0);
        assert!(!g.groups.contains_key("sky"), "not timed is not 0");
        assert_eq!(g.untimed, ["atmosphere_luts"]);
        assert_eq!(g.passes["shadow_directional_light_0_cascade_1"].frames, 20);
        assert!(g.line().contains("not timed here: atmosphere_luts"));
        let j = frames_json(&rec);
        let row = j["gpu"]["frames"][1].as_array().unwrap();
        assert_eq!(row.len(), j["gpu"]["columns"].as_array().unwrap().len());
        assert_eq!(row[0], 40);
        assert!(row[5].is_null(), "sky: {row:?}");
    }

    #[test]
    fn the_uploads_are_summed_after_the_warm_up() {
        let opts = SummaryOptions::for_app(PerfApp::Desktop, false);
        let at = |name: &str| LOAD_COLUMNS.iter().position(|c| *c == name).unwrap();
        let mut rec = Recorder::new(100, 100);
        for i in 0..60 {
            let mut load = LoadSample::default();
            load.0[at("mesh_mb")] = if i % 10 == 0 { 4.0 } else { 0.0 };
            load.0[at("image_mb")] = 0.1;
            load.0[at("entities")] = if i < 50 { 1000.0 } else { 1300.0 };
            rec.frame(FrameSample {
                dt_ms: 1000.0,
                load,
                ..FrameSample::default()
            });
        }
        let u = rec.summary(&opts).uploads.unwrap();
        // The frames 20 – 59.
        assert_eq!((u.frames, u.max_new_entities), (4, 300));
        assert!((u.mesh_mb - 16.0).abs() < 1e-4 && (u.texture_mb - 4.0).abs() < 1e-4);
        assert!((u.max_mb - 4.1).abs() < 1e-4);
        assert!(upload_summary(&[]).is_none());
    }

    #[test]
    fn without_times_the_summary_says_why_and_has_no_zero() {
        let opts = SummaryOptions::for_app(PerfApp::WebGl2, false);
        let of = |state| recorder(state).summary(&opts).gpu_times.unwrap();
        let g = of(GpuState::NotAvailable("no timestamp queries".into()));
        assert_eq!(
            g.line(),
            "GPU pass times: not available (no timestamp queries)"
        );
        let v = serde_json::to_value(&g).unwrap();
        assert!(v.get("total").is_none() && v.get("groups").is_none(), "{v}");
        assert_eq!(of(GpuState::NotAsked).line(), "GPU pass times: not asked");
        assert_eq!(of(GpuState::On).status, "no times arrived");
        // An older perf.json without them still reads.
        let mut old = serde_json::to_value(Summary::default()).unwrap();
        old.as_object_mut().unwrap().remove("gpu_times");
        let s: Summary = serde_json::from_value(old).unwrap();
        assert!(s.gpu_times.is_none());
    }
}
