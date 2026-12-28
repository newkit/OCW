"""Unit tests for the build dashboard parsers (no network).

    python3 -m unittest discover tools/build-dashboard
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import dashboard as d  # noqa: E402

BROKEN_TOML = r'''
[defaults]
port = 22
ssh_dir = "ssh"   # comment
connect_timeout_s = 10

[[machine]]
name = "leela"
os = "linux"
roles = ["build", "test", "bench"]
host = "10.1.2.3"
user = "builder"
identity_file = "ocw_linux_ed25519"
repo_path = "~/src/OCW"

[[machine]]
name = "Win11Builder"
os = "windows"
host = "win.example.lan"
user = "claude"
repo_path = "B:\\src\\OCW"
#gpu = "AMD Radeon RX 6600"

[[machine]]
name = "macos"
os = "macos"
roles = ["build", "test". "bench"]
host = "mac.example.lan"
port = 2222
user = "ocw"
vram_gb = ?
cpu = ?
display = "aqua"
notes = "Has a # inside"
'''


class ConfigTest(unittest.TestCase):
    def test_tolerant_parser_handles_broken_macos_entry(self):
        defaults, machines = d.parse_machines(BROKEN_TOML)
        self.assertEqual(defaults, {"port": 22, "ssh_dir": "ssh", "connect_timeout_s": 10})
        self.assertEqual([m["name"] for m in machines], ["leela", "Win11Builder", "macos"])
        mac = machines[2]
        self.assertEqual(mac["roles"], ["build", "test", "bench"])
        self.assertEqual(mac["port"], 2222)
        self.assertNotIn("vram_gb", mac)
        self.assertNotIn("cpu", mac)
        self.assertEqual(mac["notes"], "Has a # inside")
        self.assertNotIn("gpu", machines[1])

    def test_windows_path_unescaped(self):
        _, machines = d.parse_machines(BROKEN_TOML)
        self.assertEqual(machines[1]["repo_path"], "B:\\src\\OCW")

    def test_machine_defaults_and_paths(self):
        defaults, machines = d.parse_machines(BROKEN_TOML)
        m = d.Machine(machines[0], defaults, Path("/cfg"))
        self.assertEqual(m.port, 22)
        self.assertEqual(m.identity, "/cfg/ssh/ocw_linux_ed25519")
        self.assertEqual(m.known_hosts, "/cfg/ssh/known_hosts")
        argv = d.ssh_argv(m, "/run/ctl")
        for opt in ("IdentitiesOnly=yes", "BatchMode=yes", "StrictHostKeyChecking=yes",
                    "UserKnownHostsFile=/cfg/ssh/known_hosts", "ConnectTimeout=10"):
            self.assertIn(opt, argv)
        self.assertIn("ControlPath=/run/ctl/%C", argv)
        self.assertEqual(argv[-1], "builder@10.1.2.3")

    def test_slot_counts_like_remote_sh(self):
        # No `slots` keys: OS defaults linux 2, windows 1, macos 1.
        defaults, machines = d.parse_machines(BROKEN_TOML)
        ms = [d.Machine(m, defaults, Path("/cfg")) for m in machines]
        self.assertEqual([m.slots for m in ms], [2, 1, 1])
        # A machine's `slots` wins over [defaults] slots, which wins over the OS default.
        text = BROKEN_TOML.replace("connect_timeout_s = 10", "connect_timeout_s = 10\nslots = 3")
        text = text.replace('name = "Win11Builder"', 'name = "Win11Builder"\nslots = 2  # 16 GB now')
        defaults, machines = d.parse_machines(text)
        self.assertEqual([d.Machine(m, defaults, Path("/cfg")).slots for m in machines], [3, 2, 3])
        self.assertEqual(d.slots_setting("0", "linux"), 0)
        self.assertEqual(d.slots_setting("x", "windows"), 1)
        self.assertEqual(d.slots_setting(-1, "macos"), 1)
        self.assertEqual(d.default_slots("freebsd"), 2)

    def test_build_priority_like_remote_sh(self):
        # Without `priority`: low on the Mac, normal elsewhere (remote.sh's defaults).
        defaults, machines = d.parse_machines(BROKEN_TOML)
        ms = {m["name"]: d.Machine(m, defaults, Path("/cfg")) for m in machines}
        levels = {n: (m.os, m.priority["level"], m.priority["source"]) for n, m in ms.items()}
        for os_name, level, source in levels.values():
            self.assertEqual((level, source), ("low" if os_name == "macos" else "normal", "default"))
        mac = d.priority_setting(None, None, "macos")
        self.assertEqual((mac["nice"], mac["how"]), (15, "QoS utility, I/O throttled, nice 15"))
        bg = d.priority_setting("background", None, "macos")
        self.assertEqual((bg["level"], bg["source"], bg["nice"]), ("background", "machines.toml", 19))
        self.assertIn("efficiency cores", bg["how"])
        self.assertEqual(d.priority_setting("low", 10, "linux")["how"], "nice 10, idle I/O")
        self.assertEqual(d.priority_setting("low", None, "windows")["how"], "priority class BelowNormal")
        self.assertEqual(d.priority_setting("normal", None, "macos")["how"], "")
        self.assertEqual(d.priority_setting("lowest", None, "linux")["level"], "invalid")
        self.assertEqual(d.priority_setting("low", 20, "linux")["level"], "invalid")
        self.assertEqual(d.priority_setting("low", True, "linux")["level"], "invalid")
        # A machine's `priority` reaches its card through apply_settings.
        text = BROKEN_TOML.replace('name = "Win11Builder"', 'name = "Win11Builder"\npriority = "low"')
        defaults, machines = d.parse_machines(text)
        ms = [d.Machine(m, defaults, Path("/cfg")) for m in machines]
        states = d.apply_settings([{"name": m.name} for m in ms], ms, None)
        win = [s for s in states if s["name"] == "Win11Builder"][0]
        self.assertEqual(win["priority"]["how"], "priority class BelowNormal")


class MaskTest(unittest.TestCase):
    def test_masks_hosts_users_addresses(self):
        mk = d.Masker(["win.example.lan", "claude", "10.1.2.3"], ["/home/claude"])
        text = ("ssh: connect to host win.example.lan port 22: Connection refused; "
                "10.1.2.3 192.168.0.7:22 fe80::1%eth0 2001:db8:0:0:0:0:0:1 "
                "builder@other.lan /home/claude/src/OCW /home/someuser/x C:\\Users\\Someone\\.cargo "
                "AA:BB:CC:DD:EE:FF at 21:32:41")
        out = mk(text)
        for leak in ("win.example.lan", "claude", "10.1.2.3", "192.168", "fe80", "2001:db8",
                     "builder@", "someuser", "Someone", "AA:BB", "port 22"):
            self.assertNotIn(leak, out)
        self.assertIn("~/src/OCW", out)
        self.assertIn("21:32:41", out)  # times are not addresses

    def test_deep(self):
        mk = d.Masker(["secret.lan"])
        self.assertEqual(mk.deep({"a": ["x secret.lan"], "b": 3}), {"a": ["x <masked>"], "b": 3})

    def test_classify_ssh_error(self):
        self.assertEqual(d.classify_ssh_error("ssh: connect to host h port 22: Connection refused", 255), "connection refused")
        self.assertEqual(d.classify_ssh_error("ssh: connect to host h port 22: Connection timed out", 255), "timeout")
        self.assertEqual(d.classify_ssh_error("ssh: connect to host h port 22: No route to host", 255), "no route to host")
        self.assertEqual(d.classify_ssh_error("Host key verification failed.", 255), "host key mismatch")
        self.assertEqual(d.classify_ssh_error("", None, timed_out=True), "timeout")


PS = """\
      1       0     0  9000   1000 /sbin/init
    100       1     0  9000   1000 sshd: /usr/sbin/sshd
    200     100  1002   400   3000 bash -c ocw_slot() { ...; }; ocw_slot; cd ~/src/OCW-worktree-agent-a08d34a9817282b1d && . ~/.cargo/env && export CARGO_BUILD_JOBS=4 && cargo test --workspace
    201     200  1002   390  20000 /home/claude/.cargo/bin/cargo test --workspace
    202     201  1002   380  20000 /home/claude/.rustup/toolchains/x/bin/cargo test --workspace
    203     202  1002    20 500000 /home/claude/.rustup/toolchains/x/bin/rustc --crate-name bevy_render --edition=2021 /home/claude/.cargo/registry/src/bevy_render/src/lib.rs
    204     202  1002    10 400000 /home/claude/.rustup/toolchains/x/bin/rustc --crate-name ocw_sim crates/ocw-sim/src/lib.rs
    205     202  1002     5  90000 cc -m64 /tmp/rustcXYZ/symbols.o -o /home/claude/src/OCW-worktree-agent-a08d34a9817282b1d/target/debug/deps/ocw_sim-0123456789abcdef
    206     202  1002     3  80000 /home/claude/src/OCW-worktree-agent-a08d34a9817282b1d/target/debug/deps/ocw_core-0123456789abcdef
    300     100  1002   100   3000 bash -c ocw_slot() { ...; }; ocw_slot; cd ~/src/OCW && . ~/.cargo/env && export OCW_REMOTE=1 && cargo build --release
    301     300  1002    99   1000 flock 9
    400     100  1002    50   3000 bash -c ocw_slot() { ...; }; ocw_slot; cd ~/src/OCW-fix-x && . ~/.cargo/env && export CARGO_BUILD_JOBS=4 && cargo clippy
    401     400  1002    49   1000 flock 9
    500       1  1000   838   4048 bash /var/tmp/ocw/ocw-kiosk.sh run -- --monitor 2560x1600
    501     500  1000   439 336272 /var/tmp/ocw/ocw-desktop --monitor 2560x1600
    600     100  1002     1   2000 bash -c export LC_ALL=C
    601     600  1002     0   1000 ps -eo pid=,ppid=,uid=,etimes=,rss=,args=
    700       1  1002    60  10000 rust-analyzer
"""

CWD = """\
/proc/200 /home/claude/src/OCW-worktree-agent-a08d34a9817282b1d
/proc/201 /home/claude/src/OCW-worktree-agent-a08d34a9817282b1d
/proc/202 /home/claude/src/OCW-worktree-agent-a08d34a9817282b1d
/proc/203 /home/claude/.cargo/registry/src/bevy_render
/proc/204 /home/claude/src/OCW-worktree-agent-a08d34a9817282b1d/crates/ocw-sim
/proc/300 /home/claude
/proc/301 /home/claude
/proc/400 /home/claude
/proc/401 /home/claude
/proc/600 /home/claude
"""

LINUX_OUTPUT = (
    "@@self\n600\n@@home\n/home/claude\n1002\n@@nproc\n12\n"
    "@@loadavg\n1.71 2.05 2.20 3/900 12345\n@@uptime\n1013.50 9000.00\n"
    "@@meminfo\nMemTotal:       32000000 kB\nMemAvailable:   28000000 kB\nSwapTotal:       1000000 kB\nSwapFree:         750000 kB\n"
    "@@df\n/dev/nvme0n1p2 400000000 280000000 115000000 71% /\n"
    "@@stat\ncpu  100 0 100 700 100 0 0 0 0 0\ncpu  150 0 150 800 100 0 0 0 0 0\n"
    "@@ps\n" + PS + "@@cwd\n" + CWD +
    "@@slots\nocw-build-slot-1.lock 4444 : 200 201 202 300 400\nocw-build-slot-2.lock 4445 :\n"
    "@@locks\n8: FLOCK  ADVISORY  WRITE 1439 fe:00:1085944 0 EOF\n9: FLOCK  ADVISORY  WRITE 210 00:19:4444 0 EOF\n"
    "9: -> FLOCK  ADVISORY  WRITE 301 00:19:4444 0 EOF\n9: -> FLOCK  ADVISORY  WRITE 401 00:19:4444 0 EOF\n"
    "@@kiosk\na811b99 2026-11-11 21:32:41\n"
    "@@bt\nDevice F1:22:33:44:55:66 Wahoo KICKR A208\n\x1b[0;94m[bluetooth]\x1b[0m# \n@@end\n")


class TmpfsTest(unittest.TestCase):
    def test_tmp_pct_only_for_a_ram_backed_tmp(self):
        self.assertEqual(d.parse_tmpfs(["tmpfs 16000000 9000000 7000000 57% /tmp"]), {"tmp_pct": 56.2, "tmp_used": 9000000 * 1024})
        self.assertEqual(d.parse_tmpfs([]), {})  # df -t tmpfs prints nothing for a disk
        self.assertIn("df -Pk -t tmpfs /tmp", d.LINUX_SCRIPT)


class MemoryGuardTest(unittest.TestCase):
    """spec 11.2 *Memory guard*: what the card and the queue say about it."""

    def test_pressure(self):
        self.assertEqual(d.parse_pressure(["some avg10=90.00 avg60=1.00 avg300=0.00 total=1",
                                           "full avg10=35.50 avg60=1.00 avg300=0.00 total=1"]), {"mem_pressure": 35.5})
        self.assertEqual(d.parse_pressure([]), {})
        self.assertIn("/proc/pressure/memory", d.LINUX_SCRIPT)

    def test_notes(self):
        g = 1024 ** 3
        self.assertEqual(d.memory_notes({"tmp_used": 11.7 * g, "swap_total": 12 * g, "swap_used": 11.9 * g}),
                         ["/tmp is in memory and holds %s" % d.fmt_bytes(11.7 * g),
                          "swap nearly full (%s of %s)" % (d.fmt_bytes(11.9 * g), d.fmt_bytes(12 * g))])
        self.assertEqual(d.memory_notes({"tmp_used": 4 * g, "swap_total": 12 * g, "swap_used": 3 * g}), [])
        self.assertEqual(d.memory_notes({"swap_total": 0.9 * g, "swap_used": 0.9 * g}), [])  # a tiny swap
        self.assertEqual(d.memory_notes({}), [])

    def test_a_full_poll_carries_them(self):
        out = d.parse_linux(LINUX_OUTPUT.replace("@@df\n", "@@psimem\nfull avg10=1.50 avg60=0 avg300=0 total=1\n"
                                                 "@@dftmp\ntmpfs 16000000 12000000 4000000 75% /tmp\n@@df\n", 1), "~/src/OCW")
        self.assertEqual(out["mem_pressure"], 1.5)
        self.assertEqual(out["memory_notes"], ["/tmp is in memory and holds %s" % d.fmt_bytes(12000000 * 1024)])
        text = d.format_text(d.summarize([dict(out, name="box", os="linux", online=True)]))
        self.assertIn("  memory: /tmp is in memory and holds", text)

    def test_a_held_run_says_why(self):
        m = json.loads(marker(2, 20, "waiting", command="cargo test"))
        m.update(kind="normal", hold="memory", why="2.3 GB of memory free, 9.2 GB needed")
        old = json.loads(marker(3, 30, "waiting"))  # a marker of an older remote.sh
        ms = d.parse_marker_lines([json.dumps(m), json.dumps(old)])
        self.assertEqual([(x["hold"], x["why"]) for x in ms], [("memory", "2.3 GB of memory free, 9.2 GB needed"), (None, None)])
        live, _ = d.live_markers(ms, 100, {2: {"elapsed": 80}, 3: {"elapsed": 70}})
        q = d.queue_from_markers(live)
        self.assertEqual([(w.get("hold"), w.get("why")) for w in q["queued"]],
                         [("memory", "2.3 GB of memory free, 9.2 GB needed"), (None, None)])


class ProcTest(unittest.TestCase):
    def test_cpu_busy(self):
        self.assertEqual(d.parse_cpu_busy(["cpu  100 0 100 700 100", "cpu  150 0 150 800 100"]), 50.0)
        self.assertIsNone(d.parse_cpu_busy(["cpu  1 2 3 4"]))

    def test_meminfo_df(self):
        m = d.parse_meminfo(["MemTotal: 1000 kB", "MemAvailable: 250 kB", "SwapTotal: 0 kB", "SwapFree: 0 kB"])
        self.assertEqual(m, {"mem_total": 1024000, "mem_used": 768000})
        self.assertEqual(d.parse_df(["/dev/x 100 60 40 60% /"])["disk_free"], 40 * 1024)

    def test_proc_locks(self):
        locks = d.parse_proc_locks([
            "1: POSIX  ADVISORY  WRITE 3924 fe:00:6039789 1073741826 1073742335",
            "9: FLOCK  ADVISORY  WRITE 1484 00:19:4444 0 EOF",
            "9: -> FLOCK  ADVISORY  WRITE 1500 00:19:4444 0 EOF",
        ])
        self.assertEqual(locks, {4444: {"held": True, "waiting": 1}})

    def test_etime(self):
        self.assertEqual(d.parse_etime("05:03"), 303)
        self.assertEqual(d.parse_etime("1:00:00"), 3600)
        self.assertEqual(d.parse_etime("2-01:00:00"), 2 * 86400 + 3600)

    def test_bluetooth_names_only(self):
        self.assertEqual(d.parse_bluetooth(["Device AA:BB:CC:DD:EE:FF Wahoo KICKR A208", "Agent registered"]),
                         ["Wahoo KICKR A208"])


class GroupingTest(unittest.TestCase):
    def test_checkout_labels(self):
        h = "/home/u"
        self.assertEqual(d.checkout_label("/home/u/src/OCW", "~/src/OCW", h), "main")
        self.assertEqual(d.checkout_label("/home/u/src/OCW/crates/x", "~/src/OCW", h), "main")
        self.assertEqual(d.checkout_label("/home/u/src/OCW-worktree-agent-a08d34a9817282b1d/target", "~/src/OCW", h),
                         "agent a08d34a9")
        self.assertEqual(d.checkout_label("/home/u/src/OCW-feature-x", "~/src/OCW", h), "feature-x")
        self.assertEqual(d.checkout_label("/var/tmp/ocw/ocw-desktop", "~/src/OCW", h), "kiosk")
        self.assertIsNone(d.checkout_label("/home/u/.cargo/registry/src/x", "~/src/OCW", h))
        self.assertEqual(d.checkout_label("b:\\SRC\\OCW-main2\\target\\debug\\x.exe", "B:\\src\\OCW"), "main2")

    def test_classify(self):
        c = d.classify_process
        self.assertEqual(c("/x/cargo +stable test -p ocw-sim"), "cargo test")
        self.assertEqual(c("rustc --crate-name x"), "rustc")
        self.assertEqual(c("/usr/bin/ld.lld -o x"), "link")
        self.assertEqual(c("/a/target/debug/deps/ocw_sim-0123456789abcdef --nocapture"), "test")
        self.assertEqual(c("/a/target/debug/build/foo-1234/build-script-build"), "build script")
        self.assertEqual(c("flock 9"), "waiting for slot")
        self.assertEqual(c("B:\\src\\OCW\\target\\debug\\deps\\ocw_sim-0123456789abcdef.exe"), "test")
        self.assertEqual(c("C:\\Users\\x\\.cargo\\bin\\cargo.exe"), "cargo")
        self.assertIsNone(c("rust-analyzer"))
        self.assertIsNone(c("/usr/bin/vim cargo.toml"))

    def test_linux_full_parse(self):
        out = d.parse_linux(LINUX_OUTPUT, "~/src/OCW")
        self.assertEqual(out["ncpu"], 12)
        self.assertEqual(out["load"], [1.71, 2.05, 2.2])
        self.assertEqual(out["cpu_busy"], 50.0)
        self.assertEqual(out["swap_used"], 250000 * 1024)
        groups = {g["checkout"]: g for g in out["tasks"]}
        self.assertEqual(set(groups), {"agent a08d34a9"})  # waiting runs are not tasks; ps is skipped
        g = groups["agent a08d34a9"]
        self.assertEqual(g["command"], "cargo test --workspace")
        kinds = {k["kind"]: k for k in g["kinds"]}
        self.assertEqual(kinds["cargo test"]["count"], 1)  # rustup proxy counted once
        self.assertEqual(kinds["rustc"]["count"], 2)  # registry crate inherits the checkout
        self.assertEqual(kinds["link"]["count"], 1)
        self.assertEqual(kinds["test"]["count"], 1)
        q = out["queue"]
        self.assertEqual((q["used"], q["total"], q["waiting"]), (1, 2, 2))
        self.assertEqual(q["slots"][0]["holder"], "agent a08d34a9")
        self.assertEqual(sorted(q["waiting_checkouts"]), ["fix-x", "main"])
        # Waiters of an older remote.sh (blocked in `flock 9`): waiting time from the flock process.
        self.assertEqual(sorted((w["checkout"], w["elapsed"], w["command"]) for w in q["queued"]),
                         [("fix-x", 49, None), ("main", 99, None)])
        k = out["kiosk"]
        self.assertTrue(k["running"])
        self.assertTrue(k["other_user"])
        self.assertEqual(k["version"], "a811b99 2026-11-11 21:32:41")
        self.assertEqual(k["bluetooth"], ["Wahoo KICKR A208"])

    def test_macos_parse(self):
        text = ("@@self\n50\n@@home\n/Users/ocw\n501\n@@sysctl\n8\n17179869184\n{ 1.45 1.60 1.70 }\n"
                "{ sec = 1000, usec = 0 } Thu Jan  1 00:16:40 1970\ntotal = 2048.00M  used = 512.00M  free = 1536.00M  (encrypted)\n"
                "@@now\n43360\n@@vmstat\nMach Virtual Memory Statistics: (page size of 16384 bytes)\n"
                "Pages free:                               100000.\nPages active:  300000.\nPages inactive:                           200000.\n"
                "Pages speculative:                         10000.\n"
                "@@df\n/dev/disk3s5 488000000 300000000 140000000 69% /System/Volumes/Data\n"
                "@@cpu\nCPU usage: 3.10% user, 5.00% sys, 91.90% idle\n"
                "@@ps\n  10 1 501 01:02:03 20000 /Users/ocw/.cargo/bin/cargo build --release\n"
                "  11 10 501 05:00 400000 /Users/ocw/.rustup/toolchains/x/bin/rustc --crate-name y\n"
                "@@cwd\np10\nfcwd\nn/Users/ocw/src/OCW\np11\nfcwd\nn/Users/ocw/.cargo/registry/src/y\n@@end\n")
        out = d.parse_macos(text, "~/src/OCW")
        self.assertEqual(out["ncpu"], 8)
        self.assertEqual(out["load"], [1.45, 1.6, 1.7])
        self.assertEqual(out["uptime"], 42360.0)
        self.assertEqual(out["mem_used"], 17179869184 - 310000 * 16384)
        self.assertEqual(out["cpu_busy"], 8.1)
        self.assertEqual(out["swap_used"], 512 * 1024 * 1024)
        g = out["tasks"][0]
        self.assertEqual(g["checkout"], "main")
        self.assertEqual({k["kind"]: k["count"] for k in g["kinds"]}, {"cargo build": 1, "rustc": 1})
        self.assertEqual(g["elapsed"], 3723)

    def test_windows_parse(self):
        data = {"ncpu": 6, "uptime": 4731.4, "home": "C:\\Users\\claude", "mem_total": 8000, "mem_avail": 3000,
                "disks": [{"name": "B", "used": 10, "free": 90}, {"name": "C", "used": 5, "free": 5}],
                "procs": {"pid": 7, "ppid": None, "name": "rustc",
                          "args": "B:\\src\\OCW-worktree-agent-abcdef12345\\target\\debug\\deps\\ocw_sim-0123456789abcdef.exe",
                          "elapsed": 12.5, "rss": 1000},
                "self": 99}
        out = d.parse_windows("\ufeff" + json.dumps(data), "B:\\src\\OCW")
        self.assertEqual(out["mem_used"], 5000)
        self.assertEqual((out["disk_name"], out["disk_free"], out["disk_total"]), ("B:", 90, 100))
        self.assertIsNone(out["cpu_busy"])
        self.assertEqual(out["tasks"][0]["checkout"], "agent abcdef12")
        self.assertEqual(out["tasks"][0]["kinds"][0]["kind"], "test")

    def test_windows_command_is_encoded(self):
        cmd = d.windows_command("Write-Output 1")
        self.assertTrue(cmd.startswith("powershell -NoProfile -NonInteractive -EncodedCommand "))

    def test_summary_and_text(self):
        out = d.parse_linux(LINUX_OUTPUT, "~/src/OCW")
        st = d.summarize([dict(name="marge", os="linux", online=True, polled_at=0, **out),
                          dict(name="leela", os="linux", online=False, error="timeout")])
        self.assertEqual(st["overview"]["online"], 1)
        self.assertEqual(st["overview"]["waiting"], 2)
        text = d.format_text(st)
        self.assertIn("leela", text)
        self.assertIn("UNREACHABLE (timeout)", text)
        self.assertIn("Wahoo KICKR A208", text)


class ArtStatusTest(unittest.TestCase):
    """The art project's collector line (test-output/build-log/DAY/art.json)."""

    def setUp(self):
        import tempfile
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def write(self, day, st):
        (self.root / day).mkdir(parents=True, exist_ok=True)
        (self.root / day / "art.json").write_text(json.dumps(st))

    def test_no_run_yet(self):
        self.assertIsNone(d.art_status(self.root))
        self.assertIsNone(d.art_status(self.root / "missing"))
        self.assertIn("no collector run yet", d.art_line(None))

    def test_latest_run_of_the_newest_day(self):
        from datetime import datetime
        self.write("2026-11-13", {"start": "2026-11-13T23:01:00+01:00", "end": "2026-11-13T23:02:00+01:00",
                                  "status": "failed", "new_files": 9, "media": 1})
        self.write("2026-11-14", {"start": "2026-11-14T14:02:03+01:00", "end": "2026-11-14T14:02:40+01:00",
                                  "status": "ok", "new_files": 3, "media": 214, "mask_check": "ok",
                                  "sheets": False, "errors": []})
        (self.root / "2026-11-15").mkdir()
        (self.root / "2026-11-15" / "art.json").write_text("{broken")  # skipped
        now = datetime.fromisoformat("2026-11-14T14:14:40+01:00").timestamp()
        a = d.art_status(self.root, now)
        self.assertEqual(a["status"], "ok")
        self.assertEqual(a["new_files"], 3)
        self.assertEqual(a["media"], 214)
        self.assertAlmostEqual(a["age_s"], 720)
        self.assertFalse(a["late"])
        line = d.art_line(a)
        self.assertEqual(line, "Art project: last collector run 14:02 (12m 00s ago): ok, 3 new files, "
                               "214 media today, mask check ok")
        st = {"overview": {"online": 0, "machines": 0, "tasks": 0, "waiting": 0, "slots_used": 0,
                           "slots_total": 0}, "machines": [], "art": a}
        self.assertIn(line, d.format_text(st))

    def test_late_failed_and_stale(self):
        from datetime import datetime
        self.write("2026-11-14", {"start": "2026-11-14T09:00:00+01:00", "status": "running", "end": None})
        now = datetime.fromisoformat("2026-11-14T14:00:00+01:00").timestamp()
        a = d.art_status(self.root, now)
        self.assertEqual(a["status"], "stale")
        self.assertTrue(a["late"])
        self.assertIn("LATE", d.art_line(a))
        self.write("2026-11-14", {"start": "2026-11-14T13:00:00+01:00", "end": "2026-11-14T13:01:00+01:00",
                                  "status": "failed", "new_files": 0, "media": 5,
                                  "mask_check": "failed: 2 finding(s)",
                                  "errors": ["mask check: 2 finding(s) (art/diary.py check-masked)"]})
        a = d.art_status(self.root, now)
        self.assertFalse(a["late"])
        text = d.art_text(a)
        self.assertIn("FAILED", text[0])
        self.assertIn("mask check failed: 2 finding(s)", text[0])
        self.assertIn("check-masked", text[1])

    def test_page_renders_the_art_panel(self):
        page = (Path(d.__file__).resolve().parent / "index.html").read_text()
        self.assertIn('id="art"', page)
        self.assertIn("renderArt(st.art)", page)


def marker(pid, start, state="running", slot=None, checkout="OCW", command="cargo test", branch="b", **more):
    return json.dumps({"v": 1, "pid": pid, "state": state, "slot": slot, "start": start,
                       "checkout": checkout, "branch": branch, "command": command, "os": "linux", **more})


class MarkerTest(unittest.TestCase):
    def test_parse_marker(self):
        m = d.parse_marker(marker(200, 1000, slot=1, checkout="OCW-worktree-agent-a08d34a9817282b1d"))
        self.assertEqual((m["pid"], m["start"], m["state"], m["slot"]), (200, 1000, "running", 1))
        self.assertEqual(m["command"], "cargo test")
        self.assertEqual(d.parse_marker('{"pid": 1, "start": 5, "state": "odd"}')["state"], "running")
        for bad in ("", "not json", "[1, 2]", '{"pid": "1", "start": 5}', '{"pid": 1}'):
            self.assertIsNone(d.parse_marker(bad))
        lines = ["", "\ufeff" + marker(1, 2), "garbage", marker(3, 4, "waiting")]
        self.assertEqual([m["pid"] for m in d.parse_marker_lines(lines)], [1, 3])

    def test_stale_detection(self):
        m = d.parse_marker(marker(200, 1000))
        self.assertTrue(d.marker_stale(m, False, None))  # PID gone
        self.assertFalse(d.marker_stale(m, True, None))
        self.assertFalse(d.marker_stale(m, True, 999))  # shell started just before the marker
        self.assertTrue(d.marker_stale(m, True, 1000 + d.PID_REUSE_SLACK_S + 1))  # PID reused

    def test_live_markers_from_process_list(self):
        ms = [d.parse_marker(marker(200, 1000, checkout="OCW-worktree-agent-a08d34a9817282b1d")),
              d.parse_marker(marker(300, 1100, "waiting", checkout="OCW")),
              d.parse_marker(marker(400, 900)),  # PID gone
              d.parse_marker(marker(500, 900))]  # PID reused by a process started at 1900
        procs = {200: {"pid": 200, "elapsed": 1000}, 300: {"pid": 300, "elapsed": 900},
                 500: {"pid": 500, "elapsed": 100}}
        live, stale = d.live_markers(ms, 2000, procs, repo_path="~/src/OCW", home="/home/u")
        self.assertEqual(stale, 2)
        self.assertEqual([(m["label"], m["state"], m["elapsed"]) for m in live],
                         [("agent a08d34a9", "running", 1000), ("main", "waiting", 900)])

    def test_running_time_counts_from_getting_the_slot(self):
        m = json.loads(marker(200, 1000, slot=2))
        m["since"] = 1300  # waited 300 s for the slot
        w = json.loads(marker(300, 1500, "waiting"))
        w["since"] = 1500
        live, _ = d.live_markers([d.parse_marker(json.dumps(m)), d.parse_marker(json.dumps(w))], 2000,
                                 {200: {"pid": 200, "elapsed": 1000}, 300: {"pid": 300, "elapsed": 500}})
        self.assertEqual([x["elapsed"] for x in live], [700, 500])
        self.assertEqual(d.parse_marker(marker(1, 50))["since"], 50)  # older markers: start

    def test_live_markers_windows_alive_flags(self):
        ms = [d.parse_marker(marker(7, 1000, checkout="OCW-fix-x")), d.parse_marker(marker(8, 1000))]
        live, stale = d.live_markers(ms, 1060, alive={7: (True, 990), 8: (False, None)}, repo_path="B:\\src\\OCW")
        self.assertEqual(stale, 1)
        self.assertEqual(live[0]["label"], "fix-x")
        self.assertEqual(live[0]["elapsed"], 60)

    def test_label_unknown_dir_falls_back(self):
        self.assertEqual(d.marker_label({"dir": "scratch", "branch": "x"}, "~/src/OCW"), "scratch")
        self.assertEqual(d.marker_label({"dir": None, "branch": None}, "~/src/OCW"), "other")

    def test_run_class_in_markers_and_queue(self):
        # spec 11.2 *Faster merges*: kind / hold from remote.sh's markers
        mm = json.loads(marker(1, 10)); mm.update(kind="merge", q="merge")
        lw = json.loads(marker(2, 20, "waiting", command="make test-perf")); lw.update(kind="long", hold="merge")
        nw = json.loads(marker(3, 30, "waiting")); nw.update(kind="bogus", hold="x")
        ms = [d.parse_marker(json.dumps(x)) for x in (mm, lw, nw)]
        self.assertEqual([(m["kind"], m["hold"]) for m in ms], [("merge", None), ("long", "merge"), (None, None)])
        self.assertIsNone(d.parse_marker(marker(4, 40))["kind"])  # older markers: no class
        live = [dict(m, label=lab, elapsed=5) for m, lab in zip(ms, ("merge", "fix-x", "main"))]
        q = d.queue_from_markers(live, 2)
        self.assertEqual(q["merge"], ["merge"])
        self.assertEqual(q["used"], 0)  # the merge slot is not one of the numbered slots
        self.assertEqual([(w["checkout"], w.get("hold")) for w in q["queued"]], [("fix-x", "merge"), ("main", None)])
        tasks = d.merge_tasks(live, [])
        self.assertEqual(tasks[0]["kind"], "merge")
        page = (Path(d.__file__).resolve().parent / "index.html").read_text()
        self.assertIn("waits for the merge check", page)

    def test_merge_tasks(self):
        live = [dict(d.parse_marker(marker(1, 10, slot=2)), label="main", elapsed=50),
                dict(d.parse_marker(marker(2, 20, "waiting", command="cargo build")), label="fix-x", elapsed=40)]
        groups = [{"checkout": "main", "command": None, "elapsed": 45, "rss": 100, "cpu": 250.0,
                   "kinds": [{"kind": "rustc"}]},
                  {"checkout": "agent 1234abcd", "command": "cargo clippy", "elapsed": 5, "rss": 7, "cpu": None,
                   "kinds": []}]
        tasks = d.merge_tasks(live, groups)
        self.assertEqual([(t["checkout"], t["state"], t["source"]) for t in tasks],
                         [("main", "running", "marker"), ("fix-x", "waiting", "marker"),
                          ("agent 1234abcd", "running", "process")])
        self.assertEqual((tasks[0]["cpu"], tasks[0]["rss"], tasks[0]["slot"], tasks[0]["elapsed"]), (250.0, 100, 2, 50))
        self.assertEqual(tasks[0]["command"], "cargo test")
        self.assertEqual(tasks[1]["kinds"], [])  # a waiting run owns no processes

    def test_single_run_adopts_only_processes_it_started(self):
        live = [dict(d.parse_marker(marker(1, 10)), label="agent abcdef12", elapsed=60)]
        procs = [{"pid": 7, "elapsed": 30}, {"pid": 8, "elapsed": 2400}, {"pid": 9, "elapsed": None}]
        self.assertEqual(d.adopt_labels(procs, live), {7: "agent abcdef12"})  # 8: older than the run
        two = live + [dict(d.parse_marker(marker(2, 11)), label="main", elapsed=50)]
        self.assertEqual(d.adopt_labels(procs, two), {})  # ambiguous
        waiting = [dict(d.parse_marker(marker(3, 12, "waiting")), label="x", elapsed=5)]
        self.assertEqual(d.adopt_labels(procs, waiting), {})

    def test_queue_from_markers(self):
        live = [dict(d.parse_marker(marker(1, 10, slot=1)), label="main"),
                dict(d.parse_marker(marker(2, 11, slot=2)), label="fix-x"),
                dict(d.parse_marker(marker(3, 12, "waiting")), label="agent abcdef12")]
        q = d.queue_from_markers(live)
        self.assertEqual((q["used"], q["total"], q["waiting"]), (2, 2, 1))
        self.assertEqual(q["waiting_checkouts"], ["agent abcdef12"])
        self.assertEqual([s["holder"] for s in q["slots"]], ["main", "fix-x"])
        self.assertEqual(d.queue_from_markers([])["used"], 0)

    def test_queue_lists_waiting_runs_and_uses_configured_total(self):
        live = [dict(d.parse_marker(marker(1, 10, slot=1)), label="main", elapsed=90),
                dict(d.parse_marker(marker(3, 40, "waiting", command="sleep 60")), label="agent abcdef12", elapsed=60),
                dict(d.parse_marker(marker(4, 50, "waiting")), label="fix-x", elapsed=50)]
        q = d.queue_from_markers(live, 1)
        self.assertEqual((q["used"], q["total"], q["waiting"]), (1, 1, 2))
        self.assertEqual(q["queued"], [
            {"checkout": "agent abcdef12", "command": "sleep 60", "since": 40, "elapsed": 60},
            {"checkout": "fix-x", "command": "cargo test", "since": 50, "elapsed": 50}])
        # Slots held without a marker (older remote.sh) and waiters without one count too.
        q = d.queue_from_markers(live, 2, held={1: "other", 2: None}, extra_waiting=["kiosk"])
        self.assertEqual([(s["slot"], s["held"], s["holder"]) for s in q["slots"]],
                         [(1, True, "main"), (2, True, None)])
        self.assertEqual((q["used"], q["waiting"], q["waiting_checkouts"][-1]), (2, 3, "kiosk"))
        # A run started with OCW_REMOTE_SLOTS=3 reports it in its marker.
        m3 = json.loads(marker(5, 60, slot=3))
        m3["slots"] = 3
        q = d.queue_from_markers([dict(d.parse_marker(json.dumps(m3)), label="x", elapsed=1)], 2)
        self.assertEqual((q["total"], q["used"], q["slots"][2]["holder"]), (3, 1, "x"))

    def test_slot_dirs_macos(self):
        procs = {70: {"pid": 70, "args": "zsh -c ocw_meta=...", "cwd": "/Users/u/src/OCW-fix-x"}}
        held = d.parse_slot_dirs(["ocw-build-slot-1.d 70", "ocw-build-slot-2.d 71", "ocw-build-slot-3.d", "junk"],
                                 procs, repo_path="~/src/OCW", home="/Users/u")
        self.assertEqual(held, {1: "fix-x"})  # 2: owner gone (stale, free); 3: no PID yet

    def test_summary_totals_use_per_machine_slots(self):
        def q(total, used, waiting):
            return {"total": total, "used": used, "waiting": waiting, "slots": [], "queued": [], "waiting_checkouts": []}
        ms = [dict(name="marge", os="linux", online=True, tasks=[{"state": "running"}] * 2, queue=q(2, 2, 1)),
              dict(name="leela", os="linux", online=True, tasks=[], queue=q(2, 0, 0)),
              dict(name="Win11Builder", os="windows", online=True,
                   tasks=[{"state": "running"}, {"state": "waiting"}], queue=q(1, 1, 1)),
              dict(name="macos", os="macos", online=False, slots=1, error="timeout")]
        o = d.summarize(ms)["overview"]
        self.assertEqual((o["tasks"], o["waiting"], o["slots_used"], o["slots_total"]), (3, 2, 3, 6))

    def test_label_from_args_prefers_remote_sh_cd(self):
        args = ("bash -c ocw_meta='\"command\":\"cd /tmp && make\"'; ocw_d=/tmp/ocw-tasks; ocw_mark running 1; "
                "cd ~/src/OCW-fix-x && . ~/.cargo/env && export OCW_REMOTE=1 && cd /tmp && make")
        self.assertEqual(d._label_from_args(args, "~/src/OCW", "/home/u"), "fix-x")
        self.assertEqual(d.run_command(args), "cd /tmp && make")
        self.assertEqual(d.classify_process(args), "run")


class CpuTest(unittest.TestCase):
    def test_cpu_per_pid(self):
        a = ["100.00 900.00", "1 500", "2 1000", "3 7"]
        b = ["100.50 901.00", "1 550", "2 1000", "4 9"]
        self.assertEqual(d.cpu_per_pid(a, b, 100), {1: 100.0, 2: 0.0})
        self.assertEqual(d.cpu_per_pid(a, a, 100), {})  # no time passed

    def test_windows_counters(self):
        ok = d.windows_counters({"pdh_status": 0, "proc_queue": 3.0})
        self.assertEqual((ok["ok"], ok["hint"]), (True, None))
        denied = d.windows_counters({"pdh_status": 0xC0000BC8, "perfmon_member": False})
        self.assertFalse(denied["ok"])
        self.assertEqual(denied["hint"], "n/a (add build user to Performance Monitor Users)")
        self.assertEqual(denied["status"], "0xC0000BC8")
        self.assertEqual(d.windows_counters({})["hint"], d.PERFMON_HINT)
        member = d.windows_counters({"pdh_status": 0xC0000BC8, "perfmon_member": True})
        self.assertIn("restart sshd", member["hint"])
        self.assertIn("0xC0000BC8", member["hint"])

    def test_windows_parse_with_markers_and_counters(self):
        data = {"ncpu": 6, "uptime": 10.0, "home": "C:\\Users\\claude", "now": 1060, "cpu_busy": 93.88,
                "runnable": 7, "pdh_status": 3221228488, "perfmon_member": False,
                "procs": [{"pid": 7, "name": "rustc", "args": "rustc.exe", "elapsed": 12.5, "rss": 1000, "cpu": 139.4},
                          {"pid": 8, "name": "cargo", "args": "cargo.exe", "elapsed": 50, "rss": 10, "cpu": None},
                          {"pid": 9, "name": "cargo", "args": "cargo.exe", "elapsed": 2400, "rss": 5, "cpu": 1.0}],
                "markers": [{"text": "\ufeff" + marker(40, 1000, slot=1, checkout="OCW-worktree-agent-abcdef1234"),
                             "alive": True, "pstart": 999},
                            {"text": marker(41, 1010, "waiting", checkout="OCW"), "alive": True, "pstart": 1009},
                            {"text": marker(42, 500), "alive": False, "pstart": None}]}
        out = d.parse_windows(json.dumps(data), "B:\\src\\OCW")
        self.assertEqual(out["cpu_busy"], 93.9)
        self.assertEqual(out["runnable"], 7)
        self.assertEqual(out["counters"]["hint"], d.PERFMON_HINT)
        self.assertEqual(out["stale_markers"], 1)
        t = out["tasks"]
        self.assertEqual([(x["checkout"], x["state"], x["source"]) for x in t],
                         [("agent abcdef12", "running", "marker"), ("main", "waiting", "marker"),
                          ("other", "running", "process")])
        # The run's own processes (started after it) are adopted, the older cargo is not.
        self.assertEqual((t[0]["elapsed"], t[0]["cpu"], t[0]["rss"]), (60, 139.4, 1010))
        self.assertEqual((t[2]["cpu"], t[2]["rss"]), (1.0, 5))
        q = out["queue"]
        self.assertEqual((q["used"], q["waiting"]), (1, 1))
        text = d.format_text(d.summarize([dict(name="Win11Builder", os="windows", online=True, polled_at=0, **out)]))
        self.assertIn("processor queue n/a (add build user to Performance Monitor Users)", text)
        self.assertIn("queue: [main] cargo test  (waiting 50s)", text)
        self.assertNotIn("[main] waiting", text)  # queued runs are listed in the queue, not as tasks
        self.assertIn("running (slot 1)", text)
        self.assertIn("1 stale task marker", text)

    def test_linux_polling_waiters(self):
        # New remote.sh: waiters poll with `flock -n` (no blocked flock
        # process); the queue comes from their markers. A waiter that has a
        # slot file open for a moment (fuser) is not its holder.
        ps = PS.replace("    301     300  1002    99   1000 flock 9\n", "").replace(
            "    401     400  1002    49   1000 flock 9\n", "")
        text = (LINUX_OUTPUT.replace(PS, ps)
                .replace("ocw-build-slot-2.lock 4445 :", "ocw-build-slot-2.lock 4445 : 400")
                .replace("9: -> FLOCK  ADVISORY  WRITE 301 00:19:4444 0 EOF\n9: -> FLOCK  ADVISORY  WRITE 401 00:19:4444 0 EOF\n",
                         "10: FLOCK  ADVISORY  WRITE 510 00:19:4445 0 EOF\n")
                .replace("@@end\n", "@@now\n2000\n@@tasks\n"
                         + marker(200, 1600, slot=1, checkout="OCW-worktree-agent-a08d34a9817282b1d") + "\n"
                         + marker(300, 1900, "waiting", command="cargo build --release") + "\n"
                         + marker(400, 1950, "waiting", checkout="OCW-fix-x", command="cargo clippy") + "\n@@end\n"))
        out = d.parse_linux(text, "~/src/OCW")
        # The polling shells of waiting runs are not listed as running tasks.
        self.assertEqual([(t["checkout"], t["state"]) for t in out["tasks"]],
                         [("agent a08d34a9", "running"), ("main", "waiting"), ("fix-x", "waiting")])
        q = out["queue"]
        self.assertEqual((q["used"], q["total"], q["waiting"]), (2, 2, 2))
        self.assertEqual([(s["slot"], s["holder"]) for s in q["slots"]], [(1, "agent a08d34a9"), (2, None)])
        self.assertEqual([(w["checkout"], w["command"], w["elapsed"]) for w in q["queued"]],
                         [("main", "cargo build --release", 100), ("fix-x", "cargo clippy", 50)])
        q = d.parse_linux(text, "~/src/OCW", slots=3)["queue"]
        self.assertEqual((q["used"], q["total"]), (2, 3))

    def test_a_second_build_account(self):
        # Its runs count, named apart: its "main" and its branches are not ours.
        ps = ("    100       1  1002   400   3000 bash -c x; cd ~/src/OCW && . ~/.cargo/env && export A=1 && cargo test\n"
              "    200       1  1003   300   3000 bash -c x; cd ~/src/OCW && . ~/.cargo/env && export A=1 && cargo build\n"
              "    201     200  1003   290  20000 /home/other/.cargo/bin/cargo build\n"
              "    300       1  1003    90   3000 bash -c x; cd ~/src/OCW-merge && . ~/.cargo/env && export A=1 && true\n")
        head = "@@home\n/home/claude\n1002\n@@now\n2000\n@@ps\n" + ps
        tasks = ("@@tasks\n" + marker(100, 1600, slot=1) + "\n" + marker(200, 1700, slot=2) + "\n"
                 + marker(300, 1910, "waiting", checkout="OCW-merge", kind="merge", branch="merge/batch-1") + "\n")
        out = d.parse_linux(head + tasks + "@@end\n", "~/src/OCW")
        self.assertEqual([(t["checkout"], t["state"], t["slot"]) for t in out["tasks"] if t["source"] == "marker"],
                         [("main", "running", 1), ("main (second account)", "running", 2),
                          ("merge (second account)", "waiting", None)])
        q = out["queue"]
        self.assertEqual((q["used"], q["waiting"]), (2, 1))
        self.assertEqual([w["branch"] for w in q["merge_slot"]["waiting"]], ["merge/batch-1 (second account)"])

    def test_locks_held_without_a_task_file(self):
        # A run that could write none (2026-12-28) still holds its lock, the merge slot's too.
        text = ("@@home\n/home/claude\n1002\n@@now\n2000\n@@ps\n@@slots\nocw-build-slot-1.lock 51 :\n"
                "ocw-build-slot-2.lock 52 :\nocw-build-slot-merge.lock 53 :\n"
                "@@locks\n1: FLOCK  ADVISORY  WRITE 9 00:19:51 0 EOF\n2: FLOCK  ADVISORY  WRITE 8 00:19:53 0 EOF\n@@end\n")
        q = d.parse_linux(text, "~/src/OCW")["queue"]
        self.assertEqual((q["used"], q["total"], q["merge"], q["merge_slot"]["busy"]), (1, 2, ["other"], True))
        q = d.parse_linux(text.replace("00:19:53", "00:19:99"), "~/src/OCW")["queue"]
        self.assertEqual((q["merge"], q["merge_slot"]["busy"]), ([], False))

    @unittest.skipUnless(sys.platform.startswith("linux"), "the Linux poll script")
    def test_the_poll_reads_the_task_files_of_every_account(self):
        with tempfile.TemporaryDirectory() as t:
            t = Path(t)
            for name in ("ocw-tasks", "ocw-tasks-77", "ocw-tasks-other"):
                (t / name).mkdir()
            (t / "ocw-tasks" / "1-1.json").write_text(marker(1, 1) + "\n")
            (t / "ocw-tasks-77" / "2-1.json").write_text(marker(2, 1) + "\n@@slots\nmade up\n")
            (t / "ocw-tasks-other" / "3-1.json").write_text(marker(3, 1) + "\n")
            (t / "ocw-tasks-77" / "4-1.json").symlink_to(t / "ocw-tasks" / "1-1.json")
            script = d.posix_script(d.LINUX_SCRIPT, "~/src/OCW")
            part = script[script.index("ocw_tmp="):script.index("echo @@slots")]
            out = subprocess.run(["sh", "-c", part], capture_output=True, text=True, env=dict(os.environ, OCW_TASKS_TMP=str(t))).stdout
        self.assertEqual(sorted(m["pid"] for m in d.parse_marker_lines(out.splitlines())), [1, 2])
        self.assertNotIn("made up", out)
        self.assertNotIn("@TASKS@", script + d.posix_script(d.MACOS_SCRIPT, "~/src/OCW"))

    def test_macos_parse_with_slots_and_queue(self):
        text = ("@@self\n50\n@@home\n/Users/ocw\n501\n@@sysctl\n8\n17179869184\n@@now\n2000\n"
                "@@ps\n  60 1 501 05:00 3000 zsh -c ocw_meta=x; ocw_mark running $ocw_n; cd ~/src/OCW-fix-x && . ~/.cargo/env && sleep 60\n"
                "  61 1 501 00:30 3000 zsh -c ocw_meta=x; ocw_mark running $ocw_n; cd ~/src/OCW && . ~/.cargo/env && sleep 60\n"
                "@@tasks\n" + marker(60, 1700, slot=1, checkout="OCW-fix-x", command="sleep 60") + "\n"
                + marker(61, 1970, "waiting", command="sleep 60") + "\n"
                "@@slots\nocw-build-slot-1.d 60\n@@cwd\n@@end\n")
        out = d.parse_macos(text, "~/src/OCW")
        q = out["queue"]
        self.assertEqual((q["used"], q["total"], q["waiting"]), (1, 1, 1))
        self.assertEqual(q["slots"][0]["holder"], "fix-x")
        self.assertEqual(q["queued"][0]["checkout"], "main")
        text = d.format_text(d.summarize([dict(name="macos", os="macos", online=True, polled_at=0, **out)]))
        self.assertIn("1/1 machines online: 1 running, 1 waiting, build slots 1 used of 1", text)
        self.assertIn("queue: [main] sleep 60  (waiting 30s)", text)
        self.assertIn("[fix-x] running (slot 1): sleep 60", text)

    def test_linux_parse_with_markers_and_ticks(self):
        extra = ("@@now\n2000\n@@clk\n100\n@@ticks1\n1000.00 9000.00\n203 1000\n204 50\n"
                 "@@ticks2\n1000.50 9001.00\n203 1100\n204 75\n@@stat2\n"
                 "@@tasks\n" + marker(200, 1600, slot=1, checkout="OCW-worktree-agent-a08d34a9817282b1d") + "\n"
                 + marker(300, 1900, "waiting", command="cargo build --release") + "\n" + marker(999, 1000) + "\n")
        out = d.parse_linux(LINUX_OUTPUT.replace("@@end\n", extra + "@@end\n"), "~/src/OCW")
        self.assertEqual(out["cpu_busy"], 50.0)
        self.assertEqual(out["stale_markers"], 1)
        t = {x["checkout"]: x for x in out["tasks"]}
        a = t["agent a08d34a9"]
        self.assertEqual((a["state"], a["slot"], a["elapsed"], a["source"]), ("running", 1, 400, "marker"))
        self.assertEqual(a["cpu"], 250.0)  # rustc 203: 200 %, rustc 204: 50 %
        self.assertEqual(t["main"]["state"], "waiting")
        self.assertEqual(t["main"]["command"], "cargo build --release")
        st = d.summarize([dict(name="marge", os="linux", online=True, polled_at=0, **out)])
        self.assertEqual(st["overview"]["tasks"], 1)  # the waiting run is not counted as running


if __name__ == "__main__":
    unittest.main()


class RecordTest(unittest.TestCase):
    def test_record_path_per_local_day(self):
        p = d.record_path(Path("/x/build-log"), now=86400 * 3)
        self.assertEqual(p.name, "servers.jsonl")
        self.assertRegex(p.parent.name, r"^1970-01-0[34]$")


class PromptTest(unittest.TestCase):
    def _index(self):
        idx = d.PromptIndex(Path("/nonexistent"))
        idx.feed({"type": "user", "timestamp": "2026-11-13T05:00:00Z",
                  "message": {"content": "fix the double shadow\nsecond line"}})
        idx.feed({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": "tu1", "name": "Agent", "input": {"description": "Fix shadow"}}]}})
        idx.feed({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": "tu1", "content": "launched. agentId: aca62f4f05d964134 (x)"}]}})
        idx.feed({"type": "attachment", "timestamp": "2026-11-13T06:00:00Z", "attachment": {
            "type": "queued_command", "prompt": "add prompts to the dashboard", "origin": {"kind": "human"}}})
        idx.feed({"type": "user", "timestamp": "2026-11-13T06:30:00Z",
                  "message": {"content": "<task-notification>agent finished</task-notification>"}})
        return idx

    def test_not_prompts_are_ignored(self):
        self.assertIsNone(d.prompt_from_text("<task-notification>x</task-notification>"))
        self.assertIsNone(d.prompt_from_text("<system-reminder>only</system-reminder>"))
        self.assertEqual(d.prompt_from_text("<command-name>/auto-mode-setup</command-name>"), "/auto-mode-setup")

    def test_agent_job_gets_the_prompt_that_started_it(self):
        info = self._index().for_job("OCW-worktree-agent-aca62f4f05d964134", 0)
        self.assertEqual(info, {"prompt": "fix the double shadow", "agent": "Fix shadow"})

    def test_unknown_agent_gets_nothing_other_jobs_the_latest_prompt(self):
        idx = self._index()
        self.assertEqual(idx.for_job("OCW-worktree-agent-ffffffffffffffff", 0), {})
        started = d._epoch("2026-11-13T06:10:00Z")
        self.assertEqual(idx.for_job("main", started), {"prompt": "add prompts to the dashboard"})
        early = d._epoch("2026-11-13T05:30:00Z")
        self.assertEqual(idx.for_job("main", early), {"prompt": "fix the double shadow"})

    def test_short_prompt(self):
        self.assertEqual(d.short_prompt("a\nb"), "a")
        s = d.short_prompt("x" * 200, 20)
        self.assertEqual(len(s), 20)
        self.assertTrue(s.endswith("…"))

    def test_prompts_only_with_show_prompts_and_masked(self):
        st = {"machines": [{"name": "marge", "os": "linux", "tasks": [{
            "checkout": "OCW-worktree-agent-aca62f4f05d964134", "command": "cargo test -p ocw-render",
            "state": "running", "started": 0}]}]}
        out = d.annotate_jobs(st, self._index(), mask=lambda s: s.replace("double", "<m>"))
        t = out["machines"][0]["tasks"][0]
        self.assertNotIn("prompt", t)
        self.assertEqual(t["description"], "Fix shadow – checking the ocw-render tests on marge")
        out = d.annotate_jobs(st, self._index(), mask=lambda s: s.replace("double", "<m>"), show_prompts=True)
        t = out["machines"][0]["tasks"][0]
        self.assertEqual(t["prompt"], "fix the <m> shadow")
        self.assertEqual(t["agent"], "Fix shadow")

    def test_jobs_carry_the_model_that_runs_them(self):
        class Models:
            def agent_model(self, ident):
                return "claude-sonnet-5-6" if "aca62f4f05d964134".startswith(ident) else None

            def coordinator_model(self, started=None):
                return "claude-opus-5-6" if started == 100 else None

            def branch_agent(self, branch):
                return {"my-feature": "aca62f4f05d964134"}.get(branch)

        def job(checkout, **kw):
            return dict({"checkout": checkout, "command": "cargo test", "state": "running"}, **kw)

        st = {"machines": [{"name": "marge", "os": "linux",
                            "tasks": [job("agent aca62f4f", started=100), job("main", started=100),
                                      job("main", started=None), job("OCW-merge", started=100),
                                      job("agent ffffffff", started=100), job("my-feature"),
                                      job("other-branch")],
                            "queue": {"queued": [job("OCW-worktree-agent-aca62f4f05d964134", since=100)]}}]}
        m = d.annotate_jobs(st, models=Models())["machines"][0]
        self.assertEqual([t.get("model") for t in m["tasks"]], ["Sonnet 5.6", "Opus 5.6", None, None, None, "Sonnet 5.6", None])
        self.assertEqual(m["queue"]["queued"][0]["model"], "Sonnet 5.6")
        self.assertEqual(m["queue"]["queued"][0]["model_id"], "claude-sonnet-5-6")

    def test_short_agent_label_matches(self):
        info = self._index().for_job("agent aca62f4f", 0)
        self.assertEqual(info.get("agent"), "Fix shadow")
        self.assertEqual(self._index().agent_for("agent aca62f4f"), "Fix shadow")

    def test_agent_description_from_meta_json(self):
        idx = d.PromptIndex(Path("/nonexistent"))
        idx.feed_meta("agent-acafa3212c0c9925a.meta.json", {
            "description": "Profile and speed up builds",
            "worktreePath": "/x/.claude/worktrees/agent-acafa3212c0c9925a"})
        # A nested agent inherits its parent's worktree: it never replaces the parent's task.
        idx.feed_meta("agent-a0738e2134321d605.meta.json", {
            "description": "Tenerife photos", "inheritedWorktreePath": "/x/.claude/worktrees/agent-acafa3212c0c9925a"})
        idx.feed_meta("agent-ab12cd34ef56ab78c.meta.json", {"description": "No worktree"})
        self.assertEqual(idx.agent_for("agent acafa321"), "Profile and speed up builds")
        self.assertEqual(idx.agent_for("OCW-worktree-agent-ab12cd34ef56ab78c"), "No worktree")
        self.assertIsNone(idx.agent_for("agent a0738e21"))
        self.assertIsNone(idx.agent_for("main"))


class DescribeTest(unittest.TestCase):
    """What a job is trying to achieve, from its command (one rule per test)."""

    def what(self, cmd):
        return d.describe_activities(d.classify_command(cmd), cmd)[0]

    def test_fmt_clippy_tests_workspace(self):
        self.assertEqual(self.what('cargo fmt --all --check && echo FMT_OK; cargo clippy --workspace --all-targets '
                                   '-- -D warnings 2>&1 | grep -E "^(error|warning)" -A12 | head -80; '
                                   'echo CLIPPY_DONE; cargo test --workspace 2>&1 | grep "test result"'),
                         "Checking formatting, clippy and all tests")

    def test_crates_filters_and_named_tests(self):
        self.assertEqual(self.what("cargo test -p ocw-render 2>&1 | tail -3"), "Checking the ocw-render tests")
        self.assertEqual(self.what("cargo test -p ocw-desktop audio 2>&1 | tail -60"),
                         "Checking the audio tests of ocw-desktop")
        self.assertEqual(self.what("cargo test -q -p ocw-render --test pilot_tunnel -- --nocapture"),
                         "Checking the pilot_tunnel test of ocw-render")
        self.assertEqual(self.what("cargo clippy -q -p ocw-render -p ocw-assets --all-targets -- -D warnings; "
                                   "cargo test -q -p ocw-render -p ocw-assets"),
                         "Checking clippy on ocw-render and ocw-assets and the tests of ocw-render and ocw-assets")
        self.assertEqual(self.what("cargo test -p a -p b -p c -p d"), "Checking the tests of a, b, c +1 more")
        self.assertEqual(self.what("cargo test --workspace --no-run 2>&1 | grep -E '^error'"),
                         "Checking the test build of the workspace")
        self.assertEqual(self.what("cargo check -q -p ocw-world --all-targets"), "Checking the build of ocw-world")

    def test_voice_features(self):
        self.assertEqual(self.what("CC=clang-21 CXX=clang++-21 cargo clippy --workspace --all-targets "
                                   "--features ocw-desktop/voice -- -D warnings"), "Checking clippy with voice")

    def test_wasm(self):
        cmd = "cargo check -p ocw-core -p ocw-sim --target wasm32-unknown-unknown 2>&1 | tail -5"
        self.assertEqual(self.what(cmd), "Browser (wasm) build check")
        self.assertEqual(self.what("make test-wasm"), "Browser (wasm) build check")
        self.assertEqual(self.what("make check"), "Checking formatting, clippy, all tests and the browser (wasm) build")

    def test_release_build_and_deploy(self):
        self.assertEqual(self.what("cargo build --release -p ocw-desktop 2>&1 | tail -3; ls -la target/release"),
                         "Release build of ocw-desktop")
        prelude = ' set -e D=/var/tmp/ocw put() { install -m $1 "$2" "$D/.$3.new" && mv -f "$D/.$3.new" "$D/$3"; }'
        self.assertEqual(self.what(prelude), "Release build for the kiosk deployment")
        self.assertEqual(self.what(prelude.replace("/var/tmp/ocw", "/tmp/ocw-deploy-test")),
                         "Release build for a test deployment")
        self.assertEqual(self.what("scripts/deploy-test.sh marge"), "Release build for the kiosk deployment")
        self.assertEqual(self.what("make deploy-test"), "Release build for the kiosk deployment")

    def test_world_builds_and_downloads(self):
        self.assertEqual(self.what("scripts/build-tenerife.sh 2>&1 | tail -4"), "Building the Tenerife world package")
        self.assertEqual(self.what("set -e; cargo build -q --release -p world-builder; scripts/build-liechtenstein.sh"
                                   " 2>&1 | tail -2; scripts/build-blackforest.sh 2>&1 | tail -3; "
                                   "scripts/build-tenerife.sh 2>&1 | tail -3"),
                         "Building the Liechtenstein, Black Forest and Tenerife world packages")
        self.assertEqual(self.what("scripts/fetch-pilot.sh tenerife 2>&1 | tail -3 && scripts/build-tenerife.sh"),
                         "Downloading the Tenerife source data (OSM, elevation); building the Tenerife world package")
        self.assertEqual(self.what("scripts/fetch-pilot.sh"), "Downloading the Liechtenstein source data (OSM, elevation)")
        self.assertEqual(self.what("scripts/fetch-imagery.sh liechtenstein > data/pilot/f.log 2>&1; tail -30 x"),
                         "Downloading Liechtenstein aerial imagery")
        self.assertEqual(self.what("target/release/world-builder package --pbf data/tenerife/x.osm.pbf --out t"),
                         "Building a world package for Tenerife")
        self.assertEqual(self.what("D=data/tenerife; for p in 1 2; do target/release/world-builder graph "
                                   "--pbf $D/c.osm.pbf; done"), "Inspecting the road graph for Tenerife")

    def test_scene_renders(self):
        self.assertEqual(self.what("scripts/render-scenes.sh --out o --only 'look-bf-*' "
                                   "--world blackforest=data/blackforest/blackforest.ocwpkg"),
                         "Rendering the look-bf-* scenes in Black Forest")
        self.assertEqual(self.what("scripts/render-scenes.sh --out o --only a,b,c,d"), "Rendering 4 scenes (a, b, …)")
        self.assertEqual(self.what("scripts/render-scenes.sh --out o --world tenerife=data/tenerife/tenerife.ocwpkg "
                                   "--scenes scripts/scenes-teide-tmp.toml"), "Rendering the teide scenes in Tenerife")
        self.assertEqual(self.what("export OCW_PROFILE=release; cargo build -q --release -p ocw-desktop; "
                                   "scripts/render-scenes.sh --out x"), "Rendering all scenes")

    def test_build_profile_and_sccache(self):
        self.assertEqual(self.what("~/.local/bin/sccache --zero-stats >/dev/null; scripts/build-profile.sh "
                                   "--label macos-sccache-warm --commands build,test --steps clean; "
                                   "~/.local/bin/sccache --show-stats | head -12"),
                         "Measuring a clean build with a warm sccache (build profiling: macos-sccache-warm, build, test)")
        self.assertEqual(self.what("scripts/build-profile.sh --label marge-baseline"),
                         "Measuring build times (build profiling: marge-baseline)")
        self.assertEqual(self.what("~/.local/bin/sccache --show-stats"), "sccache statistics")
        self.assertEqual(self.what("scripts/world-profile.sh --data ~/src/OCW/data --label before liechtenstein "
                                   "bf-north tenerife"),
                         "Measuring world build times of Liechtenstein, Black Forest north and Tenerife")

    def test_multiplayer_art_collect_runs(self):
        self.assertEqual(self.what("make test-multiplayer"), "Multiplayer test: server, kiosk and bot riders over QUIC")
        self.assertEqual(self.what("scripts/test-multiplayer.sh"),
                         "Multiplayer test: server, kiosk and bot riders over QUIC")
        self.assertEqual(self.what("make art-render DAY=2026-11-13"), "Art project: rendering the day videos")
        self.assertEqual(self.what("scripts/collect-test-output.sh"),
                         "Collecting the test output into the build history")
        self.assertEqual(self.what(".claude/skills/run-ocw/drive.sh shot-wayland /tmp/x.jpg 10 -- --bots 2"),
                         "Screenshot run on Wayland")
        self.assertEqual(self.what(".claude/skills/run-ocw/drive.sh video /tmp/x.mp4 6"),
                         "Recording a test ride video on X11")
        self.assertEqual(self.what("make test-screenshot-wayland"), "Screenshot smoke test on Wayland")
        self.assertEqual(self.what('scripts/measure.py --label "client tenerife 4 bots" -- x'),
                         "Measuring performance: client tenerife 4 bots")

    def test_cleanup_of_checkouts(self):
        self.assertEqual(self.what("rm -rf ~/src/OCW-worktree-agent-a1 ~/src/OCW-worktree-agent-b2"),
                         "Cleaning up 2 old checkouts")
        self.assertEqual(self.what("rm -rf ~/src/OCW-worktree-agent-a1"), "Cleaning up an old checkout")
        self.assertEqual(self.what("rm -rf /tmp/x; cargo test -p ocw-sim"), "Checking the ocw-sim tests")

    def test_windows_commands(self):
        self.assertEqual(self.what('cmd /c "cargo test -p ocw-core -p ocw-sim > quick.log 2>&1"; '
                                   'Write-Output "rc=$LASTEXITCODE"; $p=0'),
                         "Checking the tests of ocw-core and ocw-sim")
        self.assertEqual(self.what('cargo clippy -q -p ocw-assets --all-targets -- -D warnings 2>&1 | '
                                   'Select-Object -Last 5; "clippy exit $LASTEXITCODE"'),
                         "Checking clippy on ocw-assets")

    def test_python_dashboard_and_release_version(self):
        self.assertEqual(self.what('python3 -m unittest discover -s tools/build-dashboard -p "test_*.py" 2>&1 | tail -1'),
                         "Build dashboard tests")
        self.assertEqual(self.what("python3 tools/build-dashboard/test_dashboard.py"), "Build dashboard tests")
        self.assertEqual(self.what("make test-release-version && make -s version-next"),
                         "Testing the release version bump")
        self.assertEqual(self.what("OCW_FEATURES=ocw-desktop/voice scripts/build-macos-app.sh 2>&1 | tail -3"),
                         "Building the macOS app with voice")

    def test_unknown_and_trivial(self):
        self.assertEqual(self.what("echo hello-from-build; uname -s"), "Connection test")
        self.assertEqual(self.what("bash target/agent/checks3.sh"), "Running checks3.sh")
        self.assertEqual(self.what("frobnicate --x"), "Running frobnicate")

    def test_cut_marker_commands(self):
        # remote.sh cuts marker commands at 200 characters ("..."), the process view at 90 ("…").
        self.assertEqual(self.what("cargo clippy --workspace --all-targets -- -D warnings; cargo test -p ocw-world "
                                   "-p ocw-worl..."), "Checking clippy and the ocw-world tests")
        self.assertEqual(self.what("set -e; grep x log; OCW_NO_CALIBRATE=1 scripts/build-blackforest.s..."),
                         "Building the Black Forest world package")
        self.assertEqual(self.what("cargo fmt --all --check; (scripts/fe..."), "Checking formatting")
        self.assertEqual(self.what("scripts/render-scenes.sh --out o --only \"a-1,b-2,c-..."),
                         "Rendering the a-1 and b-2 scenes")

    def test_quotes_and_subshells_do_not_split(self):
        self.assertEqual(d._shell_steps('grep -E "a|b;c" x | tail; d=$(mktemp -d && echo) && cargo fmt'),
                         ['grep -E "a|b;c" x', "d=$(mktemp -d && echo)", "cargo fmt"])
        self.assertEqual(d._shell_steps("(a > l 2>&1; b) & (c)"), ["a > l 2>&1", "b", "c"])


class TaskLabelTest(unittest.TestCase):
    """Task labels (OCW_REMOTE_LABEL, v1.26.0): what a job is, not its command's start."""
    SWEEP = ("ocw_rc=0; { command -v python3 >/dev/null 2>&1 && python3 scripts/sweep_target.py stamp target; } || true; "
             "ocw_s=$(date +%s); ( cargo nextest run -p ocw-core -p ocw-sim ); ocw_x=$?; "
             "echo \"@@step tests-a/nextest $ocw_x $(($(date +%s) - ocw_s))\"; [ $ocw_x = 0 ] || ocw_rc=1; "
             "ocw_s=$(date +%s); ( cargo test --doc -p ocw-core ); ocw_x=$?; echo \"@@step tests-b/doc")

    def test_remote_sh_writes_the_label_into_the_marker_json(self):
        import subprocess
        remote = Path(__file__).resolve().parents[2] / "scripts" / "remote.sh"
        snippet = ('source <(sed -n "/^task_label()/,/^}/p;/^json_str()/p" "$R"); l=$(task_label); '
                   'printf \'{"command":"x",%s"kind":"merge"}\' "$([ -n "$l" ] && printf \'"label":%s,\' "$(json_str "$l")")"')
        env = dict(__import__("os").environ, R=str(remote))
        out = subprocess.run(["bash", "-c", snippet], capture_output=True, text=True,
                             env=dict(env, OCW_REMOTE_LABEL='merge check a/b: "x" \\ y\n' + "z" * 200)).stdout
        lab = json.loads(out)["label"]
        self.assertTrue(lab.startswith('merge check a/b: "x" \\ y '))
        self.assertLessEqual(len(lab), 120)
        none = subprocess.run(["bash", "-c", snippet], capture_output=True, text=True,
                              env=dict(env, OCW_REMOTE_LABEL="")).stdout
        self.assertNotIn("label", json.loads(none))

    def test_parse_marker_keeps_the_label_and_the_queue_carries_it(self):
        m = d.parse_marker(json.dumps({"pid": 1, "start": 5, "state": "waiting", "command": "x", "kind": "merge",
                                       "label": "merge check b: tests-a + tests-b"}))
        self.assertEqual(m["task_label"], "merge check b: tests-a + tests-b")
        self.assertIsNone(d.parse_marker('{"pid": 1, "start": 5}')["task_label"])
        m.update(label="fix-x", elapsed=3)
        q = d.queue_from_markers([m], 2)
        self.assertEqual(q["queued"][0]["label"], "merge check b: tests-a + tests-b")

    def test_label_is_the_description(self):
        out = d.describe_job(self.SWEEP, "marge", "linux", label="merge check merge/ocwbuild-machine: tests-a + tests-b")
        self.assertEqual(out["description"], "merge check merge/ocwbuild-machine: tests-a + tests-b on marge")
        self.assertIn("Command: ocw_rc=0;", out["description_detail"])

    def test_fallback_skips_the_boilerplate(self):
        out = d.describe_job(self.SWEEP, "marge", "linux")["description"]
        self.assertNotIn("sweep_target", out)
        self.assertNotIn("the run tests", out)
        self.assertTrue(out.startswith("Check, parts tests-a + tests-b (Checking"), out)
        self.assertEqual(d.describe_job("cargo test --workspace", "marge", "linux")["description"],
                         "Checking all tests on marge")
        step = ("OCW_TP_NAME=blackforest-north-cb-20261220 OCW_TP_DATA=$HOME/x scripts/two-pass/step.sh "
                "scripts/two-pass/blackforest-north.conf roads")
        self.assertEqual(d.describe_job(step, "leela", "linux")["description"],
                         "Building the blackforest-north-cb-20261220 world, step roads on leela")
        self.assertIn("scenes", d.describe_job("scripts/render-scenes.sh --scenes scripts/scenes-x.toml",
                                               "marge", "linux")["description"])


class DescribeJobTest(unittest.TestCase):
    """The sentence: purpose (agent task or commit) – what – machine."""

    def test_agent_task_is_the_purpose(self):
        out = d.describe_job("scripts/build-profile.sh --label macos-baseline", "macos", "macos",
                             agent="Profile and speed up builds")
        self.assertEqual(out["description"],
                         "Profile and speed up builds – measuring build times (build profiling: macos-baseline) on macOS")
        self.assertIn("Agent task: Profile and speed up builds", out["description_detail"])
        self.assertIn("Command: scripts/build-profile.sh --label macos-baseline", out["description_detail"])
        self.assertIn("Machine: macos (macOS)", out["description_detail"])

    def test_commit_is_the_purpose_of_checks_only(self):
        out = d.describe_job("cargo clippy --workspace -- -D warnings; cargo test --workspace", "macos", "macos",
                             commit="Merge wheels on the road")
        self.assertEqual(out["description"], "Merge wheels on the road – checking clippy and all tests on macOS")
        self.assertIn("Checking the commit: Merge wheels on the road", out["description_detail"])
        out = d.describe_job("scripts/build-tenerife.sh", "marge", "linux", commit="Merge wheels on the road")
        self.assertEqual(out["description"], "Building the Tenerife world package on marge")

    def test_names_stay_capitalised_and_length_is_capped(self):
        out = d.describe_job("scripts/build-tenerife.sh", "marge", "linux", agent="Tenerife road surfaces")
        self.assertEqual(out["description"], "Tenerife road surfaces – building the Tenerife world package on marge")
        out = d.describe_job("make test-wasm", "Win11Builder", "windows", agent="x" * 300)
        self.assertLessEqual(len(out["description"]), d.DESC_MAX)
        self.assertTrue(out["description"].endswith(" – browser (wasm) build check on Win11Builder"))
        out = d.describe_job("cargo test " + " ".join("-p crate%d" % i for i in range(40)), "m", "linux",
                             agent="y" * 200)
        self.assertLessEqual(len(out["description"]), d.DESC_MAX)

    def test_commit_log_picks_the_commit_before_the_job(self):
        log = d.CommitLog(None)
        log.commits = [(2000, "Merge wheels on the road"), (1000, "Spec 2.45")]
        self.assertEqual(log.at(2500), "Merge wheels on the road")
        self.assertEqual(log.at(1500), "Spec 2.45")
        self.assertEqual(log.at(None), "Merge wheels on the road")
        self.assertIsNone(log.at(10))

    def test_annotate_jobs_main_checkout_queue_and_masking(self):
        log = d.CommitLog(None)
        log.commits = [(100, "Merge fix from 10.1.2.3")]
        st = {"machines": [{"name": "macos", "os": "macos",
                            "tasks": [{"checkout": "main", "command": "cargo test --workspace", "state": "running",
                                       "started": 200},
                                      {"checkout": "other", "command": None, "state": "running"}],
                            "queue": {"queued": [{"checkout": "agent ffffffff", "command": "make test-wasm",
                                                  "since": 300}]}}]}
        out = d.annotate_jobs(st, d.PromptIndex(Path("/nonexistent")), log, mask=d.Masker())
        t, nocmd = out["machines"][0]["tasks"]
        self.assertEqual(t["description"], "Merge fix from <address> – checking all tests on macOS")
        self.assertNotIn("description", nocmd)
        q = out["machines"][0]["queue"]["queued"][0]
        self.assertEqual(q["description"], "Browser (wasm) build check on macOS")


class DiskWatchAndQuestionsTest(unittest.TestCase):
    """Disk watcher, janitor and open-questions parts of the status (v2.63)."""

    def test_posix_disks_home_and_checkouts(self):
        same = d.parse_disks_posix(["/dev/a 1000 760 240 76% /"], ["/dev/a 1000 760 240 76% /"])
        self.assertEqual([(x["name"], x["role"], x["pct"]) for x in same["disks"]], [("home", "home, checkouts", 76.0)])
        two = d.parse_disks_posix(["/dev/a 1000 100 900 10% /"], ["/dev/b 2000 1800 200 90% /src"])
        self.assertEqual([(x["name"], x["role"]) for x in two["disks"]], [("home", "home"), ("src", "checkouts")])
        self.assertEqual(two["disk_pct"], 90.0)  # the janitor looks at the checkouts' disk
        self.assertEqual(d.parse_disks_posix([], [])["disks"], [])

    def test_poll_script_names_the_checkouts_directory(self):
        s = d.posix_script(d.LINUX_SCRIPT, "~/src/OCW")
        self.assertIn('df -Pk "$HOME"\'/src\'', s)
        self.assertNotIn("@SRC@", d.posix_script(d.MACOS_SCRIPT, "/data/OCW"))

    def test_windows_watches_the_checkout_drive_and_c(self):
        data = {"disks": [{"name": "B", "used": 80, "free": 20}, {"name": "C", "used": 95, "free": 5},
                          {"name": "D", "used": 1, "free": 1}]}
        out = d.parse_windows(json.dumps(data), "B:\\src\\OCW")
        self.assertEqual([(x["name"], x["role"], x["pct"]) for x in out["disks"]],
                         [("B:", "checkouts", 80.0), ("C:", "system", 95.0)])
        self.assertEqual(out["disk_pct"], 80.0)

    def test_status_alerts_janitor_questions_and_text(self):
        import spec_questions
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            spec = Path(tmp) / "SPECIFICATION.md"
            spec.write_text("### Phase 12 – Collisions\n\n#### 12J – Open questions (for the user)\n\n"
                            "- **Q1 – Defaults:** collisions on by default (proposal), or off?\n"
                            "- **Q2 – Bots: decided (2026-11-13):** perfect.\n", encoding="utf-8")
            qs = spec_questions.SpecQuestions(spec)
            m = {"name": "Win11Builder", "os": "windows", "online": True, "polled_at": 0,
                 "disks": [{"name": "C:", "role": "system", "pct": 93.5, "free": 5 << 30}]}
            st = d.summarize([m], qs)
        self.assertEqual(st["overview"]["questions_open"], 1)
        self.assertEqual(st["questions"]["groups"][0]["items"][0]["proposal"], "collisions on by default")
        self.assertEqual(st["alerts"][0]["machine"], "Win11Builder")
        self.assertEqual(st["janitor"]["mode"], "off")
        text = d.format_text(st)
        self.assertIn("ALERT Win11Builder: disk C: 94 % full", text)
        self.assertIn("disk C: 94% (5.0 GiB free)", text)
        self.assertIn("Open questions (SPECIFICATION.md): 1 open, 1 decided", text)
        self.assertIn("Q1 Defaults", text)
        self.assertIn("proposal: collisions on by default", text)
        self.assertNotIn("Q2 Bots", text)  # decided ones only counted

    def test_merge_slot_shape(self):
        def mk(pid, start, state, branch, **kw):
            x = json.loads(marker(pid, start, state)); x.update(kind="merge", branch=branch, **kw)
            return dict(d.parse_marker(json.dumps(x)), label="merge", elapsed=600)
        free = d.queue_from_markers([], 2)["merge_slot"]
        self.assertEqual(free, {"busy": False, "branch": None, "since": None, "elapsed": None, "waiting": []})
        busy = d.queue_from_markers([mk(1, 10, "running", "fix-a")], 2)["merge_slot"]
        self.assertEqual((busy["busy"], busy["branch"], busy["since"], busy["waiting"]), (True, "fix-a", 10, []))
        q = d.queue_from_markers([mk(1, 10, "running", "fix-a"), mk(3, 40, "waiting", "fix-c"),
                                  mk(2, 20, "waiting", "fix-b")], 2)["merge_slot"]
        self.assertEqual([(w["branch"], w["since"]) for w in q["waiting"]], [("fix-b", 20), ("fix-c", 40)])
        self.assertEqual(q["branch"], "fix-a")
