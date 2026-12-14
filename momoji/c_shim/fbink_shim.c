#include "kdp_shim.h"

#include <stddef.h>
#include <stdint.h>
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

#else /* Real Kobo FBInk backend */

#include "fbink.h"

static int g_fbfd = -1;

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
    if (g_fbfd >= 0) {
        fbink_close(g_fbfd);
        g_fbfd = -1;
    }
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

#endif /* KDP_MOCK_FBINK */
