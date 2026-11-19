# Recovery validation

## Disposable QEMU guest-loss and block-copy checks

On Linux x86-64, run:

```sh
python3 scripts/test_recovery_qemu.py
```

The runner needs Rust/Cargo, QEMU (`qemu-system-x86_64`, `qemu-img`), `/dev/kvm`, `mkfs.ext4`, `debugfs`, `cpio`, `gzip`, `ldd`, and BusyBox. On Ubuntu, install missing packages with `sudo apt-get install qemu-system-x86 qemu-utils busybox-static cpio gzip e2fsprogs`. It verifies required features in the packaged kernel, copies it with `shutil.copy2` when readable, and uses `sudo -n install` only if permission is denied.

Each write stage uses a fresh 64 MiB raw ext4 image under ignored `target/recovery-qemu/`. The runner uses a minimal initramfs and the real `pureoffice_core::recovery::write/list/read` APIs. Only the test image is guest-writable (`cache=writeback`); there are no host filesystem exports, host block devices, or network devices. Serial readiness markers do not sync the disk, and the host sends SIGKILL only to the QEMU child it launched.

Observed with Linux kernel `6.8.0-1060-aws`, QEMU 6.2, and `/dev/kvm`:

| Write stage | Recovered target | Result |
| --- | --- | --- |
| Temp created | old | Passed |
| Contents written, before file sync | old | Passed |
| File synced, before rename | old | Passed |
| Rename complete, before directory sync | old | Passed; complete old or new is acceptable |
| Parent directory synced | new | Passed |

Every restart kept the committed sibling readable. The harness does not claim that an orphan temp survives each pre-rename shutdown. Successful runs retain the intentionally damaged raw image; failed runs retain generated artifacts for diagnosis. Run only the corruption case with `python3 scripts/test_recovery_qemu.py --block-corruption-only`.

For that offline corruption case, read-only `debugfs` mapped `/qemu-target.recovery` (inode 12, size 141) to data block 2065 in a 4096-byte filesystem; the committed sibling was inode 13 in block 2066. The runner copied the image, then flipped one byte in the copied image at offset `8458380` (file offset 140, trailing SHA-256 digest) from `bc` to `43`. After cold boot, the recovery API excluded the target from `list`, rejected `read`, and still read the sibling. Verification left the damaged file and byte intact. This is virtual ext4 block-image corruption, not a device read error.

## Native GUI recovery and animation playback

The following GUI validations were performed on Linux with Weston 10 and Mesa, using commit `33acdd1`:

- After the earlier atlas panic, the existing autosave restored the edited text `recover` and Fade duration `1.8s`.
- In a separate run, after a confirmed autosave, the application was SIGKILLed and reopened from the same isolated home. It restored `sigkill` and Fly duration `1.2s` with `0.2s` delay.
- Both restored presentations showed six timeline items. Playback completed for both builds, including Zoom. Unsupported animation warnings remained visible and those effects stayed opaque/read-only.
- In a corrupt-home GUI case, a valid sibling backup was offered and restored; the corrupt record was excluded and retained on disk.

These GUI runs verify representative supported animation and recovery cases, not arbitrary animation timing or every presentation. The prior panic recovery, confirmed-autosave process SIGKILL, and corrupt-home file-level case are separate from the QEMU guest-loss and offline block-copy tests above.

Commit `33acdd1` also fixes tiny-positive-Zoom text previews producing a zero-sized image: preview scale is now bounded below by the non-empty-size requirement and above by both the 4096-pixel axis and 4-million-pixel area caps. If those bounds cannot both be met, preview returns `None` before rasterization. Display geometry continues to use the original animation scale.

Focused post-fix validation:

```text
cargo test --release -p pureoffice --bin pureoffice slides::text::tests::
test result: ok. 4 passed; 0 failed; 1 ignored

cargo clippy --release -p pureoffice --bin pureoffice --all-targets -- -D warnings
Finished `release` profile [optimized] target(s)
```

The full `scripts/check.sh` run and opt-in pre-commit hook passed before commit `bcd1302` (workspace 365 passed/5 ignored, core 324 passed/3 ignored, IronCalc 2770 passed/8 ignored). Neither was rerun after `33acdd1`; only the focused preview tests and Clippy were run after that fix.

## CI status and limits

For `33acdd1`, [PR #13 Actions run 44493298477](https://github.com/QingJ01/PureOffice/actions/runs/44493298477) reported 1 passed and 3 failed. The Windows x64 build, test + clippy, and Linux x64 build + checks each had the annotation “The job was not started because an Actions budget is preventing further use”; GitHub job metadata showed no steps. These are budget-blocked jobs, not test failures. Devin Review passed with no issues.

- GUI SIGKILL validates process-crash recovery; it is not QEMU guest loss. The corrupt-home GUI case injects file-level corruption; it is not the offline block-image byte flip.
- QEMU `cache=writeback` tests abrupt guest loss while honoring guest flushes; host page cache and physical controller/device caches are not lost. Physical hardware power loss remains unverified.
- The block-copy test does not simulate real media failure or a device returning read errors. No host/shared disks or default user data are used.
- Legacy framed and `.json`/`.bak` records remain readable but have no checksum. Older app versions cannot read the new SHA-256 recovery envelope; its version is independent of `Store::FORMAT` (still `2`).

Final GUI recording: [recovery and animation validation](https://app.devin.ai/sessions/756c05c3e72646dca925b39bbbafb753?testRecording=b1e8ae9f-5e6f-4de9-8b30-127bf70e247d)
