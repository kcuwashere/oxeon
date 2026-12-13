#!/bin/sh
# Rewrites the library's generated files (crates/oxeon-types/library/**/*.gen.ox)
# from crates/oxeon-types/src/prelude/generate.rs,
# library/bevy/builtins.gen.ox from crates/oxeon/tests/builtins.rs, and
# library/editor/bindings.gen.ox from editor/app/tests/theme.rs.
set -e
cd "$(dirname "$0")/.."
OXEON_BLESS=1 cargo test -q -p oxeon-types --lib generated_library_is_current
# Bevy's built-ins' declarations (library/bevy/builtins.gen.ox), from Bevy's types.
OXEON_BLESS=1 cargo test -q -p oxeon --test builtins generated_declarations_are_current
# The editor app's bindings (library/editor/bindings.gen.ox), from the app.
OXEON_BLESS=1 cargo test -q --manifest-path editor/Cargo.toml -p oxeon-editor-app --test theme generated_bindings_are_current
