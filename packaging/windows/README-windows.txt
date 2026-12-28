Open Cycling World for Windows
==============================

Windows 10 or 11, 64 bit. Two files per release, with the same programs:

  OpenCyclingWorld-<version>-<commit>-windows-x86_64.msi   the installer
  OpenCyclingWorld-<version>-<commit>-windows-x86_64.zip   portable: unpack
                                                           and start
                                                           ocw-desktop.exe

Neither is signed yet, so Windows may say "Windows protected your PC". Compare
the file with SHA256SUMS of the release first:

  Get-FileHash OpenCyclingWorld-...msi

then "More info" > "Run anyway". No world is included: worlds are streamed or
downloaded in the game.


Installing
----------
A double click installs for you alone, without an administrator, into
%LOCALAPPDATA%\Programs\Open Cycling World. "For all users" on the second page
installs into Program Files and asks for an administrator. Optional: OCW Studio
(with world-builder), the game server, the desktop shortcut.

A newer version is installed over the old one and keeps the choices, the
folder, rides and settings. An older one refuses. Change or repair: Settings >
Apps > Open Cycling World > Modify.


Uninstalling
------------
Settings > Apps > Open Cycling World > Uninstall. A page asks what happens to
your data: downloaded worlds are deleted unless you untick them; rides,
settings and secrets, routes and OCW Studio's work stay unless you tick them.
What OCW Studio saved beside a downloaded world (patches, routes, built
worlds) counts as its work, not as a download. If you moved your OCW folder to
another place, it stays in any case.


Without questions (scripts, administrators)
-------------------------------------------
For the current user:
  msiexec /i OpenCyclingWorld-...msi /qn /l*v install.log

For all users, from an administrator's prompt:
  msiexec /i OpenCyclingWorld-...msi /qn ALLUSERS=1 MSIINSTALLPERUSER=""

  ADDLOCAL=Game,DesktopShortcut,Studio,Server   choose the features
                                                (default: all but Server)
  INSTALLFOLDER="D:\Apps\Open Cycling World"    another folder

Programs that run from the install folder are closed first.

Uninstall; the downloaded worlds go, everything else of yours stays:
  msiexec /x OpenCyclingWorld-...msi /qn

  OCWDELETE=none                                keep the worlds too
  OCWDELETE=worlds,rides,settings,routes        delete these kinds

Only the data of the user who uninstalls are ever deleted.


Licences
--------
MIT or Apache-2.0 (LICENSE-MIT, LICENSE-APACHE). The programs contain work of
others: THIRD-PARTY-NOTICES.txt has its authors and licences. The surfaces'
sources are in materials\CREDITS.md. Map data (c) OpenStreetMap contributors, ODbL.
