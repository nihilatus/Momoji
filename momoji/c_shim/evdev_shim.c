#include "kdp_shim.h"

#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef __linux__
#include <errno.h>
#include <linux/input.h>
#include <poll.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>

static int kdp_test_bit(const unsigned char *bits, int bit) {
    return (bits[bit / 8] & (1U << (bit % 8))) != 0;
}

int kdp_evdev_probe_caps(int fd, int *has_mt_touch, int *has_power_key, int *has_keyboard) {
    unsigned char ev_bits[(EV_MAX / 8) + 1];
    memset(ev_bits, 0, sizeof(ev_bits));
    if (ioctl(fd, EVIOCGBIT(0, sizeof(ev_bits)), ev_bits) < 0) {
        return -1;
    }

    int mt = 0;
    int pwr = 0;
    int kbd = 0;

    if (kdp_test_bit(ev_bits, EV_ABS)) {
        unsigned char abs_bits[(ABS_MAX / 8) + 1];
        memset(abs_bits, 0, sizeof(abs_bits));
        if (ioctl(fd, EVIOCGBIT(EV_ABS, sizeof(abs_bits)), abs_bits) >= 0) {
            if ((kdp_test_bit(abs_bits, ABS_MT_POSITION_X) && kdp_test_bit(abs_bits, ABS_MT_POSITION_Y)) ||
                (kdp_test_bit(abs_bits, ABS_X) && kdp_test_bit(abs_bits, ABS_Y))) {
                mt = 1;
            }
        }
    }

    if (kdp_test_bit(ev_bits, EV_KEY)) {
        unsigned char key_bits[(KEY_MAX / 8) + 1];
        memset(key_bits, 0, sizeof(key_bits));
        if (ioctl(fd, EVIOCGBIT(EV_KEY, sizeof(key_bits)), key_bits) >= 0) {
            if (kdp_test_bit(key_bits, KEY_POWER) || kdp_test_bit(key_bits, KEY_SLEEP)) {
                pwr = 1;
            }
            if (kdp_test_bit(key_bits, KEY_A) &&
                kdp_test_bit(key_bits, KEY_Z) &&
                kdp_test_bit(key_bits, KEY_SPACE) &&
                kdp_test_bit(key_bits, KEY_ENTER)) {
                kbd = 1;
            }
        }
    }

    if (has_mt_touch) *has_mt_touch = mt;
    if (has_power_key) *has_power_key = pwr;
    if (has_keyboard) *has_keyboard = kbd;
    return 0;
}

int kdp_evdev_get_abs_range(int fd, int axis, int *out_min, int *out_max) {
    struct input_absinfo abs;
    memset(&abs, 0, sizeof(abs));
    if (ioctl(fd, EVIOCGABS(axis), &abs) < 0) {
        return -1;
    }
    if (out_min) *out_min = abs.minimum;
    if (out_max) *out_max = abs.maximum;
    return 0;
}

int kdp_evdev_grab(int fd, int grab) {
    return ioctl(fd, EVIOCGRAB, (void *)(uintptr_t)(grab ? 1 : 0));
}

/*
 * Reads the live physical pressed state of KEY_POWER / KEY_SLEEP directly from
 * kernel input_dev->key via EVIOCGKEY. Works even when paused Nickel holds an
 * exclusive EVIOCGRAB on the evdev device (which blocks normal read() events).
 */
int kdp_evdev_read_power_key_state(int fd) {
    unsigned char key_state[(KEY_MAX / 8) + 1];
    memset(key_state, 0, sizeof(key_state));
    if (ioctl(fd, EVIOCGKEY(sizeof(key_state)), key_state) < 0) {
        return -1;
    }
    return (kdp_test_bit(key_state, KEY_POWER) || kdp_test_bit(key_state, KEY_SLEEP)) ? 1 : 0;
}

int kdp_evdev_stat_rdev(const char *path, unsigned int *out_major, unsigned int *out_minor) {
    struct stat st;
    if (!path || stat(path, &st) < 0) {
        return -1;
    }
    if (!S_ISCHR(st.st_mode)) {
        return -2;
    }
    if (out_major) *out_major = (unsigned int)major(st.st_rdev);
    if (out_minor) *out_minor = (unsigned int)minor(st.st_rdev);
    return 0;
}

/*
 * Polls an evdev fd for readability.
 * Returns:
 *   1  = POLLIN ready (data available to read)
 *   0  = timeout or EINTR
 *  -1  = fatal hangup/error (POLLHUP/POLLERR/POLLNVAL) or poll() failure
 */
int kdp_evdev_poll_read(int fd, int timeout_ms, int *out_revents) {
    struct pollfd pfd;
    pfd.fd = fd;
    pfd.events = POLLIN;
    pfd.revents = 0;

    int rc = poll(&pfd, 1, timeout_ms);
    if (out_revents) {
        *out_revents = (int)pfd.revents;
    }
    if (rc < 0) {
        if (errno == EINTR) {
            return 0;
        }
        return -1;
    }
    if (rc == 0) {
        return 0;
    }
    if (pfd.revents & (POLLERR | POLLHUP | POLLNVAL)) {
        return -1;
    }
    if (pfd.revents & POLLIN) {
        return 1;
    }
    return 0;
}

#else /* Non-Linux host stubs (e.g. Windows / macOS development builds) */

int kdp_evdev_probe_caps(int fd, int *has_mt_touch, int *has_power_key, int *has_keyboard) {
    (void)fd;
    if (has_mt_touch) *has_mt_touch = 0;
    if (has_power_key) *has_power_key = 0;
    if (has_keyboard) *has_keyboard = 0;
    return -1;
}

int kdp_evdev_get_abs_range(int fd, int axis, int *out_min, int *out_max) {
    (void)fd;
    if (out_min) *out_min = 0;
    /* 53 = ABS_MT_POSITION_X, 0 = ABS_X (Clara BW 1072x1448 default mock bounds) */
    if (out_max) *out_max = (axis == 53 || axis == 0) ? 1071 : 1447;
    return 0;
}

int kdp_evdev_grab(int fd, int grab) {
    (void)fd;
    (void)grab;
    return 0;
}

int kdp_evdev_read_power_key_state(int fd) {
    (void)fd;
    return -1;
}

int kdp_evdev_stat_rdev(const char *path, unsigned int *out_major, unsigned int *out_minor) {
    (void)path;
    if (out_major) *out_major = 0;
    if (out_minor) *out_minor = 0;
    return -1;
}

int kdp_evdev_poll_read(int fd, int timeout_ms, int *out_revents) {
    (void)fd;
    (void)timeout_ms;
    if (out_revents) *out_revents = 0;
    return 1;
}

#endif /* __linux__ */
