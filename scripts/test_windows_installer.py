#!/usr/bin/env python3
"""The Windows installer's sources (spec 11.7), checked on every system:

    python3 scripts/test_windows_installer.py

The package is built and tried on the Windows build machine
(scripts/release-windows.ps1, scripts/windows-installer-test.ps1); here what
can go wrong without anyone seeing it there: a changed UpgradeCode, a file
staged but not installed, a text missing in one language, a program the
closing step does not know, a private font, a condition that would delete a
rider's data in an upgrade.
"""

import re
import shutil
import subprocess
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PKG = ROOT / "packaging" / "windows"
NS = "{http://wixtoolset.org/schemas/v4/wxs}"
WXL = "{http://wixtoolset.org/schemas/v4/wxl}"

# The program's identity on every rider's computer. NEVER change it: Windows
# would install the next version beside the old one.
UPGRADE_CODE = "845139E5-1148-4CD4-AB06-D7854495624C"

# What a release's folder has to have, whatever layout.txt says.
NEEDED = {"ocw-desktop.exe", "ocw-studio.exe", "world-builder.exe", "ocw-server.exe",
          "secrets.example.toml", "README-windows.txt", "LICENSE-MIT", "LICENSE-APACHE",
          "THIRD-PARTY-NOTICES.txt",
          "materials/manifest.toml", "materials/plants.toml", "materials/CREDITS.md", "materials/*.ktx2"}


def text(p):
    return p.read_text(encoding="utf-8")


def without_wix_ifs(xml):
    """WiX's <?if?> lines are no elements for ElementTree; they go, with both
    branches kept."""
    return re.sub(r"<\?(if|endif|else|elseif)\b[^>]*\?>", "", xml)


def layout():
    rows = []
    for line in text(PKG / "layout.txt").splitlines():
        if not line.strip() or line.startswith("#"):
            continue
        feature, staged, source = line.split()
        rows.append((feature.lstrip("?"), staged, source, feature.startswith("?")))
    return rows


def stage(tree, out, voice=False):
    """What release-windows.ps1 does with layout.txt (the same rules)."""
    for _, staged, source, optional in layout():
        if optional and not voice:
            continue
        files = sorted(tree.glob(source))
        if not files:
            raise FileNotFoundError(source)
        for f in files:
            to = (out / staged).parent / f.name
            to.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(f, to)


class Package(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.wxs_text = text(PKG / "OpenCyclingWorld.wxs")
        cls.wxs = ET.fromstring(without_wix_ifs(cls.wxs_text))
        cls.ui = ET.fromstring(text(PKG / "Ui.wxs"))
        cls.package = cls.wxs.find(f"{NS}Package")
        cls.release = text(ROOT / "scripts" / "release-windows.ps1")

    def all(self, tag):
        return list(self.wxs.iter(NS + tag))

    def feature_of_files(self):
        """Staged name -> feature, from the package's groups."""
        group_feature = {}
        for f in self.all("Feature"):
            for ref in f.findall(f"{NS}ComponentGroupRef"):
                group_feature[ref.get("Id")] = f.get("Id")
        out = {}
        for g in self.all("ComponentGroup"):
            for f in g.iter(NS + "File"):
                if f.get("Source").startswith("$(Stage)\\"):
                    out[f.get("Source")[len("$(Stage)\\"):].replace("\\", "/")] = group_feature[g.get("Id")]
            for f in g.iter(NS + "Files"):
                self.assertEqual(f.get("Include"), "$(Stage)\\materials\\**")
                self.assertEqual(f.get("Directory"), "MATERIALS")
                out["materials/**"] = group_feature[g.get("Id")]
        return out

    def test_the_identity_never_changes(self):
        self.assertEqual(self.package.get("UpgradeCode"), UPGRADE_CODE)
        self.assertEqual(self.wxs_text.count("UpgradeCode="), 1)
        self.assertEqual(self.package.get("Name"), "Open Cycling World")
        self.assertEqual(self.package.get("Manufacturer"), "newk it GmbH")

    def test_the_version_is_the_workspace_version(self):
        self.assertEqual(self.package.get("Version"), "$(Version)")
        m = re.search(r"(?ms)^\[workspace\.package\].*?^version\s*=\s*\"(\d+\.\d+\.\d+)\"", text(ROOT / "Cargo.toml"))
        self.assertTrue(m, "Cargo.toml has no X.Y.Z version")
        major, minor, patch = map(int, m[1].split("."))
        self.assertTrue(major <= 255 and minor <= 255 and patch <= 65535)
        # The script reads it with this very pattern.
        self.assertIn(r"""'(?ms)^\[workspace\.package\].*?^version\s*=\s*"(\d+\.\d+\.\d+)"'""", self.release)
        self.assertIn("Version=$msiVersion", self.release)

    def test_every_variable_is_given(self):
        used = set(re.findall(r"\$\((\w+)\)", self.wxs_text + text(PKG / "Ui.wxs")))
        given = set(re.findall(r"\"(\w+)=\$", self.release))
        self.assertEqual(used - given, set())

    def test_staged_is_packaged(self):
        """No staged file forgotten, none packaged that is not staged, each
        in the feature layout.txt names."""
        packaged = self.feature_of_files()
        rows = {}
        for feature, staged, _, _ in layout():
            rows["materials/**" if staged.startswith("materials/") else staged] = feature
        self.assertEqual(rows, packaged)
        self.assertEqual(NEEDED - {r[1] for r in layout()}, set())
        # The optional ones are inside the package's <?if?> too.
        cond = re.search(r"<\?if \$\(VoiceServer\) = 1 \?>(.*?)<\?endif \?>", self.wxs_text, re.S)[1]
        for _, staged, _, optional in layout():
            self.assertEqual(optional, f"$(Stage)\\{staged}\"" in cond, staged)

    def test_staging_a_made_up_build(self):
        with tempfile.TemporaryDirectory(prefix="ocw-installer-") as d:
            tree, out = Path(d, "tree"), Path(d, "out")
            for _, _, source, _ in layout():
                for name in ([source.replace("*", x) for x in ("grass", "asphalt")] if "*" in source else [source]):
                    p = tree / name
                    p.parent.mkdir(parents=True, exist_ok=True)
                    p.write_text(name)
            # Beside them, what must not come along.
            for name in ("assets/materials/.stamp", "assets/materials/fetch.log", "config/fonts/brand/gobold-uplow.otf",
                         "target/release/ocw-bot.exe", "target/release/ocw-server.pdb"):
                p = tree / name
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_text("no")
            stage(tree, out)
            got = {p.relative_to(out).as_posix() for p in out.rglob("*") if p.is_file()}
            want = {n for n in NEEDED if "*" not in n} | {"materials/grass.ktx2", "materials/asphalt.ktx2"}
            self.assertEqual(got, want)
            (tree / "target/release/ocw-server.exe").unlink()
            with self.assertRaises(FileNotFoundError):
                stage(tree, out)
        for s in (r"Where-Object { $_ -and $_ -notlike '#*' }", "if ($r.Optional -and -not $VoiceServer) { Write-Output \"  left out: $($r.As) (-VoiceServer)\"; continue }",
                  "throw \"nothing to stage for $($r.From)\""):
            self.assertIn(s, self.release, "release-windows.ps1 no longer stages like this test")

    def test_the_sources_in_git_exist(self):
        for _, _, source, _ in layout():
            if not source.startswith(("target/", "assets/materials/")):
                self.assertTrue((ROOT / source).is_file(), source)

    def test_no_private_font_no_world_no_secret(self):
        for p in list(PKG.iterdir()):
            if p.suffix in (".wxs", ".wxl", ".cs"):
                self.assertNotRegex(text(p).lower(), "gobold")
        for _, staged, source, _ in layout():
            self.assertNotRegex((staged + source).lower(), r"gobold|\.otf|\.ttf|fonts/|\.ocwpkg|worlds/|/secrets\.toml|ocw\.toml")
        # And the script refuses them by name.
        pattern = re.search(r"-match '\(\?i\)([^']+)'", self.release)[1]
        for name, bad in (("gobold-uplow.otf", True), ("Gobold.dat", True), ("a.ttf", True), ("x.ocwpkg", True),
                          ("grass.ktx2", False), ("ocw-desktop.exe", False)):
            self.assertEqual(bool(re.search(pattern, name, re.I)), bad, name)

    def test_both_languages_say_the_same(self):
        langs = {}
        for name in ("en-US", "de-DE"):
            raw = (PKG / f"{name}.wxl").read_text(encoding="utf-8")
            raw.encode("cp1252")  # an MSI has one code page
            root = ET.fromstring(raw)
            self.assertEqual(root.get("Culture"), name)
            strings = [(s.get("Id"), s.get("Value")) for s in root.iter(WXL + "String")]
            langs[name] = dict(strings)
            self.assertEqual(len(strings), len(langs[name]), "a key twice")
            self.assertTrue(all(v.strip() for v in langs[name].values()))
        en, de = langs["en-US"], langs["de-DE"]
        self.assertEqual(en.keys(), de.keys())
        for k in en:
            for pat in (r"\[\w+\]", r"\{\\\w+\}", r"ALLUSERS=\S+"):
                self.assertEqual(re.findall(pat, en[k]), re.findall(pat, de[k]), k)
            self.assertEqual(en[k].count("&"), de[k].count("&"), k)
        # Every text used is ours or WiX's, and every one of ours is used.
        used = set(re.findall(r"!\(loc\.(\w+)\)", self.wxs_text + text(PKG / "Ui.wxs")))
        wix = {"WelcomeDlg_Title", "WixUIBack", "WixUINext", "WixUICancel", "VerifyReadyDlgInstall", "VerifyReadyDlgInstallTitle"}
        self.assertEqual(used - set(en), wix)
        self.assertEqual({k for k in set(en) - used}, {"MaintenanceTypeDlgRemoveDisabledText"})

    def test_an_upgrade_never_deletes_data(self):
        actions = {a.get("Id"): a for a in self.all("CustomAction")}
        delete = actions["DeleteData"]
        self.assertEqual(delete.get("ExeCommand"), '--delete "[OCWDELETE]" --upgrading "[UPGRADINGPRODUCTCODE]"')
        self.assertEqual((delete.get("Execute"), delete.get("Impersonate")), ("commit", "yes"))
        runs = [c for s in self.all("InstallExecuteSequence") for c in s if c.get("Action") == "DeleteData"]
        self.assertEqual([c.get("Condition") for c in runs], ['REMOVE="ALL" AND NOT UPGRADINGPRODUCTCODE'])
        # Nothing else in the package deletes a file that is not its own.
        for tag in ("RemoveFile", "RemoveFolder", "RemoveFolderEx", "RemoveRegistryKey"):
            self.assertEqual(self.all(tag), [], tag)
        for a in actions.values():
            self.assertNotIn(a.get("Execute"), ("deferred", "rollback"))
        default = [p.get("Value") for p in self.all("Property") if p.get("Id") == "OCWDELETE"]
        self.assertEqual(default, ["worlds"])

    def test_an_update_finds_every_installed_version(self):
        """Whatever language it was installed in, and for all users too."""
        up = self.wxs.find(f".//{NS}MajorUpgrade")
        self.assertEqual(up.get("IgnoreLanguage"), "yes")
        self.assertEqual(up.get("AllowSameVersionUpgrades"), "yes")
        # Windows looks for older versions and takes over their features once,
        # before the first page, in the scope set then: the scope comes first.
        ui = self.wxs.find(f".//{NS}InstallUISequence")
        order = [e.get("Action") or e.tag[len(NS):] for e in sorted(ui, key=lambda e: int(e.get("Sequence")))]
        self.assertEqual(order, ["AppSearch", "ScopeOfInstalled", "AllUsersThere", "NotPerUserThere", "FindRelatedProducts"])
        again = [p for p in self.ui.iter(NS + "Publish") if p.get("Value") == "FindRelatedProducts"]
        self.assertEqual([p.get("Condition") for p in again], ["NOT OCWFOLDERME AND NOT OCWFOLDERALL"])

    def test_the_zip_has_names_every_system_reads(self):
        self.assertNotIn("::CreateFromDirectory(", self.release)
        self.assertIn(".Replace('\\', '/')", self.release)

    def test_the_notices_cover_every_program(self):
        """The third-party notices are made for each program that ships."""
        given = set(re.findall(r"'--package', '([\w-]+)'", self.release))
        exes = {s[:-4] for _, s, _, optional in layout() if s.endswith(".exe") and not optional}
        self.assertEqual(given, exes | {"ocw-uninstall"})
        fonts = {p.name for p in (ROOT / "crates/ocw-render/assets/fonts").glob("OFL*.txt")}
        self.assertEqual(set(re.findall(r"\$fonts\\(OFL[\w-]*\.txt)", self.release)), fonts)

    def test_the_uninstall_program_knows_the_installed_ones(self):
        win = text(ROOT / "apps/uninstall/src/win.rs")
        known = set(re.findall(r'"([\w-]+\.exe)"', re.search(r"const PROGRAMS.*?\];", win, re.S)[0]))
        exes = {s for _, s, _, _ in layout() if s.endswith(".exe")} | {"ocw-uninstall.exe"}
        self.assertEqual(known, exes)
        names = re.findall(r'Kind::\w+ => "(\w+)"', text(ROOT / "apps/uninstall/src/data.rs"))
        self.assertEqual(sorted(names), ["rides", "routes", "settings", "worlds"])
        readme = text(PKG / "README-windows.txt")
        for n in names:
            self.assertIn(n, re.search(r"OCWDELETE=(worlds,\S+)", readme)[1])
        for f in self.all("Feature"):
            self.assertRegex(readme, rf"ADDLOCAL=\S*\b{f.get('Id')}\b")

    def test_features_scope_and_settings_entry(self):
        level = {f.get("Id"): int(f.get("Level")) for f in self.all("Feature")}
        self.assertEqual(level, {"Game": 1, "DesktopShortcut": 1, "Studio": 1, "Server": 100})
        self.assertEqual(self.package.get("Scope"), "perUserOrMachine")
        up = self.wxs.find(f".//{NS}MajorUpgrade")
        self.assertIsNone(up.get("AllowDowngrades"))
        self.assertTrue(up.get("DowngradeErrorMessage"))
        values = {v.get("Name"): v.get("Value") for v in self.all("RegistryValue")}
        self.assertEqual(values["Publisher"], "newk it GmbH")
        self.assertEqual(values["UninstallString"], '"[#UninstallExe]" --product [ProductCode]')
        self.assertEqual(values["QuietUninstallString"], "msiexec.exe /x [ProductCode] /qn")
        # No firewall rules, no ocw:// handler, no world (11.7 Q9, Q10; 4.7.2 Q6).
        self.assertNotRegex(self.wxs_text.lower(), r"firewall|url protocol|\.ocwpkg|software\\classes")

    def test_the_downloads_are_pinned(self):
        ps = text(ROOT / "scripts" / "install-wix.ps1")
        self.assertEqual(len(re.findall(r"Sha256 = '[0-9a-f]{64}'", ps)), 3)
        self.assertEqual(len(re.findall(r"Url = 'https://", ps)), 3)
        self.assertIn("wix.5.0.2.nupkg", ps)

    def test_the_scripts_are_plain_ascii(self):
        """Windows PowerShell 5 reads a file without a mark in the old code page."""
        for name in ("release-windows.ps1", "install-wix.ps1", "windows-installer-test.ps1"):
            (ROOT / "scripts" / name).read_bytes().decode("ascii")
        (PKG / "Msi.cs").read_bytes().decode("ascii")
        (PKG / "README-windows.txt").read_bytes().decode("ascii")

    @unittest.skipUnless(shutil.which("pwsh"), "no PowerShell here")
    def test_the_scripts_parse(self):
        for name in ("release-windows.ps1", "install-wix.ps1", "windows-installer-test.ps1"):
            cmd = f"$e=$null;[void][Management.Automation.Language.Parser]::ParseFile('{ROOT}/scripts/{name}',[ref]$null,[ref]$e);$e;exit $e.Count"
            subprocess.run(["pwsh", "-NoProfile", "-Command", cmd], check=True)


if __name__ == "__main__":
    unittest.main()
