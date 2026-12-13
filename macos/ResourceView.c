// Only correct lstat sizes for private resource links. The sandbox denies writes
// to the original resource tree. No hooks on ordinary file reads or rendering.
#include <limits.h>
#include <stdint.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static char private_root[PATH_MAX], original_root[PATH_MAX];
static size_t private_length, original_length;
void ConfigureResourceView(const char *private_path, const char *original_path) {
    if (!private_path || !original_path || strlen(private_path) >= PATH_MAX || strlen(original_path) >= PATH_MAX) return;
    strcpy(private_root, private_path); strcpy(original_root, original_path);
    private_length = strlen(private_root); original_length = strlen(original_root);
}
static int resource_lstat(const char *path, struct stat *attributes) {
    int result = lstat(path, attributes);
    if (result || !S_ISLNK(attributes->st_mode) || !private_length || !path ||
        strncmp(path, private_root, private_length) || path[private_length] != '/') return result;
    char target[PATH_MAX];
    ssize_t n = readlink(path, target, sizeof(target)-1);
    if (n < 0) return result;
    target[n] = 0;
    if (!original_length || strncmp(target, original_root, original_length) ||
        target[original_length] != '/' || strstr(target, "/../") || strstr(target, "/./") ||
        (n >= 3 && strcmp(target + n - 3, "/..") == 0) ||
        (n >= 2 && strcmp(target + n - 2, "/.") == 0)) return result;
    return stat(path, attributes);
}
__attribute__((used)) static const struct { const void *replacement; const void *original; }
resource_interpose __attribute__((section("__DATA,__interpose,interposing"))) = {
    (const void *)(uintptr_t)&resource_lstat, (const void *)(uintptr_t)&lstat
};
