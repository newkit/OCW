"""Read the native JSONL streams incrementally and generate a local, offline viewer."""

from collections import Counter, defaultdict
import heapq
import json
import math
import os
from pathlib import Path
import re
import shutil
import tempfile

IMAGE = re.compile(r"frames/[0-9]+-[0-9]+\.jpg")
ROLES = ("desktop", "server")


def pack(data):
    """Single-line JSON, safe inside the report's inline data element."""
    return json.dumps(data, allow_nan=False, separators=(",", ":")).replace("<", "\\u003c")


def page(data):
    template = Path(__file__).with_name("ocw_report.html").read_text(encoding="utf-8")
    return template.replace("<!--OCW_DATA-->", data)


def atomic(path, text):
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent, delete=False) as f:
        try:
            f.write(text)
            f.close()
            os.replace(f.name, path)
        finally:
            Path(f.name).unlink(missing_ok=True)


class Stats:
    """Streaming means, peaks and a 10 microsecond resolution histogram."""

    def __init__(self):
        self.hist = Counter()
        self.total = self.n = 0
        self.peak = self.when = None

    def add(self, t, value):
        self.hist[round(value, 2)] += 1
        self.n += 1
        self.total += value
        if self.peak is None or value > self.peak:
            self.peak, self.when = value, t

    def summary(self):
        data = {"n": self.n, "mean": round(self.total / self.n, 3),
                "max": round(self.peak, 3), "max_at_ms": self.when}
        seen = 0
        for x, count in sorted(self.hist.items()):
            seen += count
            for q in (50, 95, 99):
                if seen * 100 >= self.n * q:
                    data.setdefault(f"p{q}", x)
        return data


def load_manifest(folder):
    m = json.loads((folder / "manifest.json").read_bytes())
    if (not isinstance(m, dict) or m.get("schema") != 1
            or not isinstance(m.get("start_us"), int)
            or not isinstance(m.get("roles"), list) or not m["roles"]
            or any(role not in ROLES for role in m["roles"])):
        raise ValueError(f"Unknown OCW recording in {folder}")
    return m


def pacing(path, start=0, end=None):
    """Use frame intervals, never the dashboard's one-second maxima."""
    if not math.isfinite(start) or start < 0 or (
            end is not None and (not math.isfinite(end) or end <= start)):
        raise ValueError("Choose finite seconds with 0 <= start < end")
    stats = defaultdict(Stats)
    over25 = over33 = published = updates = matched = slow_matches = 0
    last_publication = None
    upload_mib = Counter()
    upload_frames = Counter()
    previous = None
    dropped = None

    def samples():
        nonlocal dropped
        if path.is_file():
            # --perf-log has varied in column order and in available counters.
            log = json.loads(path.read_bytes())
            keys = log["frame_columns"]
            dropped = log.get("dropped")
            # GPU queries arrive later. The index refers to the original
            # frame. Some adapters have no timestamp queries at all.
            gpu = log.get("gpu") or {}
            queries = {}
            for row in gpu.get("frames", []):
                q = dict(zip(gpu["columns"], row, strict=True))
                queries[q["frame"]] = q
            for row in log["frames"]:
                d = dict(zip(keys, row, strict=True))
                if q := queries.get(d.get("index")):
                    d["gpu_span_ms"] = q.get("total")
                    d["gpu_shadow_ms"] = q.get("shadow")
                    d["gpu_opaque_ms"] = q.get("opaque")
                yield d["t_s"], "frame", d
        else:
            origin = load_manifest(path)["start_us"]
            with (path / "desktop/events.jsonl").open(encoding="utf-8") as events:
                for line in events:
                    event = json.loads(line)
                    if event["kind"] == "end":
                        dropped = event["data"].get("dropped")
                    if event["kind"] in ("world_update", "frame"):
                        yield (event["at_us"] - origin) / 1e6, event["kind"], event["data"]

    try:
        for t, kind, d in samples():
            if t < start or (end is not None and t >= end):
                continue
            at = round(t * 1000)
            if kind == "world_update":
                updates += 1
                if d["published"]:
                    published += 1
                    stats["publish_ms"].add(at, d["publish_us"] / 1000)
                    if phases := d.get("publication"):
                        for key in ("build", "queue", "worker", "ground", "details", "swap"):
                            if key + "_us" in phases:
                                stats["publish_" + key + "_ms"].add(at, phases[key + "_us"] / 1000)
                    if previous is not None:
                        stats["publish_interval_ms"].add(at, (t - previous) * 1000)
                    previous = t
                    last_publication = d.get("frame")
                continue
            dt = d["dt_ms"]
            if dt is None or dt <= 0:
                continue
            if not math.isfinite(dt):
                raise ValueError("Non-finite frame interval")
            over25 += dt > 25
            over33 += dt > 1000 / 30
            for key in ("dt_ms", "main_ms", "prepare_ms", "passes_ms", "gpu_ms", "gpu_span_ms", "gpu_shadow_ms",
                        "gpu_opaque_ms", "light_step_ms", "light_show_ms", "light_probes", "light_blended",
                        "light_directions", "light_changed", "image_mb", "gpu_mb", "gpu_alloc_mib"):
                if d.get(key) is not None and math.isfinite(d[key]):
                    stats[key].add(at, d[key])
            for name in ("light", "image"):
                mib = d.get(name + "_mb")
                if (size := d.get(name + "_bytes")) is not None:
                    mib = size / 2**20
                if mib is not None:
                    upload_mib[name] += mib
                    upload_frames[name] += 1
            # A world update runs before Last. Never attribute work to
            # the nearest frame by timestamp if an event was dropped.
            if last_publication is not None and d.get("frame") == last_publication:
                matched += 1
                slow_matches += dt > 25
                if d.get("main_ms") is not None:
                    stats["published_main_ms"].add(at, d["main_ms"])
            last_publication = None
    except (KeyError, TypeError, AttributeError) as error:
        raise ValueError(f"Malformed frame data in {path}") from error
    intervals = stats["dt_ms"]
    if not intervals.n:
        raise ValueError(f"No timed desktop frames in the selected window of {path}")
    return {
        "source": str(path), "start_s": start, "end_s": end, "dropped_in_recording": dropped,
        "frames": intervals.n, "mean_fps": round(1000 * intervals.n / intervals.total, 2),
        "over_25_ms": over25, "over_30fps_budget": over33,
        "world_updates": updates or None, "publications": published if updates else None,
        "matched_publications": matched, "over_25_ms_with_publication": slow_matches if matched else None,
        **{name + "_mib_per_s": (round(upload_mib[name] * 1000 / intervals.total, 3)
                                 if upload_frames[name] == intervals.n else None)
           for name in ("light", "image")},
        "metrics": {name: s.summary() for name, s in stats.items()},
    }


class Report:
    def __init__(self, folder, *, inspect_at_ms=math.inf):
        self.folder = folder
        self.manifest = load_manifest(folder)
        self.started = set()
        self.ends = {}
        self.readers = defaultdict(int)
        self.counts = defaultdict(Counter)
        self.stats = defaultdict(Stats)
        self.buckets = defaultdict(dict)
        self.images = []
        self.video_bytes = 0
        self.logs = []
        self.omitted = 0
        self.info = {}
        self.last = {}
        self.elapsed = 0
        self.invalid = 0
        self.partial = set()
        self.inspect_at_ms = inspect_at_ms
        self.samples = defaultdict(dict)

    def poll(self, *, live=False, logs=True):
        for role in self.manifest["roles"]:
            base = self.folder / role
            self.read(role, base / "events.jsonl", False, live)
            if role == "desktop" and self.manifest.get("gpu_counters"):
                self.read(role, self.folder / "desktop-gpu.jsonl", False, live)
            if not logs:
                continue
            self.read(role, base / "app.log", True, live)
            for log in self.folder.glob(f"{role}-[0-9]*.log"):
                self.read(role, log, True, live)

    def read(self, role, path, log, live):
        if not path.is_file() or path.is_symlink():
            return
        offset = self.manifest.get("offset_us", {}).get(role, 0) - self.manifest["start_us"]
        with path.open("rb") as f:
            f.seek(self.readers[path])
            # Do not let a fast simulation starve lease renewal. Drain all
            # remaining complete events after detaching or on offline replay.
            stop = f.tell() + (2 << 20) if live else None
            while (stop is None or f.tell() < stop) and (line := f.readline()):
                # The producer may be mid-write. Leave a truncated last event
                # for the next refresh and flag it in an interrupted recording.
                if not line.endswith(b"\n"):
                    self.partial.add(path)
                    break
                self.partial.discard(path)
                try:
                    if log:
                        # A blank source line still has its timestamp separator.
                        stamp, message = line.decode("utf-8", "replace").rstrip("\r\n").split(" ", 1)
                        self.log((int(stamp) + offset) // 1000, role, message)
                        self.counts[role]["logs"] += 1
                    else:
                        event = json.loads(line)
                        t = (int(event["at_us"]) + offset) // 1000
                        self.accept(role, t, event["kind"], event["data"])
                except (KeyError, ValueError, TypeError, AttributeError, OverflowError):
                    self.invalid += 1
                self.readers[path] = f.tell()

    def log(self, t, role, text):
        # Streams can be read in any order. Keep the latest lines by time,
        # including control changes, even when replaying an earlier cursor.
        self.elapsed = max(t, self.elapsed)
        if t > self.inspect_at_ms:
            return
        heapq.heappush(self.logs, [t, role, text])
        if len(self.logs) > 4000:
            heapq.heappop(self.logs)
            self.omitted += 1

    def accept(self, role, t, kind, d):
        if not isinstance(d, dict) or not isinstance(kind, str):
            raise ValueError("Malformed event")
        self.elapsed = max(t, self.elapsed)
        self.counts[role][kind] += 1
        if (t <= self.inspect_at_ms
                and kind in ("frame", "world_stream", "world_http", "world_update",
                             "tile_change", "input", "action", "devices", "device_link",
                             "network", "tick", "local_tick", "process", "gpu_process")):
            name = kind if kind != "action" else d["control"]
            last = self.samples[role].get(name)
            if last is None or t >= last[0]:
                self.samples[role][name] = (t, d)
        second = t // 1000
        bucket = self.buckets[second].setdefault(role, {})

        def peak(key, value):
            if isinstance(value, (float, int)) and math.isfinite(value):
                bucket[key] = max(bucket.get(key, value), value)
                self.stats[f"{role}.{key}"].add(t, value)

        if kind == "start":
            self.started.add(role)
            self.info[role] = d
        elif kind == "end":
            if not isinstance(d.get("reason"), str):
                raise ValueError("Malformed end event")
            self.ends[role] = d["reason"]
            peak("dropped", d.get("dropped"))
        elif kind == "process":
            peak("cpu_pct", d.get("cpu_pct"))
            peak("progress_age_ms", d.get("progress_age_ms"))
            for name in ("rss", "virtual", "read", "written"):
                if d.get(name + "_bytes") is not None:
                    peak(name + "_mib", d[name + "_bytes"] / 2**20)
            peak("dropped", d.get("dropped"))
        elif kind == "gpu_process":
            for name, value in d["busy_pct"].items():
                peak("gpu_busy_" + name, value)
            for name, value in d["resident_bytes"].items():
                peak("gpu_resident_" + name, value / 2**20)
        elif kind in ("renderer", "simulation"):
            self.info[kind] = d
        elif kind == "frame":
            peak("frame_ms", d.get("dt_ms"))
            for key in ("main_ms", "prepare_ms", "passes_ms", "alloc_ms",
                        "light_step_ms", "light_show_ms", "light_probes", "light_patches",
                        "light_blended", "light_directions", "light_changed",
                        "shadow_map_px", "shadow_distance_m", "shadow_cascades"):
                peak(key, d.get(key))
            for name in ("mesh", "image", "light"):
                size = d.get(name + "_bytes")
                if isinstance(size, (int, float)) and math.isfinite(size) and size >= 0:
                    peak(name + "_kib", size / 1024)
                    if name == "light":
                        bucket["light_upload_kib"] = bucket.get("light_upload_kib", 0) + size / 1024
            mode = d.get("shadow_filter")
            if mode in ("Auto", "Balanced", "Gaussian", "Hardware"):
                bucket["shadow_filter"] = mode
            peak("gpu_ms", d.get("gpu_ms"))
            peak("gpu_alloc_mib", d.get("gpu_alloc_mib"))
            peak("stream_ms", d.get("stream_ms"))
            peak("stream_jobs", d.get("stream_jobs"))
            if d.get("stream_over_budget") is not None:
                bucket["stream_over_budget"] = (bucket.get("stream_over_budget", 0)
                                                + int(d["stream_over_budget"]))
            for label, field in (("stage", "previous_stage_ms"), ("job", "stream_job_ms")):
                for name, value in (d.get(field) or {}).items():
                    peak(f"{label}_{name}_ms", value)
            peak("pipeline_compile_ms", d.get("pipeline_compile_ms"))
            peak("pipelines_pending", d.get("pipelines_pending"))
            peak("draw_calls", d.get("draw_calls"))
            bucket["frames"] = bucket.get("frames", 0) + 1
            if d.get("dt_ms") and d["dt_ms"] > 0:
                bucket["frame_total"] = bucket.get("frame_total", 0) + d["dt_ms"]
                bucket["timed"] = bucket.get("timed", 0) + 1
                bucket["fps"] = round(bucket["timed"] * 1000 / bucket["frame_total"], 1)
            for name, value in d.get("gpu_pass_ms", {}).items():
                peak(f"gpu_{name}_ms", value)
        elif kind == "world_http":
            # Attribute a completed read to its completion time. Parallel reads
            # can overlap, so the timeline shows latency peaks, never a sum.
            peak("http_ms", d["elapsed_us"] / 1000)
            if d.get("headers_us") is not None:
                peak("http_headers_ms", d["headers_us"] / 1000)
                peak("http_body_ms", (d["elapsed_us"] - d["headers_us"]) / 1000)
            bucket["http_reads"] = bucket.get("http_reads", 0) + 1
            bucket["http_ranges"] = bucket.get("http_ranges", 0) + int(d["range"])
            bucket["http_errors"] = bucket.get("http_errors", 0) + int(not d["ok"])
            bucket["http_kib"] = bucket.get("http_kib", 0) + (d.get("bytes") or 0) / 1024
        elif kind == "tile_change":
            peak("tile_change_ms", d["elapsed_us"] / 1000)
            for key, us in d["phase_us"].items():
                peak("tile_phase_" + key + "_ms", us / 1000)
            for key in ("active", "resident", "loaded", "dropped", "late", "failed"):
                peak("tile_change_" + key, d[key])
        elif kind == "world_update":
            peak("world_update_ms", d["elapsed_us"] / 1000)
            for key in ("receive", "plan", "publish"):
                peak("world_" + key + "_ms", d[key + "_us"] / 1000)
            if phases := d.get("publication"):
                for key in ("build", "queue", "worker", "ground", "details", "swap"):
                    if key + "_us" in phases:
                        peak("world_" + key + "_ms", phases[key + "_us"] / 1000)
                peak("world_view_tiles", phases["tiles"])
            bucket["world_published"] = bucket.get("world_published", 0) + int(d["published"])
            if "camera_focus" in d:
                bucket["world_camera_frames"] = bucket.get("world_camera_frames", 0) + int(d["camera_focus"])
            if (drawn := d.get("focus_tile_drawn")) is not None:
                bucket["world_focus_checks"] = bucket.get("world_focus_checks", 0) + 1
                bucket["world_focus_misses"] = bucket.get("world_focus_misses", 0) + int(not drawn)
        elif kind == "world_stream":
            for key in ("tiles_resident", "tiles_loaded", "tiles_pending", "tiles_evicted",
                        "tiles_failed", "tiles_ahead", "frames_missing_tile"):
                peak(key, d.get(key))
            peak("tile_mib", d["resident_bytes"] / 2**20)
            roads = d.get("roads")
            if roads:
                for key in ("blocks", "blocks_loaded", "blocks_evicted", "block_errors",
                            "edges", "graph_changes", "apply_ms_max"):
                    peak("world_" + key, roads.get(key))
                peak("world_road_mib", roads["road_bytes"] / 2**20)
            transfer = d.get("transfer", {})
            for key in ("requests", "cache_chunks", "refetched"):
                peak("world_" + key, transfer.get(key))
            for key in ("tile", "prefetch", "cache", "pinned"):
                if key + "_bytes" in transfer:
                    peak("world_" + key + "_mib", transfer[key + "_bytes"] / 2**20)
        elif kind == "local_tick":
            peak("local_tick_ms", d["work_us"] / 1000)
            peak("riders", d["riders"])
        elif kind == "tick":
            peak("work_ms", d["work_us"] / 1000)
            peak("late_ms", d["late_us"] / 1000)
            if "before_sim_us" in d:
                peak("before_sim_ms", d["before_sim_us"] / 1000)
            if "main_sim_us" in d:
                peak("main_sim_ms", d["main_sim_us"] / 1000)
            for part in ("feed_tiles", "session_step"):
                if part + "_us" in d:
                    peak(part + "_ms", d[part + "_us"] / 1000)
            total = d.get("total_us", d["work_us"])
            if "total_us" in d:
                peak("total_ms", total / 1000)
                peak("after_broadcast_ms", (total - d["work_us"]) / 1000)
            peak("riders", d["riders"])
            peak("rooms", d["rooms"])
            if not d.get("fast") and d["late_us"] + total > d["budget_us"]:
                bucket["overruns"] = bucket.get("overruns", 0) + 1
                self.counts[role]["overruns"] += 1
        elif kind == "action":
            peak("map_us", d["map_us"])
            if d["control"] == "steer":
                value = "stick" if d["stick_active"] else {-1: "left", 0: "neutral", 1: "right"}[d["direction"]]
            else:
                value = "increase" if d["up"] else "decrease" if d["down"] else "neutral"
                if d.get("flight"):
                    value += " (rider in flight)"
            self.log(t, role, f"{d['control']} {value}")
        elif kind == "input":
            bucket["braking"] = bucket.get("braking", False) or d["braking"]
            bucket["gamepads"] = d.get("gamepads")
            peak("key_power_w", d.get("key_power_w"))
            if d.get("lean_rad") is not None:
                peak("lean_deg", abs(math.degrees(d["lean_rad"])))
        elif kind == "devices":
            for key in ("ble_connected", "ant_connected", "virtual_connected", "ble_age_ms",
                        "ble_samples", "ant_samples", "virtual_samples", "disconnects",
                        "failures", "reconnecting", "poll_max_us"):
                peak(key, d.get(key))
            for key in ("scanning", "ble_error"):
                if key in d:
                    bucket[key] = bucket.get(key, False) or d[key]
        elif kind == "device_link":
            self.log(t, role, f"{d['transport']} {d['status']}")
        elif kind == "network":
            traffic = d.get("traffic", {})
            peak("rtt_ms", traffic.get("max_rtt_ms"))
            for key in ("lost_packets", "peers", "congestion_events"):
                peak(key, traffic.get(key))
            for key in ("jitter_ms", "snapshot_age_ms", "inputs_missed", "corrections", "delay_ms"):
                peak(key, d.get(key))
            if d.get("loss") is not None:
                peak("loss_pct", d["loss"] * 100)
            old_t, old = self.last.get(role, (t, {}))
            if t > old_t and old.get("peers") == traffic.get("peers"):
                for key in ("tx_bytes", "rx_bytes"):
                    if key in old and key in traffic and traffic[key] >= old[key]:
                        peak(key[:2] + "_kib_s",
                             (traffic[key]-old[key]) * 1000 / (t - old_t) / 1024)
            self.last[role] = (t, traffic)
        elif kind == "image":
            if (role != "desktop" or not IMAGE.fullmatch(d["file"])
                    or not isinstance(d["frame"], int) or d["frame"] < 0):
                raise ValueError("Unexpected image path")
            if not (self.folder / role / d["file"]).is_file():
                self.counts[role]["missing_images"] += 1
                return
            peak("capture_ms", d["latency_us"] / 1000)
            self.images.append([t, d["file"], d["frame"], d.get("source", "window")])
            if self.manifest.get("video_fps"):
                size = d.get("bytes", 0)
                self.video_bytes += size
                bucket["video_frames"] = bucket.get("video_frames", 0) + 1
                bucket["video_kib"] = bucket.get("video_kib", 0) + size / 1024
                if "encode_write_us" in d:
                    peak("encode_ms", d["encode_write_us"] / 1000)
        elif kind == "image_error":
            self.log(t, role, f"Frame capture failed at {t} ms")

    def summary(self):
        summary = {
            "schema": 1, "start_us": self.manifest["start_us"], "elapsed_ms": self.elapsed,
            "frame_ms": self.manifest.get("frame_ms", 0),
            "info": self.info, "counts": dict(self.counts), "ends": self.ends,
            "incomplete": (set(self.ends) != set(self.manifest["roles"])
                           or self.manifest.get("incomplete", False)
                           or bool(self.invalid or self.partial)
                           or any(c["missing_images"] for c in self.counts.values())
                           or bool({"error", "expired"}.intersection(self.ends.values()))),
            "invalid_lines": self.invalid + len(self.partial),
            "metrics": {k: v.summary() for k, v in self.stats.items()},
        }
        if self.manifest.get("video_fps"):
            summary.update(video_fps=self.manifest["video_fps"], video_size=self.manifest["video_size"],
                           video_bytes=self.video_bytes)
        if self.manifest.get("gpu_counters"):
            summary["gpu_counters"] = True
        return summary

    def inspect(self, log_lines=0):
        """One cursor position for scripts, including other readers of a live recording."""
        cursor = self.elapsed if self.inspect_at_ms == math.inf else self.inspect_at_ms
        if not 0 <= cursor <= self.elapsed:
            raise ValueError(f"Choose a time between 0 and {self.elapsed / 1000:g} seconds")
        image = max((i for i in self.images if i[0] <= cursor), default=None)
        data = {
            "at_ms": cursor,
            "image": None if image is None else {
                "at_ms": image[0], "age_ms": cursor - image[0],
                "path": str(self.folder / "desktop" / image[1]), "frame": image[2], "source": image[3],
            },
            "second": self.buckets.get(cursor // 1000, {}),
            "samples": {
                role: {name: {"at_ms": t, "age_ms": cursor - t, "data": data}
                       for name, (t, data) in samples.items()}
                for role, samples in self.samples.items()
            },
        }
        if log_lines:
            data["logs"] = [{"at_ms": t, "role": r, "line": line}
                            for t, r, line in sorted(self.logs)[-log_lines:]]
        return data

    def status(self):
        fields = [f"{self.elapsed/1000:.1f}s", f"{len(self.images)} images"]
        tick = "total_ms" if "server.total_ms" in self.stats else "work_ms"
        for role in self.manifest["roles"]:
            for name, label in (("cpu_pct", "% CPU"), ("rss_mib", " MiB peak"),
                                ("frame_ms", " ms frame"), (tick, " ms tick")):
                s = self.stats.get(f"{role}.{name}")
                if s:
                    val = s.peak if name == "rss_mib" else s.total / s.n
                    fields.append(f"{role} {val:.2f}{label}")
        for role, result in self.ends.items():
            fields.append(f"{role} {result}")
        return "  |  ".join(fields)

    def payload(self, live=False):
        cutoff = self.elapsed // 1000 - 120 if live else None
        rows = [[s, data] for s, data in self.buckets.items() if cutoff is None or s >= cutoff]
        logs = sorted(self.logs)
        shown = logs[-200:] if live else logs
        # A video may contain thousands of frames within the live window.
        # The stream sends each new frame separately. Retain four seek points
        # per second in the live chart and every image for offline replay.
        images = self.images
        if live:
            images = list({i[0] // 250: i for i in self.images[-3700:]
                           if i[0] // 1000 >= cutoff}.values())
            if not images and self.images:
                images = self.images[-1:]
        return dict(summary=self.summary(), live=live, rows=sorted(rows),
                    images=sorted(images), logs=shown, omitted=self.omitted + len(logs) - len(shown))

    def save(self, live=False):
        data = self.payload(live)
        atomic(self.folder / "summary.json", json.dumps(data["summary"], indent=2, allow_nan=False))
        atomic(self.folder / "report.html", page(pack(data)))


def combine(desktop, server, output, offset_ms):
    """Keep both streams unchanged. Apply the server clock correction only at read time."""
    roots = dict(desktop=desktop, server=server)
    manifests = {role: load_manifest(path) for role, path in roots.items()}
    for role, folder in roots.items():
        if role not in manifests[role]["roles"] or not (folder / role / "events.jsonl").is_file():
            raise ValueError(f"Missing {role} stream")
    output.mkdir(mode=0o700)
    offsets = {role: m.get("offset_us", {}).get(role, 0) for role, m in manifests.items()}
    offsets["server"] += offset_ms * 1000
    for role, folder in roots.items():
        sub = folder / role
        files = [sub / "events.jsonl", sub / "app.log", *folder.glob(f"{role}-[0-9]*.log")]
        if role == "desktop":
            if manifests[role].get("gpu_counters"):
                files.append(folder / "desktop-gpu.jsonl")
            files.extend(p for p in (sub / "frames").glob("*.jpg") if IMAGE.fullmatch("frames/" + p.name))
        for path in files:
            if path.is_file() and not path.is_symlink() and path.resolve().is_relative_to(folder.resolve()):
                dest = output / path.relative_to(folder)
                dest.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
                shutil.copyfile(path, dest)
    manifest = dict(schema=1, roles=ROLES, offset_us=offsets,
                    frame_ms=manifests["desktop"].get("frame_ms", 0),
                    incomplete=any(m.get("incomplete", False) for m in manifests.values()),
                    start_us=min(m["start_us"] + (offset_ms * 1000 if r == "server" else 0)
                                 for r, m in manifests.items()))
    if manifests["desktop"].get("video_fps"):
        manifest.update({key: manifests["desktop"][key] for key in ("video_fps", "video_size")})
    if manifests["desktop"].get("gpu_counters"):
        manifest["gpu_counters"] = True
    atomic(output / "manifest.json", json.dumps(manifest))
    report = Report(output)
    report.poll()
    report.save()
