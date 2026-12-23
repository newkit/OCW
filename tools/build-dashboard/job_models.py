"""Which Claude model each agent and each job runs with (spec 11.2.1).

From the Claude Code transcripts (~/.claude/projects/*OCW*/): every
assistant line carries `message.model`, the truth; an agent's
subagents/agent-<id>.meta.json has the model it was started with, used
while its transcript names none. The latest line counts.

The transcripts are large and never read whole here: an agent's transcript
from its last TAIL bytes on first sight, afterwards only what was appended.
The main sessions' lines are handed over by the dashboard's transcript
reader (PromptIndex, `feed_main`); without one (--once) their last
MAIN_TAIL bytes are read the same way. Nothing is guessed: unknown is None.
"""

from __future__ import annotations

import json
import os
import re
import threading
import time
from datetime import datetime
from pathlib import Path

TAIL = 256 * 1024             # first read of an agent's transcript
MAIN_TAIL = 4 * 1024 * 1024   # ... of a main session nobody feeds
RECHECK_S = 5.0               # a transcript is stat'ed at most this often
RELIST_S = 30.0               # an agent not found is looked for again after this
SESSION_WINDOW_S = 30 * 60    # a session silent for longer says nothing about a job's start
SLACK_S = 5.0
KEEP_S = 300.0                # history of a session: one entry per change, else per 5 min

_LINE = re.compile(rb'"message":\{"model":"([^"\\]{1,80})"')
_HEAD = 1000                  # `message.model` comes within a line's first bytes
_TS = b'"timestamp":"'
_ID = re.compile(r"claude-(opus|sonnet|haiku|fable)-(\d{1,2})(?:-(\d{1,2}))?(?:-\d{8})?(?:\[1m\])?")
_ALIASES = ("opus", "sonnet", "haiku", "fable")


def model_name(model) -> str | None:
    """"claude-opus-5-6" -> "Opus 5.6"; the alias "opus" -> "Opus"; an
    unknown id as it is; None for none ("inherit", "<synthetic>")."""
    if not isinstance(model, str) or not model or model == "inherit" or model.startswith("<"):
        return None
    if model in _ALIASES:
        return model.capitalize()
    m = _ID.fullmatch(model)
    if not m:
        return model
    fam, major, minor = m.groups()
    return "%s %s%s" % (fam.capitalize(), major, "." + minor if minor else "")


def line_model(line: bytes):
    """(model id, Unix time or None) of an assistant line, else None. Only
    the line's start is searched: the other lines cost next to nothing."""
    m = _LINE.search(line, 0, _HEAD)
    if not m or b'"type":"assistant"' not in line:
        return None
    model = m.group(1).decode("utf-8", "replace")
    if model.startswith("<"):
        return None
    # The line's own timestamp follows the message; one inside it comes first.
    at, t = line.rfind(_TS), None
    if at >= 0:
        at += len(_TS)
        try:
            text = line[at:line.index(b'"', at)].decode("ascii")
            t = datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp()
        except ValueError:
            pass
    return model, t


def worktree_agent(path) -> str | None:
    """The agent id of an agent worktree's path, else None."""
    m = re.search(r"[\\/]agent-([0-9a-f]{6,})$", str(path or ""))
    return m.group(1) if m else None


class ModelIndex:
    def __init__(self, root: Path | None = None, clock=time.monotonic):
        self.root = root or Path(os.environ.get("OCW_TRANSCRIPTS", str(Path.home() / ".claude" / "projects")))
        self.clock = clock
        self.fed = False       # True: a reader hands over the main sessions' lines
        self.files = {}        # path -> {"off", "model", "checked"}
        self.agents = {}       # id asked for -> (transcript or None, meta model or None, looked at)
        self.sessions = {}     # main session path -> [(time, model id)], oldest first
        self.branches = {}     # remote checkout name of a branch -> agent id
        self.bytes_read = 0
        self.lock = threading.Lock()

    # ---- reading -----------------------------------------------------------

    def _read_new(self, path: Path, tail: int, feed) -> None:
        """Hands `feed` the whole lines appended since the last call (the
        first call: those of the last `tail` bytes)."""
        now = self.clock()
        st = self.files.setdefault(path, {"off": None, "model": None, "checked": None})
        if st["checked"] is not None and now - st["checked"] < RECHECK_S:
            return
        st["checked"] = now
        try:
            size = os.stat(path).st_size
            off, cut = st["off"], False
            if off is None or size < off:
                off = max(0, size - tail)
                cut = off > 0
            if size <= off:
                st["off"] = off
                return
            with open(path, "rb") as fh:
                # One byte earlier: is the first line of the tail a whole one?
                fh.seek(off - 1 if cut else off)
                data = fh.read()
        except OSError:
            return
        self.bytes_read += len(data)
        start = 0
        if cut:
            off -= 1
            start = data.find(b"\n") + 1
            if not start:
                return
        end = data.rfind(b"\n") + 1
        for line in data[start:end].splitlines():
            feed(line)
        st["off"] = off + max(end, start)

    # ---- agents ------------------------------------------------------------

    def set_worktrees(self, worktrees: list) -> None:
        """Which agent has which branch: the agent worktrees' (".../agent-
        <id>") branches, named as remote.sh names their remote checkouts
        ("/" as "-"). An agent renames its branch, so jobs carry that name."""
        found = {}
        for w in worktrees:
            aid, branch = worktree_agent(w.get("path")), w.get("branch")
            if aid and branch and branch not in ("main", "master"):
                found.setdefault(branch.replace("/", "-"), set()).add(aid)
        with self.lock:
            self.branches = {b: next(iter(a)) for b, a in found.items() if len(a) == 1}

    def branch_agent(self, branch) -> str | None:
        with self.lock:
            return self.branches.get(branch.replace("/", "-")) if isinstance(branch, str) else None

    def _find_agent(self, ident: str):
        now = self.clock()
        hit = self.agents.get(ident)
        if hit and (hit[0] is not None or now - hit[2] < RELIST_S):
            return hit
        found = {}
        if self.root.is_dir():
            for p in self.root.glob("*OCW*/*/subagents/agent-%s*" % ident):
                name = p.name
                for suffix in (".meta.json", ".jsonl"):
                    if name.endswith(suffix):
                        found.setdefault(name[:-len(suffix)], {})[suffix] = p
        transcript, meta = None, None
        if len(found) == 1:       # a short id must be unique
            f = next(iter(found.values()))
            transcript = f.get(".jsonl")
            try:
                meta = json.loads(f[".meta.json"].read_text(encoding="utf-8")).get("model")
            except (KeyError, OSError, ValueError, AttributeError):
                pass
        hit = self.agents[ident] = (transcript, meta, now)
        return hit

    def agent_model(self, ident) -> str | None:
        """The model id of the agent with this id (or unique id prefix of
        at least 6 digits): the latest of its transcript, else its meta."""
        if not isinstance(ident, str) or not re.fullmatch(r"[0-9a-f]{6,}", ident):
            return None
        with self.lock:
            path, meta, _ = self._find_agent(ident)
            latest = None
            if path is not None:

                def feed(line, path=path):
                    m = line_model(line)
                    if m:
                        self.files[path]["model"] = m[0]

                self._read_new(path, TAIL, feed)
                st = self.files.get(path)
                latest = st["model"] if st else None
            return latest or (meta if model_name(meta) else None)

    # ---- the coordinator's sessions -----------------------------------------

    def _note(self, key, line: bytes) -> None:
        m = line_model(line)
        if not m or m[1] is None:
            return
        model, t = m
        h = self.sessions.setdefault(key, [])
        if len(h) >= 2 and h[-1][1] == model and h[-2][1] == model and t - h[-2][0] < KEEP_S:
            h[-1] = (t, model)      # keeps the latest time without growing
        else:
            h.append((t, model))

    def feed_main(self, key, line: bytes) -> None:
        with self.lock:
            self._note(key, line)

    def coordinator_model(self, started=None) -> str | None:
        """The model of the main session(s) at `started`: the last line of
        each before it, not older than 30 min; None when none was active or
        they differ."""
        with self.lock:
            if not self.fed and self.root.is_dir():
                for p in self.root.glob("*OCW*/*.jsonl"):
                    self._read_new(p, MAIN_TAIL, lambda line, p=p: self._note(p, line))
            at = time.time() if started is None else float(started)
            found = set()
            for h in self.sessions.values():
                for t, model in reversed(h):
                    if t <= at + SLACK_S:
                        if at - t <= SESSION_WINDOW_S:
                            found.add(model)
                        break
            return found.pop() if len(found) == 1 else None
