#include <stdint.h>
#include <stddef.h>
#include <string.h>
#include <stdio.h>

#ifdef __linux__
#include <errno.h>
#include <poll.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <linux/input.h>

static int kdp_test_bit(const unsigned char *bits, int bit) {
    return (bits[bit / 8] & (1 << (bit % 8))) != 0;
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
#else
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
#endif

#ifdef KDP_MOCK_FBINK

static int mock_w = 1072;
static int mock_h = 1448;

int kdp_fb_init(int *out_w, int *out_h) {
    if (out_w) *out_w = mock_w;
    if (out_h) *out_h = mock_h;
    return 0;
}

void kdp_fb_close(void) {}

int kdp_fb_draw_gray(const uint8_t *data, int w, int h, int x, int y, int wfm_code, int is_flashing) {
    (void)data; (void)w; (void)h; (void)x; (void)y; (void)wfm_code; (void)is_flashing;
    return 0;
}

int kdp_fb_full_refresh(void) {
    return 0;
}

int kdp_fb_soft_refresh(void) {
    return 0;
}

int kdp_fb_clear(uint8_t gray) {
    (void)gray;
    return 0;
}

int kdp_fb_print_status(const char *msg) {
    if (msg) {
        fprintf(stderr, "[MOCK FBInk] %s\n", msg);
    }
    return 0;
}

int kdp_fb_save_screen(void) {
    return 0;
}

int kdp_fb_restore_screen(void) {
    return 0;
}

#else

#include "fbink.h"

static int g_fbfd = -1;
static FBInkDump g_saved_dump = { 0 };
static int g_has_saved_dump = 0;

int kdp_fb_init(int *out_w, int *out_h) {
    g_fbfd = fbink_open();
    if (g_fbfd < 0) {
        return -1;
    }

    FBInkConfig cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.is_quiet = true;
    if (fbink_init(g_fbfd, &cfg) < 0) {
        fbink_close(g_fbfd);
        g_fbfd = -1;
        return -2;
    }

    FBInkState state;
    memset(&state, 0, sizeof(state));
    fbink_get_state(&cfg, &state);

    if (out_w) *out_w = (int)state.view_width;
    if (out_h) *out_h = (int)state.view_height;
    return 0;
}

void kdp_fb_close(void) {
    if (g_has_saved_dump) {
        fbink_free_dump_data(&g_saved_dump);
        memset(&g_saved_dump, 0, sizeof(g_saved_dump));
        g_has_saved_dump = 0;
    }
    if (g_fbfd >= 0) {
        fbink_close(g_fbfd);
        g_fbfd = -1;
    }
}

int kdp_fb_save_screen(void) {
    if (g_fbfd < 0) return -1;
    if (g_has_saved_dump) {
        fbink_free_dump_data(&g_saved_dump);
        memset(&g_saved_dump, 0, sizeof(g_saved_dump));
        g_has_saved_dump = 0;
    }
    int rc = fbink_dump(g_fbfd, &g_saved_dump);
    if (rc == 0) {
        g_has_saved_dump = 1;
    }
    return rc;
}

int kdp_fb_restore_screen(void) {
    if (g_fbfd < 0 || !g_has_saved_dump) return -1;
    FBInkConfig cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.is_quiet = true;
    cfg.is_flashing = true;
    cfg.wfm_mode = WFM_GC16;
    return fbink_restore(g_fbfd, &cfg, &g_saved_dump);
}

int kdp_fb_draw_gray(const uint8_t *data, int w, int h, int x, int y, int wfm_code, int is_flashing) {
    if (g_fbfd < 0 || !data || w <= 0 || h <= 0) {
        return -1;
    }

    FBInkConfig cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.is_flashing = (is_flashing != 0);
    cfg.dithering_mode = HWD_PASSTHROUGH;

    switch (wfm_code) {
        case 0:
            cfg.wfm_mode = WFM_DU;
            break;
        case 1:
            cfg.wfm_mode = WFM_A2;
            break;
        case 2:
            cfg.wfm_mode = WFM_GC16;
            break;
        default:
            cfg.wfm_mode = WFM_AUTO;
            break;
    }

    size_t len = (size_t)w * (size_t)h;
    return fbink_print_raw_data(g_fbfd, data, w, h, len, (short int)x, (short int)y, &cfg);
}

int kdp_fb_full_refresh(void) {
    if (g_fbfd < 0) return -1;
    FBInkConfig cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.is_flashing = true;
    cfg.wfm_mode = WFM_GC16;
    return fbink_refresh(g_fbfd, 0, 0, 0, 0, &cfg);
}

/*
 * Ghost-cleaning refresh WITHOUT the black flash, like Nickel's page turns.
 * Full update mode (every pixel is re-driven) + REAGL waveform. On MTK hwtcon devices
 * (Clara BW / Clara 2E / Libra 2 MTK) FBInk maps WFM_REAGL to the native GLR16 mode.
 * Returns <0 if the waveform was rejected so the caller can fall back to a GC16 flash.
 */
int kdp_fb_soft_refresh(void) {
    if (g_fbfd < 0) return -1;
    FBInkConfig cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.is_quiet = true;
    cfg.is_flashing = true; /* UPDATE_MODE_FULL: re-drive all pixels; GLR16 itself does not flash black */

    cfg.wfm_mode = WFM_REAGL;
    return fbink_refresh(g_fbfd, 0, 0, 0, 0, &cfg);
}

int kdp_fb_clear(uint8_t gray) {
    if (g_fbfd < 0) return -1;
    FBInkConfig cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.is_flashing = true;
    cfg.wfm_mode = WFM_GC16;
    cfg.bg_color = (gray < 128) ? BG_BLACK : BG_WHITE;
    return fbink_cls(g_fbfd, &cfg, NULL, false);
}

int kdp_fb_print_status(const char *msg) {
    if (g_fbfd < 0 || !msg) return -1;
    FBInkConfig cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.is_centered = true;
    cfg.is_halfway = true;
    cfg.is_cleared = true;
    cfg.is_flashing = true;
    cfg.wfm_mode = WFM_GC16;
    return fbink_print(g_fbfd, msg, &cfg);
}

#endif
