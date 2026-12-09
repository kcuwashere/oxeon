#!/bin/sh
# Rewrites the library's generated files (crates/oxeon-types/library/**/*.gen.ox)
# from crates/oxeon-types/src/prelude/generate.rs, and
# library/bevy/builtins.gen.ox from crates/oxeon/tests/builtins.rs.
set -e
cd "$(dirname "$0")/.."
OXEON_BLESS=1 cargo test -q -p oxeon-types --lib generated_library_is_current
# Bevy's built-ins' declarations (library/bevy/builtins.gen.ox), from Bevy's types.
OXEON_BLESS=1 cargo test -q -p oxeon --test builtins generated_declarations_are_current
