// Bounded macOS process identity, image discovery and read helpers.
// Prefer a read port. A task_for_pid port can control a process, but callers
// only use mach_vm_read_overwrite. No suspension, writes or elevation.
#include <dlfcn.h>
#include <errno.h>
#include <inttypes.h>
#include <libproc.h>
#include <limits.h>
#include <mach/mach.h>
#include <mach/mach_vm.h>
#include <mach-o/loader.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/proc_info.h>
#include <unistd.h>

typedef int (*read_port_fn)(mach_port_t, int, mach_port_t *);

struct dyld_prefix {
    uint32_t version;
    uint32_t count;
    uint64_t images;
};

struct remote_image {
    uint64_t address;
    uint64_t path;
    uint64_t modified;
};

_Static_assert(sizeof(void *) == 8, "A 64-bit probe is required");
_Static_assert(sizeof(struct dyld_prefix) == 16, "Unexpected dyld prefix size");
_Static_assert(sizeof(struct remote_image) == 24, "Unexpected image size");

static kern_return_t read_exact(mach_port_t port, uint64_t address,
                                void *destination, size_t size) {
    if (address == 0 || size > 65536 || address > UINT64_MAX - size)
        return KERN_INVALID_ARGUMENT;
    mach_vm_size_t read = 0;
    kern_return_t kr = mach_vm_read_overwrite(port, address, size,
        (mach_vm_address_t)(uintptr_t)destination, &read);
    return kr == KERN_SUCCESS && read != size ? KERN_FAILURE : kr;
}

static int read_path(mach_port_t port, uint64_t address, char path[1024]) {
    // One byte at a time avoids crossing an unreadable page after the NUL.
    for (size_t i = 0; i < 1024; ++i) {
        if (address > UINT64_MAX - i ||
            read_exact(port, address + i, path + i, 1) != KERN_SUCCESS)
            return 0;
        if (path[i] == '\0') return 1;
    }
    return 0;
}

static int same_process(pid_t pid, const char *expected,
                        struct proc_bsdinfo *info) {
    char path[PROC_PIDPATHINFO_MAXSIZE];
    int size = proc_pidpath(pid, path, sizeof(path));
    if (size <= 0 || strcmp(path, expected) != 0) return 0;
    const char *base = strrchr(path, '/');
    if (!base || strcmp(base + 1, "Arknights") != 0) return 0;
    if (proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, info, sizeof(*info))
        != (int)sizeof(*info)) return 0;
    return info->pbi_uid == getuid();
}


static const char *copy_executable;
static const char *copy_unity;
static uint64_t unity_base(mach_port_t port) {
    task_dyld_info_data_t dyld = {0};
    mach_msg_type_number_t count = TASK_DYLD_INFO_COUNT;
    if (task_info(port, TASK_DYLD_INFO, (task_info_t)&dyld, &count) != KERN_SUCCESS ||
        dyld.all_image_info_format != TASK_DYLD_ALL_IMAGE_INFO_64) return 0;
    struct dyld_prefix before = {0}, after = {0};
    if (read_exact(port, dyld.all_image_info_addr, &before, sizeof(before)) ||
        !before.images || !before.count || before.count > 2048) return 0;
    struct remote_image *images = calloc(before.count, sizeof(*images));
    if (!images) return 0;
    uint64_t found = 0;
    if (!read_exact(port, before.images, images, before.count * sizeof(*images))) {
        for (uint32_t i = 0; i < before.count; i++) {
            char path[1024];
            if (read_path(port, images[i].path, path) && strcmp(path, copy_unity) == 0) {
                struct mach_header_64 header = {0};
                if (!read_exact(port, images[i].address, &header, sizeof(header)) &&
                    header.magic == MH_MAGIC_64 && header.cputype == CPU_TYPE_ARM64)
                    found = images[i].address;
                break;
            }
        }
    }
    free(images);
    if (read_exact(port, dyld.all_image_info_addr, &after, sizeof(after)) ||
        memcmp(&before, &after, sizeof(before))) return 0;
    return found;
}
