# The task files of remote.sh's runs on a Linux or macOS machine: where a run
# writes its own, and which ones to read (spec 11.2 *Two build accounts on one
# machine*). One source for scripts/remote.sh, scripts/merge_check.py and the
# build dashboard (tools/build-dashboard/task_files.py): they send these
# functions to the machine, joined into one line. So: POSIX sh that bash,
# dash and zsh read alike, whole-line comments only, a `;` after every
# statement that ends a line. $ocw_tmp is /tmp (the tests: a scratch folder).
#
# Several accounts may build on one machine. The folder ocw-tasks belongs to
# the one that came first; an older remote.sh made it writable for that one
# only. ocw_tasks_dir prints the folder this account writes to: the shared
# one where it can (a new one is made like /tmp itself, 1777: everybody
# writes, nobody deletes another's files), else ocw-tasks-UID of its own.
# Never one reached through a symlink, nor a folder ocw-tasks-UID that somebody
# else made. Nothing printed: no folder can be used.
# ocw_tasks_ls prints every account's task files (no symlinks).
ocw_own() { [ -O "$1" ]; };
ocw_tasks_dir() { ocw_td=$ocw_tmp/ocw-tasks;
if [ "$(uname -s)" = Darwin ]; then mkdir -p $ocw_td 2>/dev/null; echo $ocw_td; return 0; fi;
[ -e $ocw_td ] || [ -L $ocw_td ] || mkdir -m 1777 $ocw_td 2>/dev/null;
if [ -d $ocw_td ] && [ ! -L $ocw_td ]; then
if ocw_own $ocw_td; then chmod 1777 $ocw_td 2>/dev/null; fi;
if [ -w $ocw_td ] && [ -x $ocw_td ]; then echo $ocw_td; return 0; fi; fi;
ocw_td=$ocw_td-$(id -u); mkdir -m 755 $ocw_td 2>/dev/null;
if [ -d $ocw_td ] && [ ! -L $ocw_td ] && ocw_own $ocw_td && [ -w $ocw_td ]; then echo $ocw_td; return 0; fi; return 1; };
ocw_tasks_ls() { find $ocw_tmp/ -maxdepth 1 -type d \( -name ocw-tasks -o -name 'ocw-tasks-[0-9]*' \) -exec find {} -maxdepth 1 -type f -name '*.json' \; 2>/dev/null; };
