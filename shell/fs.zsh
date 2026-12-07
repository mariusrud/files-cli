# fs: run `files`, and on quit leave the shell in the last folder visited.
# Source this from ~/.zshrc. Bare `files` never moves the shell.
fs() {
  local tmp dir
  tmp="$(mktemp -t files-cwd)" || return
  command files --cwd-file "$tmp" "$@"
  local rc=$?
  dir="$(<"$tmp")"
  command rm -f -- "$tmp"
  if [[ -n "$dir" && -d "$dir" && "$dir" != "$PWD" ]]; then
    builtin cd -- "$dir"
  fi
  return $rc
}
