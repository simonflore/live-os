// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//
// liveos_boot.so: starts Live OS once per boot, at the MPC app's start, when the player turned on
// "Start at power-on" (the flag file live/autostart, the Launcher's AUTOSTART toggle and the Live
// OS tile's switch).
//
// It is an LD_PRELOAD add-in in /data/mpc-addins/liveos/, like any Open MPC add-in, so Open MPC's
// Addin Restore (a signed MPC device script on the content drive) puts it back into the MPC app's
// LD_PRELOAD after every reboot and restarts the app once; this library then runs at the app's
// second start. The same pattern as Open MPC's Plugin Manager boot add-in (openmpc_pm_boot.c).
//
// The constructor never blocks and never touches the MPC app: it claims the once-per-boot guard
// (/run/mpc-live/boot-checked, shared with tools/boot/tile-start.sh, so the tile and this library
// never both start it), double-forks, and the grandchild runs live-start.sh in its own systemd unit
// (mpc-live-boot) with a clean environment. live-start.sh stops the MPC app itself.
//
// Build: plugins/launcher/boot/build.sh (zig cc, aarch64, glibc 2.34, libc only).
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#ifndef LIVE
#define LIVE "/storage/mpc-live-os/live"
#endif
// Where Live OS is at power-on on a unit whose /storage is empty then (a Live III, Reported
// 2026-12-21); live-start.sh puts that drive on /storage itself (tools/boot/storage.sh).
#ifndef DATA_LIVE
#define DATA_LIVE "/data/mpc-live-os/live"
#endif
#define RUN_DIR "/run/mpc-live"
#define GUARD RUN_DIR "/boot-checked"
#define FLAG "/autostart"
#define START "/live-start.sh"
#define SYSTEMD_RUN "/usr/bin/systemd-run"

__attribute__((constructor)) static void liveos_boot(void) {
    // Cheap checks first: most processes that inherit LD_PRELOAD return here.
    if (access(GUARD, F_OK) == 0) return;
    const char *start;
    if (access(LIVE START, R_OK) == 0) {
        if (access(LIVE FLAG, F_OK) != 0) return;
        start = LIVE START;
    } else {
        if (access(DATA_LIVE START, R_OK) != 0 || access(DATA_LIVE FLAG, F_OK) != 0) return;
        start = DATA_LIVE START;
    }
    if (access(SYSTEMD_RUN, X_OK) != 0) return;
    mkdir(RUN_DIR, 0755);
    int g = open(GUARD, O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC, 0644);
    if (g < 0) return; // another process (or the tile) won the race
    close(g);

    pid_t p = fork();
    if (p < 0) return;
    if (p > 0) {
        // The child exits at once; reap it so the app keeps no zombie.
        // Only EINTR is retried: with SIGCHLD ignored the child is reaped already (ECHILD).
        int st;
        while (waitpid(p, &st, 0) < 0 && errno == EINTR) {
        }
        return;
    }
    // Child: detach, then the grandchild runs systemd-run (which returns once the unit is queued).
    setsid();
    if (fork() != 0) _exit(0);
    int null = open("/dev/null", O_RDWR);
    if (null >= 0) {
        dup2(null, 0);
        dup2(null, 1);
        dup2(null, 2);
        if (null > 2) close(null);
    }
    char *const argv[] = {"systemd-run", "--quiet", "--unit=mpc-live-boot", "--collect", "/bin/sh", (char *)start, 0};
    char *const envp[] = {"PATH=/usr/sbin:/usr/bin:/sbin:/bin", "HOME=/root", 0};
    execve(SYSTEMD_RUN, argv, envp);
    _exit(127);
}
