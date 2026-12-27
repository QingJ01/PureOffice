#!/usr/bin/env python3
"""Shared macOS, Windows and Linux checks; run inside the platform build environment."""
import os
from pathlib import Path
import subprocess
import tempfile

os.chdir(Path(__file__).resolve().parent.parent)
def cargo(*args, env=None):
    subprocess.run(["cargo", *args], check=True, env=env)

# Tests keep their document library in a temporary folder, never the user's.
test_env = {**os.environ, "PURE_OFFICE_HOME": tempfile.mkdtemp(prefix="pureoffice-test-")}
cargo("test", "--release", "--workspace", "--locked", env=test_env)
# The whole workspace again, not `-p pureoffice_core`: another package selection
# has other dependency features and compiles most of them a second time.
cargo("test", "--release", "--workspace", "--locked", "library_round_trips", "--", "--ignored",
      env={**test_env, "FDL_ROUNDTRIP_DIR": str(Path("guides/library/docs").resolve())})
source = Path("guides/assets")
bundled = Path("guides/library/assets/guides")
for image in source.rglob("*"):
    if image.is_file():
        target = bundled / image.relative_to(source)
        assert target.read_bytes() == image.read_bytes(), f"Bundled guide asset is stale: {target}"
print("Bundled guide assets match their sources")
cargo("test", "--release", "--manifest-path", "vendor/ironcalc_base/Cargo.toml", "--locked", "--all-targets", "--target-dir", "target")
# Its integration tests have date-dependent failures of their own, see vendor/PATCHES.md.
cargo("test", "--release", "--manifest-path", "vendor/ironcalc/Cargo.toml", "--locked", "--lib", "--target-dir", "target")
cargo("clippy", "--release", "--workspace", "--locked", "--all-targets", "--", "-D", "warnings")
# The harness build (script driver compiled in) must stay clean too.
cargo("clippy", "--release", "--workspace", "--locked", "--all-targets", "--features", "devtools", "--", "-D", "warnings")
# Nothing may take more than half as long again as its budget. Not on shared
# CI machines: their speed changes from one minute to the next.
if not os.environ.get("CI"):
    cargo("run", "--release", "--locked", "-q", "-p", "pureoffice_perf", "--", "check")
