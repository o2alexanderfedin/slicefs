/* LD_PRELOAD counter of sync-type calls (Phase 37, BASE-01, D11 counts).
 * It counts these calls of a process and of its children:
 *   fsync fdatasync sync_file_range syncfs sync
 *   rename renameat renameat2
 *   fallocate fallocate64 ftruncate ftruncate64
 * and writes one line "<op> <role>" for each call to the file in the
 * env variable SYNCSHIM_LOG. With no SYNCSHIM_LOG the shim writes nothing.
 * The role comes from the path (for the rename calls: the new path):
 *   pack index wal segment head format ctl roots lock other
 * The shim does not change the call, the result or errno.
 * The log is a plain append with no sync. It must not be on the file
 * system under test.
 * Model: scripts/power-loss/plshim.c.
 * Build: gcc -O2 -shared -fPIC -o /tmp/syncshim.so syncshim.c -ldl */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>
#include <unistd.h>

static int log_fd = -2; /* -2: not opened yet, -1: no log */

static int open_log(void) {
    if (log_fd != -2) return log_fd;
    const char *p = getenv("SYNCSHIM_LOG");
    log_fd = p ? open(p, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0644) : -1;
    return log_fd;
}

static int has(const char *path, const char *part) {
    return strstr(path, part) != NULL;
}

static const char *base_of(const char *path) {
    const char *s = strrchr(path, '/');
    return s ? s + 1 : path;
}

/* The role names stay as they are: they are the metric names of the
 * baseline (scripts/baseline/parsejob.py ROLES). A format 11 store
 * (docs/design/store-format.md) has pack/<h2>/<hex> (and a pack that a
 * writer writes now in temp/<hex>.part) and the write log in
 * local/<key>.journal/; it has no index/, segments/, FORMAT, head or roots/,
 * so those roles count only the files of older stores. */
static const char *role_of(const char *path) {
    const char *b = base_of(path);
    if (has(path, "/packs/") || has(path, "/pack/")) return "pack";
    if (has(path, "/temp/") && strncmp(b, "snap-", 5) != 0 && has(b, ".part")) return "pack";
    if (has(path, "/index/")) return "index";
    if (has(path, "/wal") || has(path, ".journal/")) return "wal";
    if (has(path, "/segments/")) return "segment";
    if (strcmp(b, "head") == 0) return "head";
    if (strcmp(b, "FORMAT") == 0) return "format";
    if (has(path, "/ctl/")) return "ctl";
    if (has(path, "/roots/")) return "roots";
    if (has(path, "mount.lock")) return "lock";
    return "other";
}

/* One write(2) for one line. errno is saved and restored. */
static void note(const char *op, const char *path) {
    int saved = errno;
    int fd = open_log();
    if (fd >= 0) {
        char line[128];
        int n = snprintf(line, sizeof line, "%s %s\n", op, role_of(path ? path : ""));
        if (n > 0) {
            ssize_t r = write(fd, line, (size_t)n);
            (void)r;
        }
    }
    errno = saved;
}

static void fd_path(int fd, char *out, size_t len) {
    char link[64];
    snprintf(link, sizeof link, "/proc/self/fd/%d", fd);
    ssize_t r = readlink(link, out, len - 1);
    out[r < 0 ? 0 : r] = 0;
}

#define REAL(name, ret, ...) \
    static ret (*real)(__VA_ARGS__); \
    if (!real) real = (ret (*)(__VA_ARGS__))dlsym(RTLD_NEXT, name)

#define FD_CALL(NAME)                                \
    int NAME(int fd) {                               \
        REAL(#NAME, int, int);                       \
        char p[4096];                                \
        fd_path(fd, p, sizeof p);                    \
        note(#NAME, p);                              \
        return real(fd);                             \
    }

FD_CALL(fsync)
FD_CALL(fdatasync)
FD_CALL(syncfs)

int sync_file_range(int fd, off64_t offset, off64_t nbytes, unsigned int flags) {
    REAL("sync_file_range", int, int, off64_t, off64_t, unsigned int);
    char p[4096];
    fd_path(fd, p, sizeof p);
    note("sync_file_range", p);
    return real(fd, offset, nbytes, flags);
}

void sync(void) {
    REAL("sync", void, void);
    note("sync", "");
    real();
}

int rename(const char *from, const char *to) {
    REAL("rename", int, const char *, const char *);
    note("rename", to);
    return real(from, to);
}

int renameat(int a, const char *from, int b, const char *to) {
    REAL("renameat", int, int, const char *, int, const char *);
    note("renameat", to);
    return real(a, from, b, to);
}

int renameat2(int a, const char *from, int b, const char *to, unsigned int flags) {
    REAL("renameat2", int, int, const char *, int, const char *, unsigned int);
    note("renameat2", to);
    return real(a, from, b, to, flags);
}

int fallocate(int fd, int mode, off_t offset, off_t len) {
    REAL("fallocate", int, int, int, off_t, off_t);
    char p[4096];
    fd_path(fd, p, sizeof p);
    note("fallocate", p);
    return real(fd, mode, offset, len);
}

int fallocate64(int fd, int mode, off64_t offset, off64_t len) {
    REAL("fallocate64", int, int, int, off64_t, off64_t);
    char p[4096];
    fd_path(fd, p, sizeof p);
    note("fallocate64", p);
    return real(fd, mode, offset, len);
}

int ftruncate(int fd, off_t length) {
    REAL("ftruncate", int, int, off_t);
    char p[4096];
    fd_path(fd, p, sizeof p);
    note("ftruncate", p);
    return real(fd, length);
}

int ftruncate64(int fd, off64_t length) {
    REAL("ftruncate64", int, int, off64_t);
    char p[4096];
    fd_path(fd, p, sizeof p);
    note("ftruncate64", p);
    return real(fd, length);
}
