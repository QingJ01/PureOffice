# Recovery validation

## Disposable QEMU abrupt-shutdown test

On Linux x86-64, run:

```sh
python3 scripts/test_recovery_qemu.py
```

The runner needs Rust/Cargo, QEMU (`qemu-system-x86_64`, `qemu-img`), `/dev/kvm`, `mkfs.ext4`, `debugfs`, `cpio`, `gzip`, `ldd`, and BusyBox. On Ubuntu, install missing packages with `sudo apt-get install qemu-system-x86 qemu-utils busybox-static cpio gzip e2fsprogs`. The runner checks that the packaged host kernel has built-in initramfs, devtmpfs, virtio-blk, and ext4 support. It copies that kernel into the test directory with `shutil.copy2` when readable; only if read permission is denied does it use `sudo -n install`, which requires non-interactive sudo for that copy.

Each run creates a unique disposable directory under the ignored `target/recovery-qemu/`, builds a minimal initramfs containing the core test binary and its runtime files, then creates one fresh 64 MiB raw ext4 image per write stage. It also prepares a fresh source image and copies it to a separate raw image for the block-corruption case. The only guest-writable disk is the currently tested image, attached as virtio-blk with `cache=writeback`; there are no host filesystem exports, host block devices, or network devices. The guest writes and verifies records through `pureoffice_core::recovery::write/list/read`, including a durable old target record and a committed sibling. Stage readiness is printed to the serial console only, so the handshake does not sync the disk. The host sends SIGKILL only to the launched QEMU child at the requested stage, then boots the same disposable image again to verify recovery. Successful runs retain only the intentionally damaged raw image; failed runs retain all generated files for diagnosis. Use `--block-corruption-only` to run just the block-corruption case without repeating the power-cut matrix.

`cache=writeback` honors guest flushes, so this tests loss of guest RAM/cache when QEMU is abruptly terminated, unlike an in-guest process crash. It does **not** remove the host kernel's page cache or model arbitrary physical controller/device cache loss; physical power loss remains unverified.

Observed on Linux kernel `6.8.0-1060-aws`, QEMU 6.2, with `/dev/kvm` available:

| Pause point in `write_atomic` | Recovered target | Result |
| --- | --- | --- |
| Durable baseline before replacement | old | Passed |
| Temporary file created | old | Passed |
| Temp contents written, before file sync | old | Passed |
| Temp file synced, before rename | old | Passed |
| Rename complete, before directory sync | old | Passed; old or new is acceptable here |
| Parent directory synced | new | Passed |

Each of the five write-stage cases began with a fresh image and verified the durable baseline before the abrupt shutdown. After restart, the target payload was exactly the complete old or new record required for that stage; the committed sibling remained readable in every case. `recovery::list` returned exactly the two committed records after every restart. The harness does not require ext4 to retain a temporary directory entry at every pre-rename point, so it does not claim that an orphan temp survived each shutdown.

Reproduce the same check with its stage output using the command above. The observed summary was:

```text
temp-created: recovered old; committed baseline intact; recovery::list returned two records
written: recovered old; committed baseline intact; recovery::list returned two records
file-synced: recovered old; committed baseline intact; recovery::list returned two records
renamed: recovered old; committed baseline intact; recovery::list returned two records
directory-synced: recovered new; committed baseline intact; recovery::list returned two records
QEMU recovery power-cut matrix passed: temp-created, written, file-synced, renamed, directory-synced
```

The stage matrix was run before the block-corruption addition; its stage logic was unchanged. The added corruption case was run separately, without repeating the matrix.

The block-corruption case was run separately with `python3 scripts/test_recovery_qemu.py --block-corruption-only`. On the offline source image, read-only `debugfs` reported `/qemu-target.recovery` as inode 12, size 141, data block 2065 (4096-byte blocks), while the committed sibling was inode 13 in block 2066; `debugfs icheck` confirmed block 2065 belongs to inode 12. The runner copied that ext4 image to `recovery-block-corruption.raw`, then flipped one byte at image offset `8458380` (file offset 140, the trailing SHA-256 digest) from `bc` to `43`. After cold boot, the real API excluded the damaged target from `list`, rejected `read` with an integrity error, and still read the committed sibling. The target file remained present, and both the guest and host-side checks confirmed the damaged byte was unchanged by verification. The corrupted raw image was retained under the run directory for inspection.

## Repository-check disposition

The final `scripts/check.sh` run used a new disposable `PURE_OFFICE_HOME` under ignored `target/` and a persistent log at `target/recovery-validation-check-final.log`. It exited successfully: the workspace test passed (365 passed, 5 ignored), `pureoffice_core` passed (324 passed, 3 ignored), the IronCalc suite passed (2770 passed, 8 ignored), the library round-trip test passed, both Clippy invocations completed, and bundled guide assets matched their sources. No recovery-related source workaround was needed.

Two intermediate failures were verified on a clean worktree at `ab1bfef` and were environment prerequisites, not regressions. Without `PURE_OFFICE_HOME`, `writer::ime_tests::office_window_r0_fixture_review_undo_refreshes_fluent_page_info` failed with `PURE_OFFICE_HOME must isolate Writer test data`; the same exact test failed on the baseline and passed in the final run with a fresh isolated home. `pdf_portable::tests::named_font_faces_styles_metrics_and_cjk_fallback` failed on both the modified tree and baseline with `assertion failed: parsed.is_bold() && parsed.is_italic()` because the installed DejaVu Sans Mono lacked its bold-oblique face. Installing the standard `fonts-dejavu-extra` package supplied that face. `fonts-noto-cjk` was also installed for CJK coverage. The final full check passed after these package and test-home prerequisites were present. A previous seven-failure output did not retain the individual names; the captured final log contains no failing tests.

## Scope and limitations

- Existing record-byte flip and truncation tests inject corruption directly into recovery files (**file-level corruption**). The added case flips one byte in the target recovery file's data block in a copied ext4 raw image (**virtual block-image corruption**); it does not alter ext4 metadata or the sibling's data block. Neither case simulates physical media failure or a controller returning read errors.
- New recovery envelopes are versioned and SHA-256 protected. Legacy framed and `.json`/`.bak` records remain readable but have no checksum, so their integrity cannot be established. Older application versions cannot read the new envelopes. `Store::FORMAT` remains `2`; the recovery envelope has its own discriminator and version.
- The separate Slides recovery test covers the modeled animation state and unsupported timing's opaque/read-only preservation plus warning. Native animation playback was not verified.
- The corruption check is API-level only; it does not exercise application UI backup selection. This is an isolated guest abrupt-shutdown test, not physical hardware power loss. No host/shared disk or default user data is used.
