#!/usr/bin/env python3
"""Deploy servers (role "deploy", spec 11.6, dashboard 1.11.0) are never
build machines: no scheduling, slots, janitor, remote-gc, battery probe;
the dashboard polls only their health and shows them apart; an entry not
set up is never reached; a non-standard SSH port is used."""

from __future__ import annotations

import io
import os
import sys
import tempfile
import time
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import battery  # noqa: E402
import build_machines  # noqa: E402
import dashboard as d  # noqa: E402
import deploy_servers as dsv  # noqa: E402
import janitor  # noqa: E402
import remote_gc  # noqa: E402

TOML = """
[defaults]
port = 22
slots = 3

[[machine]]
name = "marge"
os = "linux"
roles = ["build", "test"]
host = "marge.test"

[[machine]]
name = "pub"
os = "linux"
roles = ["deploy"]
host = "pub.test"
port = 2222
user = "ocwdeploy"
identity_file = "k"
data_root = "/srv/ocw"
game_domain = "play.example.test"
art_domain = "art.example.test"

[[machine]]
name = "later"
os = "linux"
roles = ["deploy"]
enabled = false
host = "TODO.invalid"
"""

POLL = """@@home
/home/ocwdeploy
@@nproc
2
@@loadavg
0.10 0.20 0.30 1/100 1234
@@uptime
3600.5 100.0
@@meminfo
MemTotal:        4000000 kB
MemAvailable:    3000000 kB
SwapTotal:             0 kB
SwapFree:              0 kB
@@dfroot
/dev/vda1 40000000 10000000 30000000 25% /
@@dfdata
/dev/vdb1 500000000 450000000 50000000 90% /srv/ocw
@@services
ocw-server active enabled
caddy failed enabled
livekit inactive not-found
nftables active enabled
@@health
{"generated_unix": @GEN@, "certs": {"game": {"days_left": 70}, "art": {"days_left": 5}}, "join": true,
 "syncs": {"art": {"at": 1700000000, "ok": true}}}
@@now
1700000000
@@end
"""


def machines(text=TOML):
    defaults, ms = d.parse_machines(text)
    return [d.Machine(m, defaults, Path("/cfg")) for m in ms]


class RoleTests(unittest.TestCase):
    def test_is_deploy(self):
        self.assertTrue(dsv.is_deploy(["deploy"]))
        self.assertTrue(dsv.is_deploy(["build", "Deploy"]))
        self.assertTrue(dsv.is_deploy('["deploy"]'))
        self.assertFalse(dsv.is_deploy(["deployment-notes", "build"]))
        self.assertFalse(dsv.is_deploy(None))
        self.assertTrue(dsv.is_deploy({"deploy": True}))

    def test_machine_fields(self):
        ms = {m.name: m for m in machines()}
        pub = ms["pub"]
        self.assertTrue(pub.deploy)
        self.assertFalse(ms["marge"].deploy)
        self.assertEqual((pub.slots, ms["marge"].slots), (0, 3))
        self.assertEqual(pub.port, 2222)
        self.assertEqual(pub.data_root, "/srv/ocw")
        self.assertIn("play.example.test", pub.secrets())  # domains are masked like hosts
        self.assertIsNone(pub.setup_issue)
        self.assertIn("enabled = false", ms["later"].setup_issue)
        self.assertEqual([m.name for m in dsv.build_only(list(ms.values()))], ["marge"])

    def test_ssh_uses_the_port(self):
        pub = {m.name: m for m in machines()}["pub"]
        argv = d.ssh_argv(pub, None)
        self.assertEqual(argv[argv.index("-p") + 1], "2222")
        self.assertEqual(argv[-1], "ocwdeploy@pub.test")

    def test_ssh_via_another_machine(self):
        """ssh_via: through the other machine's SSH to its loopback (no
        forward for this one's port); the other one's own ssh unchanged."""
        text = TOML + '\n[[machine]]\nname = "pub-box"\nos = "linux"\nroles = ["deploy"]\nhost = "pub.test"\n' \
            'port = 2223\nuser = "root"\nidentity_file = "k"\nssh_via = "pub"\n'
        ms = {m.name: m for m in d.link_via(machines(text))}
        box, pub = ms["pub-box"], ms["pub"]
        self.assertIs(box.via, pub)
        argv = d.ssh_argv(box, None)
        self.assertEqual(argv[argv.index("-p") + 1], "2223")
        self.assertEqual(argv[-1], "root@pub.test")
        proxy = [a for a in argv if a.startswith("ProxyCommand=")]
        self.assertEqual(len(proxy), 1)
        self.assertIn("-p 2222", proxy[0])
        self.assertIn("-W 127.0.0.1:%p ocwdeploy@pub.test", proxy[0])
        self.assertFalse(any(a.startswith("ProxyCommand=") for a in d.ssh_argv(pub, None)))
        # An unknown via or a chain is not followed.
        bad = {m.name: m for m in d.link_via(machines(text.replace('ssh_via = "pub"', 'ssh_via = "nope"')))}
        self.assertIsNone(bad["pub-box"].via)

    def test_placeholders(self):
        for host in ("TODO.invalid", "deploy.example.org", "x.invalid", "192.0.2.4", ""):
            self.assertIsNotNone(dsv.setup_issue({"host": host}), host)
        self.assertIsNone(dsv.setup_issue({"host": "pub.example-host.de"}))
        self.assertIsNotNone(dsv.setup_issue({"host": "a.test", "identity_file": "TODO_key"}))


class PollTests(unittest.TestCase):
    def test_parse(self):
        st = dsv.parse(POLL.replace("@GEN@", str(int(time.time()))))
        self.assertEqual(st["mem_total"], 4000000 * 1024)
        self.assertEqual([x["name"] for x in st["disks"]], ["system", "data"])
        self.assertEqual(st["disks"][1]["pct"], 90.0)
        self.assertEqual(set(st["services"]), {"ocw-server", "caddy", "nftables"})  # livekit not installed
        self.assertEqual(st["health"]["certs"]["game"]["days_left"], 70)

    def test_problems(self):
        st = dict(dsv.parse(POLL.replace("@GEN@", str(int(time.time() - 3600)))), name="pub", online=True)
        p = "\n".join(dsv.problems(st))
        self.assertIn("caddy is failed", p)
        self.assertIn("disk data 90 % full", p)
        self.assertIn("art certificate ends in 5 days", p)
        self.assertIn("health report is 60 min old", p)
        self.assertNotIn("ocw-server", p)
        self.assertEqual(dsv.problems({"name": "later", "online": False, "not_set_up": True}), [])

    def test_script_quotes_the_data_root(self):
        s = dsv.script("/srv/o'cw")
        self.assertTrue(s.startswith("/bin/sh -c "))
        self.assertIn("ocw-server caddy livekit", s)

    def test_not_set_up_is_never_polled(self):
        later = {m.name: m for m in machines()}["later"]
        st = d.poll_machine(later)  # would fail on ssh; must return at once
        self.assertEqual((st["online"], st["not_set_up"], st["deploy"]), (False, True, True))

    def test_split_and_status(self):
        ms = machines()
        states = [{"name": "marge", "online": True, "queue": {"total": 3, "used": 0, "waiting": 0}},
                  dict(dsv.parse(POLL.replace("@GEN@", str(int(time.time())))), name="pub", online=True, deploy=True),
                  {"name": "later", "online": False, "not_set_up": True, "deploy": True,
                   "error": "not set up yet (enabled = false in machines.toml)"}]
        build, servers = dsv.split(states, ms)
        self.assertEqual([s["name"] for s in build], ["marge"])
        self.assertEqual([s["name"] for s in servers], ["pub", "later"])
        status = d.summarize(build)
        dsv.add_status(status, servers)
        self.assertEqual(status["overview"]["machines"], 1)
        self.assertEqual(status["overview"]["slots_total"], 3)
        self.assertEqual([s["name"] for s in status["deploy_servers"]], ["pub", "later"])
        self.assertTrue(any("caddy" in a["text"] for a in status["alerts"]))
        text = "\n".join(dsv.text_lines(servers))
        self.assertIn("deploy servers (never build or test)", text)
        self.assertIn("not set up yet", text)

    def test_dashboard_snapshot_keeps_deploy_apart(self):
        ms = machines()
        dash = d.Dashboard(ms, use_control=False)
        dash.state["pub"] = dict(dsv.parse(POLL.replace("@GEN@", str(int(time.time())))), name="pub", online=True, deploy=True, os="linux")
        snap = dash.snapshot()
        self.assertEqual([m["name"] for m in snap["machines"]], ["marge"])
        self.assertEqual({m["name"] for m in snap["deploy_servers"]}, {"pub", "later"})
        self.assertEqual([s["name"] for s in dash.states()], ["marge"])  # the janitor's input


class NeverBuildOrCleanTests(unittest.TestCase):
    def test_janitor_never_lists_or_cleans_a_deploy_server(self):
        ms = machines()
        calls = []
        jan = janitor.Janitor(ms, Path("/nonexistent"), None, "on", lambda *a, **k: calls.append(a) or "")
        self.assertEqual(set(jan.machines), {"marge"})
        states = [{"name": "pub", "online": True, "disk_pct": 99, "disks": [{"role": "checkouts", "free": 1}]}]
        self.assertEqual(jan.pick(states), (None, None))
        pub = {m.name: m for m in ms}["pub"]
        with self.assertRaises(dsv.NotForDeployServers):
            janitor.inventory(lambda *a, **k: "", pub)
        with self.assertRaises(dsv.NotForDeployServers):
            janitor.run_ops(lambda *a, **k: "", pub, ["target|OCW-x"])
        self.assertEqual(calls, [])

    def test_remote_gc_refuses_and_skips_deploy_servers(self):
        with tempfile.TemporaryDirectory() as t:
            (Path(t) / "machines.toml").write_text(TOML)
            err = io.StringIO()
            with redirect_stderr(err), redirect_stdout(io.StringIO()):
                rc = remote_gc.main(["--config", t, "pub"])
            self.assertEqual(rc, 2)
            self.assertIn("deploy server(s), never cleaned", err.getvalue())
            with redirect_stderr(io.StringIO()), redirect_stdout(io.StringIO()):
                self.assertEqual(remote_gc.main(["--config", t, "--branch", "x", "--dry-run", "later"]), 2)
        self.assertIn("except the deploy servers", remote_gc.__doc__)

    def test_build_machines_never_enable_a_deploy_server(self):
        pub = {m.name: m for m in machines()}["pub"]
        with tempfile.TemporaryDirectory() as t:
            bm = build_machines.BuildMachines(Path(t) / "build-machines.toml", None)
            e = bm.effective(pub)
            self.assertEqual((e["enabled"], e["slots"]), (False, 0))
            with self.assertRaises(ValueError):
                bm.update(pub, enabled=True)
            with self.assertRaises(ValueError):
                bm.update(pub, slots=2)

    def test_battery_monitor_skips_deploy_servers(self):
        mon = battery.BatteryMonitor(machines(), lambda *a: "")
        self.assertEqual([m.name for m in mon.machines], ["marge"])


if __name__ == "__main__":
    unittest.main()
