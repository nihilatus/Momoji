#include "kdp_shim.h"

#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#ifdef KDP_MOCK_FBINK

static const int MOCK_SCREEN_W = 1072;
static const int MOCK_SCREEN_H = 1448;

int kdp_fb_init(int *out_w, int *out_h) {
    if (out_w) *out_w = MOCK_SCREEN_W;
    if (out_h) *out_h = MOCK_SCREEN_H;
    return 0;
}

void kdp_fb_close(void) {}

int kdp_fb_save_screen(void) {
    return 0;
}

int kdp_fb_restore_screen(void) {
    return 0;
}

int kdp_fb_draw_gray(const uint8_t *data, int w, int h, int x, int y, int wfm_code, int is_flashing) {
    (void)data;
    (void)w;
    (void)h;
    (void)x;
    (void)y;
    (void)wfm_code;
    (void)is_flashing;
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

#else /* Real Kobo FBInk backend */

#include "fbink.h"

static int g_fbfd = -1;
static FBInkDump g_saved_dump = { 0 };
static int g_has_saved_dump = 0;

static void kdp_fb_clear_saved_dump(void) {
    if (g_has_saved_dump) {
        fbink_free_dump_data(&g_saved_dump);
        memset(&g_saved_dump, 0, sizeof(g_saved_dump));
        g_has_saved_dump = 0;
    }
}

static uint8_t kdp_fb_map_wfm(int wfm_code) {
    switch (wfm_code) {
        case KDP_WFM_DU:
            return WFM_DU;
        case KDP_WFM_A2:
            return WFM_A2;
        case KDP_WFM_GC16:
            return WFM_GC16;
        default:
            return WFM_AUTO;
    }
}

int kdp_fb_init(int *out_w, int *out_h) {
    /* Guard against leaking an existing fd if init is invoked more than once. */
    if (g_fbfd >= 0) {
        kdp_fb_close();
    }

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
    kdp_fb_clear_saved_dump();
    if (g_fbfd >= 0) {
        fbink_close(g_fbfd);
        g_fbfd = -1;
    }
}

int kdp_fb_save_screen(void) {
    if (g_fbfd < 0) return -1;
    kdp_fb_clear_saved_dump();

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
    cfg.is_quiet = true;
    cfg.is_flashing = (is_flashing != 0);
    cfg.dithering_mode = HWD_PASSTHROUGH;
    cfg.wfm_mode = kdp_fb_map_wfm(wfm_code);

    size_t len = (size_t)w * (size_t)h;
    return fbink_print_raw_data(g_fbfd, data, w, h, len, (short int)x, (short int)y, &cfg);
}

int kdp_fb_full_refresh(void) {
    if (g_fbfd < 0) return -1;

    FBInkConfig cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.is_quiet = true;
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
    cfg.is_quiet = true;
    cfg.is_flashing = true;
    cfg.wfm_mode = WFM_GC16;
    cfg.bg_color = (gray < 128) ? BG_BLACK : BG_WHITE;
    return fbink_cls(g_fbfd, &cfg, NULL, false);
}

int kdp_fb_print_status(const char *msg) {
    if (g_fbfd < 0 || !msg) return -1;

    FBInkConfig cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.is_quiet = true;
    cfg.is_centered = true;
    cfg.is_halfway = true;
    cfg.is_cleared = true;
    cfg.is_flashing = true;
    cfg.wfm_mode = WFM_GC16;
    return fbink_print(g_fbfd, msg, &cfg);
}

#endif /* KDP_MOCK_FBINK */
