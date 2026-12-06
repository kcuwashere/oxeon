#!/usr/bin/env bash
# PostToolUse hook for Edit and Write: formats the package of an edited
# `.rs` file under crates/ with `cargo fmt`, as CI's fmt check expects, so a
# formatting slip doesn't cost a round of scripts/check.sh. Silent unless
# the edited file changed, so the next edit starts from the formatted text.
set -uo pipefail
file=$(jq -r '.tool_input.file_path // empty')
case "$file" in
    */crates/*.rs) ;;
    *) exit 0 ;;
esac
[ -f "$file" ] || exit 0
dir=$(dirname "$file")
while [ "$dir" != / ] && [ ! -f "$dir/Cargo.toml" ]; do
    dir=$(dirname "$dir")
done
[ -f "$dir/Cargo.toml" ] || exit 0
before=$(cksum < "$file")
timeout 30 cargo fmt --manifest-path "$dir/Cargo.toml" >/dev/null 2>&1 || exit 0
if [ "$(cksum < "$file")" != "$before" ]; then
    jq -n --arg f "$file" '{hookSpecificOutput: {hookEventName: "PostToolUse", additionalContext: ("cargo fmt reformatted " + $f + ": read it again before editing it.")}}'
fi
exit 0
