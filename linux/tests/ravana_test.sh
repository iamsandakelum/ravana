#!/usr/bin/env bash
# Tests linux/ravana.sh with a stand-in for the layer's command that writes down what it was
# given. Prints one line a failed check and ends with the count of failures, 0 when all pass.
set -u
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="$here/../ravana.sh"
failures=0

# Counts a failed check and says which, with what it found.
failed() {
	printf 'FAILED: %s\n' "$1"
	failures=$((failures + 1))
}

# Checks, as check $1, that the file $2 holds the line $3.
holds() {
	grep -qxF -- "$3" "$2" || failed "$1: no line '$3' in $(tr '\n' '|' <"$2")"
}

# Checks, as check $1, that $2 equals $3.
equals() {
	[ "$2" = "$3" ] || failed "$1: '$2' is not '$3'"
}

# Makes a fresh world for a case: a home, settings and data folders, a ravana.exe and the stand-in.
fresh() {
	world=$(mktemp -d)
	mkdir -p "$world/home" "$world/config/ravana" "$world/data" "$world/folder with spaces"
	: >"$world/ravana.exe"
	cat >"$world/layer.sh" <<'STANDIN'
#!/usr/bin/env bash
{
	printf 'given=%s\n' "$@"
	printf 'shell=%s\n' "$RAVANA_SHELL_DIR"
	printf 'home=%s\n' "$RAVANA_HOME"
	printf 'extra=%s\n' "${RAVANA_STANDIN_EXTRA:-}"
	printf 'terminal=%s\n' "${RAVANA_TERMINAL:-}"
	printf 'size=%s\n' "${RAVANA_TERMINAL_SIZE:-}"
	if [ -t 0 ]; then printf 'stdin=terminal\n'; else printf 'stdin=pipe\n'; fi
} >"$RAVANA_STANDIN_TOLD"
exit "${RAVANA_STANDIN_EXIT:-0}"
STANDIN
	chmod +x "$world/layer.sh"
}

# Runs the script in $world with arguments $@, the world's folders standing in for the user's.
run() {
	env -u RAVANA_LAYER -u RAVANA_HOME -u RAVANA_LINUX_CONFIG HOME="$world/home" \
		XDG_CONFIG_HOME="$world/config" XDG_DATA_HOME="$world/data" RAVANA_EXE="$world/ravana.exe" \
		RAVANA_STANDIN_TOLD="$world/told" "$@"
}

# No command for the layer: the script ends with 2 and says what to set.
fresh
said=$(run bash "$script" doctor 2>&1)
code=$?
equals "no layer: exit code" "$code" 2
case "$said" in *RAVANA_LAYER*) ;; *) failed "no layer: '$said' names no RAVANA_LAYER" ;; esac

# The settings file names the layer, the script hands it ravana.exe and the arguments as they
# are, the shell's folder and Ravana's home in the user's data folder, made.
fresh
printf 'RAVANA_LAYER="%s/layer.sh"\nRAVANA_STANDIN_EXTRA="from the file"\n' "$world" >"$world/config/ravana/linux.env"
(cd "$world/folder with spaces" && run bash "$script" get bcpack "./bcpack tables.bin")
equals "from the file: exit code" "$?" 0
holds "from the file: ravana.exe" "$world/told" "given=$world/ravana.exe"
holds "from the file: first argument" "$world/told" "given=get"
holds "from the file: argument with a space" "$world/told" "given=./bcpack tables.bin"
holds "from the file: shell's folder" "$world/told" "shell=$world/folder with spaces"
holds "from the file: home" "$world/told" "home=$world/data/ravana/home"
holds "from the file: the file's own settings" "$world/told" "extra=from the file"
[ -d "$world/data/ravana/home" ] || failed "from the file: the home was not made"

# The environment wins over the settings file, and a layer command takes words of its own.
fresh
printf 'RAVANA_LAYER="%s/missing.sh"\n' "$world" >"$world/config/ravana/linux.env"
run env RAVANA_LAYER="$world/layer.sh --first" bash "$script" run
equals "from the shell: exit code" "$?" 0
holds "from the shell: the layer's own word" "$world/told" "given=--first"
holds "from the shell: ravana.exe after it" "$world/told" "given=$world/ravana.exe"

# The player's own home stays, and ravana.exe's exit code is the script's.
fresh
printf 'RAVANA_LAYER="%s/layer.sh"\n' "$world" >"$world/config/ravana/linux.env"
run env RAVANA_HOME="$world/own home" RAVANA_STANDIN_EXIT=7 bash "$script" run
equals "exit code passed on" "$?" 7
holds "own home kept" "$world/told" "home=$world/own home"

# A settings file named by RAVANA_LINUX_CONFIG is read in place of the usual one.
fresh
printf 'RAVANA_LAYER="%s/layer.sh"\n' "$world" >"$world/elsewhere.env"
run env RAVANA_LINUX_CONFIG="$world/elsewhere.env" bash "$script" doctor
equals "named settings file: exit code" "$?" 0
holds "named settings file: argument" "$world/told" "given=doctor"

# No ravana.exe where it is named: the script ends with 2.
fresh
printf 'RAVANA_LAYER="%s/layer.sh"\n' "$world" >"$world/config/ravana/linux.env"
rm "$world/ravana.exe"
run bash "$script" run 2>/dev/null
equals "no ravana.exe: exit code" "$?" 2

# Away from a terminal the layer gets the shell's own input and output, and no word of a terminal.
fresh
printf 'RAVANA_LAYER="%s/layer.sh"\n' "$world" >"$world/config/ravana/linux.env"
run bash "$script" run </dev/null
holds "no terminal: no word of one" "$world/told" "terminal="

# At a terminal, which script(1) makes where it is installed, the layer gets pipes, the word vt
# and the terminal's size; the exit code is the script's and the terminal's settings come back.
if command -v script >/dev/null 2>&1 && script -qec true /dev/null </dev/null >/dev/null 2>&1; then
	fresh
	printf 'RAVANA_LAYER="%s/layer.sh"\n' "$world" >"$world/config/ravana/linux.env"
	run env RAVANA_STANDIN_EXIT=5 script -qec "stty cols 120 rows 40; stty -g >'$world/before'; bash '$script' run; echo exit=\$? >'$world/code'; stty -g >'$world/after'" /dev/null </dev/null >/dev/null 2>&1
	holds "terminal: the word" "$world/told" "terminal=vt"
	holds "terminal: its size" "$world/told" "size=40 120"
	holds "terminal: pipes" "$world/told" "stdin=pipe"
	holds "terminal: exit code" "$world/code" "exit=5"
	equals "terminal: settings put back" "$(cat "$world/after")" "$(cat "$world/before")"
fi

if [ "$failures" -eq 0 ]; then
	printf 'linux script: all checks passed\n'
fi
exit "$failures"
