#ifdef __APPLE__
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <spawn.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

#define ENV_SOCK "MEKUGI_WRITE_OBSERVER_SOCK"

static bool is_write_flags(int flags) {
    return (flags & (O_WRONLY | O_RDWR | O_CREAT | O_TRUNC)) != 0;
}

static bool is_sip_binary(const char *path) {
    if (!path) return false;
    return strncmp(path, "/bin/", 5) == 0 ||
           strncmp(path, "/usr/bin/", 9) == 0 ||
           strncmp(path, "/sbin/", 6) == 0 ||
           strncmp(path, "/usr/sbin/", 10) == 0;
}

static bool in_list(const char *value, const char *const list[]) {
    for (; *list; ++list) {
        if (strcmp(value, *list) == 0) return true;
    }
    return false;
}

// sort accepts multiple input files; uniq treats its second file as output.
// Recognize input-only forms, leaving unknown options (including sort -o
// and --compress-program) to the partial-coverage path.
static bool input_only_filter(char *const args[], bool sort) {
    bool options = true;
    unsigned int operands = 0;
    for (; *args; ++args) {
        const char *arg = *args;
        if (options && strcmp(arg, "--") == 0) {
            options = false;
        } else if (options && arg[0] == '-' && arg[1]) {
            for (const char *flag = arg + 1; *flag; ++flag) {
                if (strchr(sort ? "bCcdfghiMmnRrsuVz" : "cdiu", *flag)) continue;
                if (!strchr(sort ? "ktST" : "fs", *flag)) return false;
                if (!flag[1] && !*++args) return false;
                break;
            }
        } else {
            if (!sort && ++operands > 1) return false;
            // BSD uniq stops scanning options after its input operand.
            if (!sort) options = false;
        }
    }
    return true;
}

static bool git_is_query_or_diagnostic(char *const args[]) {
    static const char *const option_with_value[] = {
        "-C", "-c", "--git-dir", "--work-tree", "--namespace", "--config-env", NULL
    };
    for (; *args && **args == '-'; ++args) {
        if (in_list(*args, option_with_value) && !*++args) return false;
    }
    if (!*args) return true;
    const char *subcommand = *args++;
    static const char *const diagnostic_or_query[] = {
        "checkout", "switch", "restore", "reset", "merge", "rebase", "pull", "stash",
        "cherry-pick", "revert", "clean", "status", "rev-parse", "ls-files",
        "ls-tree", "log", "diff", "show", "blame", "describe", "merge-base",
        "show-ref", "rev-list", "version", "for-each-ref", "show-branch",
        "shortlog", "name-rev", "count-objects", "diff-files", "diff-index",
        "diff-tree", "grep", NULL
    };
    if (strcmp(subcommand, "worktree") == 0) {
        static const char *const worktree[] = {
            "add", "remove", "move", "repair", "prune", "lock", "unlock", "list", NULL
        };
        return *args && in_list(*args, worktree);
    }
    if (strcmp(subcommand, "branch") == 0) {
        return !*args || (!args[1] && in_list(*args, (const char *const[]){
            "--show-current", "--list", "-l", "-a", "-r", "-v", "-vv", NULL
        }));
    }
    if (strcmp(subcommand, "config") == 0) {
        return *args && in_list(*args, (const char *const[]){
            "list", "--list", "-l", "get", "--get", "--get-all", "--get-regexp", NULL
        });
    }
    if (strcmp(subcommand, "tag") == 0 || strcmp(subcommand, "remote") == 0) {
        return !*args || (!args[1] && in_list(*args, (const char *const[]){
            "-l", "--list", "-v", "--verbose", NULL
        }));
    }
    if (!in_list(subcommand, diagnostic_or_query)) return false;
    for (; *args && strcmp(*args, "--") != 0; ++args) {
        // An otherwise diagnostic command can write named output or run
        // an arbitrary command (notably git rebase -x/--exec).
        if (strncmp(*args, "--output", 8) == 0 ||
            strncmp(*args, "--exec", 6) == 0 ||
            strcmp(*args, "--ext-diff") == 0 || strcmp(*args, "--textconv") == 0 ||
            (strcmp(subcommand, "grep") == 0 &&
             (strncmp(*args, "--open-files-in-pager", 21) == 0 ||
              (**args == '-' && (*args)[1] != '-' && strchr(*args + 1, 'O')))) ||
            (strcmp(subcommand, "rebase") == 0 && **args == '-' &&
             (*args)[1] != '-' && strchr(*args + 1, 'x'))) return false;
    }
    return true;
}

static bool sip_may_hide_authored_writes(const char *path, char *const argv[]) {
    if (!is_sip_binary(path)) return false;
    static const char *const read_only[] = {
        "/bin/ls", "/bin/cat", "/bin/pwd", "/bin/echo", "/bin/test", "/bin/[",
        "/usr/bin/grep", "/usr/bin/head", "/usr/bin/tail", "/usr/bin/wc",
        "/usr/bin/cut", "/usr/bin/tr", "/usr/bin/diff", "/usr/bin/uname",
        "/usr/bin/which", "/usr/bin/dirname", "/usr/bin/basename", "/usr/bin/realpath",
        "/usr/bin/true", "/usr/bin/false", "/usr/bin/id", "/usr/bin/stat", NULL
    };
    if (in_list(path, read_only)) return false;
    if (!argv || !argv[0]) return true;
    char *const *args = argv + 1;
    if (strcmp(path, "/usr/bin/env") == 0) {
        // Without a utility, env just prints the resulting environment.
        for (; *args; ++args) {
            if (in_list(*args, (const char *const[]){"-", "-0", "-i", "-v", NULL})) continue;
            if (strcmp(*args, "-u") != 0) break;
            if (!*++args) return false;
        }
        if (*args && strcmp(*args, "--") == 0) ++args;
        while (*args && **args != '-' && strchr(*args, '=')) ++args;
        return *args != NULL;
    }
    if (strcmp(path, "/usr/bin/sort") == 0) return !input_only_filter(args, true);
    if (strcmp(path, "/usr/bin/uniq") == 0) return !input_only_filter(args, false);
    if (strcmp(path, "/usr/bin/git") == 0) return !git_is_query_or_diagnostic(args);
    // A protected interpreter, launcher, or unknown utility can lose its
    // observer before writing or exec'ing an otherwise observable descendant.
    return true;
}

static void notify_host(char kind, const char *path) {
    if (!path || !path[0]) return;
    const char *sock_path = getenv(ENV_SOCK);
    if (!sock_path || !sock_path[0]) return;

    int saved_errno = errno;
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) {
        errno = saved_errno;
        return;
    }
    struct sockaddr_un addr;
    memset(&addr, 0, sizeof(addr));
    addr.sun_family = AF_UNIX;
    if (strlen(sock_path) >= sizeof(addr.sun_path)) {
        close(fd);
        errno = saved_errno;
        return;
    }
    strncpy(addr.sun_path, sock_path, sizeof(addr.sun_path) - 1);
    if (connect(fd, (struct sockaddr *)&addr, sizeof(addr)) == 0) {
        size_t len = strlen(path);
        uint8_t header[1] = { (uint8_t)kind };
        uint8_t nul = 0;
        (void)write(fd, header, 1);
        (void)write(fd, path, len);
        (void)write(fd, &nul, 1);
        uint8_t ack = 0;
        (void)read(fd, &ack, 1);
    }
    close(fd);
    errno = saved_errno;
}

static void notify_path_at(int dirfd, const char *path) {
    if (!path || !path[0]) return;
    if (path[0] == '/') {
        notify_host('W', path);
        return;
    }
    char base[PATH_MAX];
    bool ok = false;
    if (dirfd == AT_FDCWD) {
        ok = (getcwd(base, sizeof(base)) != NULL);
    } else {
        ok = (fcntl(dirfd, F_GETPATH, base) == 0);
    }
    if (!ok) return;
    char full[PATH_MAX];
    size_t blen = strlen(base);
    size_t plen = strlen(path);
    if (blen + 1 + plen + 1 >= sizeof(full)) return;
    memcpy(full, base, blen);
    full[blen] = '/';
    memcpy(full + blen + 1, path, plen + 1);
    notify_host('W', full);
}

static int my_open(const char *path, int oflag, ...) {
    mode_t mode = 0;
    if (oflag & O_CREAT) {
        va_list ap;
        va_start(ap, oflag);
        mode = (mode_t)va_arg(ap, int);
        va_end(ap);
    }
    if (is_write_flags(oflag)) {
        notify_path_at(AT_FDCWD, path);
    }
    return (oflag & O_CREAT) ? open(path, oflag, mode) : open(path, oflag);
}

static int my_openat(int dirfd, const char *path, int oflag, ...) {
    mode_t mode = 0;
    if (oflag & O_CREAT) {
        va_list ap;
        va_start(ap, oflag);
        mode = (mode_t)va_arg(ap, int);
        va_end(ap);
    }
    if (is_write_flags(oflag)) {
        notify_path_at(dirfd, path);
    }
    return (oflag & O_CREAT) ? openat(dirfd, path, oflag, mode) : openat(dirfd, path, oflag);
}

static int my_unlink(const char *path) {
    notify_path_at(AT_FDCWD, path);
    return unlink(path);
}

static int my_unlinkat(int dirfd, const char *path, int flag) {
    notify_path_at(dirfd, path);
    return unlinkat(dirfd, path, flag);
}

static int my_rename(const char *oldpath, const char *newpath) {
    notify_path_at(AT_FDCWD, oldpath);
    notify_path_at(AT_FDCWD, newpath);
    return rename(oldpath, newpath);
}

static int my_renameat(int oldfd, const char *oldpath, int newfd, const char *newpath) {
    notify_path_at(oldfd, oldpath);
    notify_path_at(newfd, newpath);
    return renameat(oldfd, oldpath, newfd, newpath);
}

static int my_truncate(const char *path, off_t length) {
    notify_path_at(AT_FDCWD, path);
    return truncate(path, length);
}

static int my_execve(const char *path, char *const argv[], char *const envp[]) {
    if (sip_may_hide_authored_writes(path, argv)) {
        notify_host('S', path);
    }
    return execve(path, argv, envp);
}

static int my_posix_spawn(
    pid_t *pid,
    const char *path,
    const posix_spawn_file_actions_t *file_actions,
    const posix_spawnattr_t *attrp,
    char *const argv[],
    char *const envp[]
) {
    if (sip_may_hide_authored_writes(path, argv)) {
        notify_host('S', path);
    }
    return posix_spawn(pid, path, file_actions, attrp, argv, envp);
}

#define DYLD_INTERPOSE(_replacement, _replacee) \
    __attribute__((used)) static struct { \
        const void *replacement; \
        const void *replacee; \
    } _interpose_##_replacee __attribute__((section("__DATA,__interpose"))) = { \
        (const void *)(unsigned long)&_replacement, \
        (const void *)(unsigned long)&_replacee \
    };

DYLD_INTERPOSE(my_open, open)
DYLD_INTERPOSE(my_openat, openat)
DYLD_INTERPOSE(my_unlink, unlink)
DYLD_INTERPOSE(my_unlinkat, unlinkat)
DYLD_INTERPOSE(my_rename, rename)
DYLD_INTERPOSE(my_renameat, renameat)
DYLD_INTERPOSE(my_truncate, truncate)
DYLD_INTERPOSE(my_execve, execve)
DYLD_INTERPOSE(my_posix_spawn, posix_spawn)
#endif
