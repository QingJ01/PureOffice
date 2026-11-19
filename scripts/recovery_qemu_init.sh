#!/bin/sh
PATH=/bin:/sbin
export PATH

mount -t devtmpfs devtmpfs /dev 2>/dev/null || true
mount -t proc proc /proc

action=
stage=
for arg in $(cat /proc/cmdline); do
    case "$arg" in
        action=*) action=${arg#action=} ;;
        stage=*) stage=${arg#stage=} ;;
    esac
done

mkdir -p /mnt/recovery
for i in 1 2 3 4 5 6 7 8 9 10; do
    [ -b /dev/vda ] && break
    sleep 1
done
mount -t ext4 -o noatime /dev/vda /mnt/recovery || { echo "PO_QEMU_MOUNT_FAILED"; /bin/busybox poweroff -f; exit 1; }

export PUREOFFICE_QEMU_ACTION=$action
export PUREOFFICE_QEMU_RECOVERY_DIR=/mnt/recovery
if [ "$action" = write ]; then
    export PUREOFFICE_TEST_ATOMIC_STAGE=$stage
    export PUREOFFICE_TEST_ATOMIC_SERIAL=1
elif [ "$action" = verify ]; then
    export PUREOFFICE_QEMU_EXPECT_STAGE=$stage
fi

/bin/core-tests --exact store::tests::qemu_recovery_guest_helper --ignored --nocapture
result=$?
if [ "$result" -ne 0 ]; then echo "PO_QEMU_HELPER_FAILED:$result"; fi
/bin/busybox poweroff -f
