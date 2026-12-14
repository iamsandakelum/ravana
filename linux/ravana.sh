#!/usr/bin/env bash
# shellcheck disable=SC1090
# Starts ravana.exe on Linux through the compatibility layer that runs Windows programs,
# whose command RAVANA_LAYER names, in the environment or in the settings file; the
# environment wins. Ravana's home stays in the Linux user's data folder.
set -u

# Says what went wrong on standard error and ends with code 2.
fail() {
	printf 'ravana: %s\n' "$1" >&2
	exit 2
}

# Prints the settings file's path: RAVANA_LINUX_CONFIG, else linux.env in the user's settings.
config_file() {
	printf '%s\n' "${RAVANA_LINUX_CONFIG:-${XDG_CONFIG_HOME:-$HOME/.config}/ravana/linux.env}"
}

# Prints the ravana.exe to start: RAVANA_EXE, else the one beside this script.
program() {
	if [ -n "${RAVANA_EXE:-}" ]; then
		printf '%s\n' "$RAVANA_EXE"
	else
		printf '%s/ravana.exe\n' "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
	fi
}

# Keeps NVIDIA's shader disk cache in Ravana's home, up to 4 GB, where the player set none.
nvidia_cache() {
	[ -e /proc/driver/nvidia/version ] || return 0
	export __GL_SHADER_DISK_CACHE="${__GL_SHADER_DISK_CACHE:-1}"
	export __GL_SHADER_DISK_CACHE_PATH="${__GL_SHADER_DISK_CACHE_PATH:-$RAVANA_HOME/cache/nvidia}"
	export __GL_SHADER_DISK_CACHE_SKIP_CLEANUP="${__GL_SHADER_DISK_CACHE_SKIP_CLEANUP:-1}"
	export __GL_SHADER_DISK_CACHE_SIZE="${__GL_SHADER_DISK_CACHE_SIZE:-4000000000}"
	mkdir -p "$__GL_SHADER_DISK_CACHE_PATH"
}

# Whether to hand the layer pipes in place of the terminal: standard input and output are one, unless RAVANA_LAYER_TERMINAL is 0.
passes_terminal() {
	[ -t 0 ] && [ -t 1 ] && [ "${RAVANA_LAYER_TERMINAL:-1}" != 0 ] && [ -z "${RAVANA_TERMINAL:-}" ]
}

# Runs this command with pipes in place of the terminal, which sends keys as typed, its size passed as it changes; puts the terminal back.
through_terminal() {
	local reader runner code
	keys_fifo=$(mktemp -u "${TMPDIR:-/tmp}/ravana-keys.XXXXXX")
	mkfifo -m 600 "$keys_fifo" || fail "cannot make a pipe for the terminal's keys"
	saved_terminal=$(stty -g)
	export RAVANA_TERMINAL=vt RAVANA_TERMINAL_SIZE
	RAVANA_TERMINAL_SIZE=$(stty size)
	trap 'stty "$saved_terminal"; rm -f "$keys_fifo"' EXIT
	stty -icanon -echo min 1 time 0
	cat </dev/tty >"$keys_fifo" &
	reader=$!
	set -o pipefail
	"$@" <"$keys_fifo" 2>&1 | cat &
	runner=$!
	trap 'printf "\033[8;%s;%st" $(stty size) >"$keys_fifo"' WINCH
	while :; do
		wait "$runner"
		code=$?
		kill -0 "$runner" 2>/dev/null || break
	done
	trap - WINCH
	kill "$reader" 2>/dev/null
	return "$code"
}

# Reads the settings, sets Ravana's folders and starts ravana.exe through the layer with these arguments.
main() {
	local from_shell="${RAVANA_LAYER-}" config exe
	local -a layer
	config=$(config_file)
	if [ -f "$config" ]; then
		set -a
		. "$config"
		set +a
	fi
	if [ -n "$from_shell" ]; then
		RAVANA_LAYER="$from_shell"
	fi
	[ -n "${RAVANA_LAYER:-}" ] || fail "RAVANA_LAYER is not set: name the command that runs Windows programs in $config"
	exe=$(program)
	[ -f "$exe" ] || fail "no ravana.exe at $exe: put it beside this script, or name it with RAVANA_EXE"
	export RAVANA_SHELL_DIR="$PWD"
	export RAVANA_HOME="${RAVANA_HOME:-${XDG_DATA_HOME:-$HOME/.local/share}/ravana/home}"
	mkdir -p "$RAVANA_HOME" || fail "cannot make $RAVANA_HOME"
	nvidia_cache
	read -r -a layer <<<"$RAVANA_LAYER"
	if passes_terminal; then
		through_terminal "${layer[@]}" "$exe" "$@"
		exit $?
	fi
	exec "${layer[@]}" "$exe" "$@"
}

main "$@"
