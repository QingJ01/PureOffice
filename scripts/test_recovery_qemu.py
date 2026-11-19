#!/usr/bin/env python3
"""Exercise durable recovery records across abrupt QEMU guest power-offs."""
import argparse
import json
import os
import platform
import re
import selectors
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
STAGES = ["temp-created", "written", "file-synced", "renamed", "directory-synced"]
HELPER = "store::tests::qemu_recovery_guest_helper"


def command(*args):
    return subprocess.run(args, check=True, cwd=ROOT)


def executable(name):
    path = shutil.which(name)
    if not path:
        raise RuntimeError(f"required command is unavailable: {name}")
    return path


def test_binary():
    args = ["cargo", "test", "--release", "-p", "pureoffice_core", "--lib", "--no-run", "--message-format=json"]
    print("$ " + " ".join(args), flush=True)
    result = subprocess.run(args, cwd=ROOT, text=True, capture_output=True)
    if result.returncode:
        sys.stderr.write(result.stdout)
        sys.stderr.write(result.stderr)
        raise RuntimeError("building the core test helper failed")
    for line in result.stdout.splitlines():
        try:
            item = json.loads(line)
        except json.JSONDecodeError:
            continue
        target = item.get("target", {})
        path = item.get("executable")
        if item.get("reason") == "compiler-artifact" and target.get("name") == "pureoffice_core" and target.get("test") and path:
            print(f"Core test helper: {path}", flush=True)
            return Path(path)
    raise RuntimeError("cargo did not report the pureoffice_core unit-test executable")


def runtime_libraries(binary):
    result = subprocess.run(["ldd", str(binary)], text=True, capture_output=True)
    output = result.stdout + result.stderr
    if "not a dynamic executable" in output or "statically linked" in output:
        return []
    if result.returncode:
        raise RuntimeError(f"ldd failed for {binary}: {output}")
    paths = set()
    for line in output.splitlines():
        if "=>" in line:
            path = line.split("=>", 1)[1].strip().split()[0]
        else:
            path = line.strip().split()[0]
        if path.startswith("/"):
            paths.add(Path(path))
        elif "not found" in line:
            raise RuntimeError(f"missing runtime library for guest executable: {line}")
    return sorted(paths)


def make_initramfs(run_dir, binary):
    root = run_dir / "initramfs-root"
    for name in ["bin", "dev", "mnt", "proc"]:
        (root / name).mkdir(parents=True, exist_ok=True)
    busybox = Path(executable("busybox"))
    shutil.copy2(busybox, root / "bin/busybox")
    (root / "bin/sh").symlink_to("busybox")
    for applet in ["cat", "mount", "mkdir", "sleep"]:
        (root / "bin" / applet).symlink_to("busybox")
    shutil.copy2(binary, root / "bin/core-tests")
    for path in set(runtime_libraries(binary) + runtime_libraries(busybox)):
        if not path.is_file():
            raise RuntimeError(f"guest runtime library is unavailable: {path}")
        destination = root / path.relative_to("/")
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(path, destination)
    init = root / "init"
    shutil.copy2(ROOT / "scripts/recovery_qemu_init.sh", init)
    init.chmod(0o755)
    paths = subprocess.run(["find", ".", "-print0"], cwd=root, capture_output=True, check=True).stdout
    archive = subprocess.run(["cpio", "--null", "-o", "-H", "newc"], cwd=root, input=paths, capture_output=True, check=True).stdout
    image = subprocess.run(["gzip", "-1", "-c"], input=archive, capture_output=True, check=True).stdout
    path = run_dir / "guest-initramfs.cpio.gz"
    path.write_bytes(image)
    return path


def debugfs_output(image, request):
    result = subprocess.run(["debugfs", "-R", request, str(image)], cwd=ROOT, text=True, capture_output=True)
    if result.returncode:
        raise RuntimeError(f"debugfs {request!r} failed for {image}: {result.stdout}{result.stderr}")
    return result.stdout


def recovery_file_map(image, path):
    stat = debugfs_output(image, f"stat {path}")
    inode_match = re.search(r"Inode:\s*(\d+)\s+Type:\s*regular", stat)
    size_match = re.search(r"Size:\s*(\d+)", stat)
    if not inode_match or not size_match:
        raise RuntimeError(f"debugfs did not find a regular recovery file {path}: {stat}")
    filesystem = debugfs_output(image, "stats")
    block_match = re.search(r"Block size:\s*(\d+)", filesystem)
    if not block_match:
        raise RuntimeError(f"debugfs did not report the ext4 block size: {filesystem}")
    block_text = debugfs_output(image, f"blocks {path}")
    blocks = [int(token) for token in block_text.split() if token.isdigit()]
    if not blocks:
        raise RuntimeError(f"debugfs found no data blocks for {path}: {block_text}")
    return {"inode": int(inode_match.group(1)), "size": int(size_match.group(1)),
            "block_size": int(block_match.group(1)), "blocks": blocks}


def corrupt_recovery_record(source, damaged_image):
    target_path = "/qemu-target.recovery"
    sibling_path = "/qemu-committed.recovery"
    target = recovery_file_map(source, target_path)
    sibling = recovery_file_map(source, sibling_path)
    if target["inode"] == sibling["inode"] or set(target["blocks"]) & set(sibling["blocks"]):
        raise RuntimeError("target and committed sibling unexpectedly share inode/data blocks")
    for block in target["blocks"]:
        owners = debugfs_output(source, f"icheck {block}")
        if not re.search(rf"(?m)^\s*{block}\s+{target['inode']}\s*$", owners):
            raise RuntimeError(f"debugfs could not confirm block {block} belongs to target inode {target['inode']}: {owners}")
    if target["size"] < 32:
        raise RuntimeError("target recovery record is too short to contain its SHA-256 digest")
    file_offset = target["size"] - 1
    block_index, in_block = divmod(file_offset, target["block_size"])
    if block_index >= len(target["blocks"]):
        raise RuntimeError("target recovery file size exceeds its debugfs block map")
    data_block = target["blocks"][block_index]
    image_offset = data_block * target["block_size"] + in_block
    if image_offset >= source.stat().st_size:
        raise RuntimeError("target data block offset lies outside the disposable image")
    print(f"Read-only debugfs map (offline): {target_path} inode={target['inode']} size={target['size']} "
          f"data_blocks={target['blocks']} block_size={target['block_size']}; "
          f"{sibling_path} inode={sibling['inode']} data_blocks={sibling['blocks']}", flush=True)
    shutil.copy2(source, damaged_image)
    if image_offset >= damaged_image.stat().st_size:
        raise RuntimeError("copied image is too small for the target data block offset")
    copied = recovery_file_map(damaged_image, target_path)
    if copied != target:
        raise RuntimeError("raw image copy changed the recovery record block map")
    fd = os.open(damaged_image, os.O_RDWR)
    try:
        before = os.pread(fd, 1, image_offset)
        if len(before) != 1:
            raise RuntimeError("could not read the selected recovery-record byte")
        after = bytes([before[0] ^ 0xff])
        print(f"Corruption plan before write: image={damaged_image.name} inode={target['inode']} "
              f"data_block={data_block} file_offset={file_offset} image_byte_offset={image_offset} "
              f"length=1 region=trailing-sha256-digest {before.hex()}->{after.hex()}", flush=True)
        if os.pwrite(fd, after, image_offset) != 1:
            raise RuntimeError("short write while corrupting the disposable recovery image")
        os.fsync(fd)
    finally:
        os.close(fd)
    return {"target": target, "sibling": sibling, "block": data_block,
            "file_offset": file_offset, "image_offset": image_offset, "damaged_byte": after}


def image_byte(image, offset):
    fd = os.open(image, os.O_RDONLY)
    try:
        value = os.pread(fd, 1, offset)
    finally:
        os.close(fd)
    if len(value) != 1:
        raise RuntimeError("could not verify the preserved damaged byte")
    return value


def serial_lines(process, timeout):
    selector = selectors.DefaultSelector()
    selector.register(process.stdout, selectors.EVENT_READ)
    buffer = b""
    end = time.monotonic() + timeout
    recent = []
    try:
        while time.monotonic() < end:
            events = selector.select(min(0.25, max(0, end - time.monotonic())))
            if not events:
                if process.poll() is not None:
                    raise RuntimeError(f"QEMU exited before its serial handshake ({process.returncode}); output: {recent[-15:]}")
                continue
            chunk = os.read(process.stdout.fileno(), 8192)
            if not chunk:
                if process.poll() is not None:
                    raise RuntimeError(f"QEMU exited before its serial handshake ({process.returncode}); output: {recent[-15:]}")
                continue
            buffer += chunk
            while b"\n" in buffer:
                raw, buffer = buffer.split(b"\n", 1)
                line = raw.decode(errors="replace").rstrip("\r")
                recent.append(line)
                if len(recent) > 80:
                    recent.pop(0)
                if "PUREOFFICE_QEMU_" in line:
                    print(line, flush=True)
                    yield line
        raise RuntimeError(f"QEMU serial handshake timed out; output: {recent[-15:]}")
    finally:
        selector.close()


def launch(qemu, kernel, initramfs, image, action, stage=None):
    args = [
        qemu, "-machine", "q35,accel=kvm", "-cpu", "host", "-m", "512M", "-smp", "1",
        "-nodefaults", "-no-reboot", "-display", "none", "-serial", "stdio", "-monitor", "none",
        "-kernel", str(kernel), "-initrd", str(initramfs),
        "-append", f"console=ttyS0,115200 rdinit=/init loglevel=3 panic=-1 action={action} stage={stage or '-'}",
        "-drive", f"file={image},if=virtio,format=raw,cache=writeback",
    ]
    print(f"QEMU action={action} stage={stage or '-'} image={image.name}", flush=True)
    return subprocess.Popen(args, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)


def run_clean(qemu, kernel, initramfs, image, action, stage, marker):
    process = launch(qemu, kernel, initramfs, image, action, stage)
    try:
        found = None
        for line in serial_lines(process, 45):
            if marker in line:
                found = line
                break
        if found is None:
            raise RuntimeError(f"missing guest marker {marker}")
        status = process.wait(timeout=20)
        if status != 0:
            raise RuntimeError(f"guest did not shut down cleanly after {marker}: QEMU status {status}")
        return found
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=10)


def run_abrupt(qemu, kernel, initramfs, image, stage):
    process = launch(qemu, kernel, initramfs, image, "write", stage)
    try:
        marker = f"PUREOFFICE_QEMU_STAGE:{stage}"
        found = next((line for line in serial_lines(process, 45) if marker in line), None)
        if found is None:
            raise RuntimeError(f"missing guest stage marker {marker}")
        process.kill()
        status = process.wait(timeout=10)
        if status != -signal.SIGKILL:
            raise RuntimeError(f"QEMU child was not SIGKILLed: status {status}")
        print(f"Guest power cut: SIGKILL only QEMU pid {process.pid} at {stage}", flush=True)
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=10)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--block-corruption-only", action="store_true", help="run only the offline debugfs block-corruption case")
    options = parser.parse_args()
    qemu = executable("qemu-system-x86_64")
    qemu_img = executable("qemu-img")
    executable("mkfs.ext4")
    executable("cpio")
    executable("gzip")
    executable("ldd")
    executable("debugfs")
    if not os.access("/dev/kvm", os.R_OK | os.W_OK):
        raise RuntimeError("/dev/kvm is not readable and writable by this user")
    release = platform.uname().release
    packaged_kernel = Path(f"/boot/vmlinuz-{release}")
    config = Path(f"/boot/config-{release}")
    if not packaged_kernel.is_file() or not config.is_file():
        raise RuntimeError(f"packaged guest kernel/config not found for {release}")
    required = ["CONFIG_BLK_DEV_INITRD=y", "CONFIG_DEVTMPFS=y", "CONFIG_VIRTIO_BLK=y", "CONFIG_VIRTIO_PCI=y", "CONFIG_EXT4_FS=y"]
    kernel_config = config.read_text(errors="replace")
    if any(value not in kernel_config.splitlines() for value in required):
        raise RuntimeError(f"guest kernel lacks required built-in features: {required}")
    test_executable = test_binary()
    run_root = ROOT / "target/recovery-qemu"
    run_root.mkdir(parents=True, exist_ok=True)
    run_dir = Path(tempfile.mkdtemp(prefix="run-", dir=run_root))
    succeeded = False
    damaged_image = None
    try:
        kernel = run_dir / "guest-vmlinuz"
        print(f"Copy packaged guest kernel into disposable test directory: {kernel}", flush=True)
        if os.access(packaged_kernel, os.R_OK):
            shutil.copy2(packaged_kernel, kernel)
            kernel.chmod(0o644)
        else:
            command("sudo", "-n", "install", "-m", "0644", "-o", str(os.getuid()), "-g", str(os.getgid()), str(packaged_kernel), str(kernel))
        initramfs = make_initramfs(run_dir, test_executable)
        print(f"Guest kernel: {kernel} ({release})", flush=True)
        print("Disk transport: virtio-blk raw image, ext4, cache=writeback (guest flushes honored)", flush=True)
        if not options.block_corruption_only:
            for stage in STAGES:
                image = run_dir / f"recovery-{stage}.raw"
                command(qemu_img, "create", "-f", "raw", str(image), "64M")
                command("mkfs.ext4", "-F", "-q", str(image))
                run_clean(qemu, kernel, initramfs, image, "prepare", stage, "PUREOFFICE_QEMU_BASELINE_READY")
                baseline = run_clean(qemu, kernel, initramfs, image, "verify", "baseline", "PUREOFFICE_QEMU_VERIFY_OK:baseline:old")
                print(f"{stage}: durable baseline verified ({baseline.rsplit(':', 1)[-1]} target)", flush=True)
                run_abrupt(qemu, kernel, initramfs, image, stage)
                marker = f"PUREOFFICE_QEMU_VERIFY_OK:{stage}:"
                verified = run_clean(qemu, kernel, initramfs, image, "verify", stage, marker)
                outcome = verified.rsplit(":", 1)[-1]
                print(f"{stage}: recovered {outcome}; committed baseline intact; recovery::list returned two records", flush=True)
        source = run_dir / "recovery-block-source.raw"
        command(qemu_img, "create", "-f", "raw", str(source), "64M")
        command("mkfs.ext4", "-F", "-q", str(source))
        run_clean(qemu, kernel, initramfs, source, "prepare", "block-corruption", "PUREOFFICE_QEMU_BASELINE_READY")
        run_clean(qemu, kernel, initramfs, source, "verify", "baseline", "PUREOFFICE_QEMU_VERIFY_OK:baseline:old")
        damaged_image = run_dir / "recovery-block-corruption.raw"
        corruption = corrupt_recovery_record(source, damaged_image)
        run_clean(qemu, kernel, initramfs, damaged_image, "verify-corrupt", "block-corruption",
                  "PUREOFFICE_QEMU_CORRUPT_VERIFY_OK:list-excluded:read-rejected:file-preserved")
        after_map = recovery_file_map(damaged_image, "/qemu-target.recovery")
        if after_map != corruption["target"] or image_byte(damaged_image, corruption["image_offset"]) != corruption["damaged_byte"]:
            raise RuntimeError("guest verification changed or removed the damaged recovery record")
        print(f"Block corruption cold-boot result: target excluded from list; read rejected; committed sibling readable; "
              f"damaged byte {corruption['damaged_byte'].hex()} preserved at image offset {corruption['image_offset']}", flush=True)
        succeeded = True
        if options.block_corruption_only:
            print("QEMU recovery block-corruption check passed", flush=True)
        else:
            print(f"QEMU recovery validation passed: power-cut stages {', '.join(STAGES)}; block corruption rejected", flush=True)
    finally:
        if succeeded and damaged_image:
            for child in run_dir.iterdir():
                if child == damaged_image:
                    continue
                if child.is_dir():
                    shutil.rmtree(child)
                else:
                    child.unlink()
            print(f"Damaged disposable raw image preserved at {damaged_image}", flush=True)
        elif succeeded:
            shutil.rmtree(run_dir)
        else:
            print(f"Disposable QEMU evidence retained under {run_dir}", file=sys.stderr, flush=True)


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.CalledProcessError, subprocess.TimeoutExpired, StopIteration) as error:
        print(f"QEMU recovery test failed: {error}", file=sys.stderr)
        raise SystemExit(1)
