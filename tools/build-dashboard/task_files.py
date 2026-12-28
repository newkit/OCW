"""The task files of remote.sh's runs on Linux and macOS, for the dashboard's
snippets (spec 11.2 *Two build accounts on one machine*): the shell functions
of scripts/remote-tasks.sh, the one source remote.sh uses too. `ocw_tasks_ls`
prints the task files of every build account of the machine, `ocw_own FILE`
tells whether one is ours."""

from pathlib import Path

SOURCE = Path(__file__).resolve().parents[2] / "scripts" / "remote-tasks.sh"


def functions(source: Path = SOURCE) -> str:
    return " ".join(l for l in source.read_text().splitlines() if l and not l.startswith("#"))


# OCW_TASKS_TMP: the tests' stand-in for /tmp.
TASKS_SH = "ocw_tmp=${OCW_TASKS_TMP:-/tmp}; " + functions()
