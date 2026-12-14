#include "kdp_shim.h"

#include <stddef.h>
#include <stdint.h>
#include <string.h>

#ifdef KDP_MOCK_FBINK

#include <stdio.h>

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

void kdp_fb_print_probe_info(void) {
    puts("[probe][fb] mock backend (1072x1448)");
    fflush(stdout);
}

#else /* Real Kobo FBInk backend */

#include <errno.h>
#include <linux/fb.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>

#include "fbink.h"
#include "mtk-kobo.h"

static int g_fbfd = -1;

#define PRINT_HWTCON_IOCTL(name) \
    printf("[probe][hwtcon] ioctl " #name "=0x%lx\n", (unsigned long)(name))
#define PRINT_HWTCON_CONSTANT(name) \
    printf("[probe][hwtcon] constant " #name "=0x%lx (%lu)\n", \
           (unsigned long)(name), (unsigned long)(name))
#define PRINT_HWTCON_FIELD(type, field) \
    printf("[probe][hwtcon] struct " #type "." #field \
           " offset=%zu size=%zu\n", offsetof(struct type, field), \
           sizeof(((struct type *)0)->field))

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

void kdp_fb_print_probe_info(void) {
    if (g_fbfd < 0) {
        printf("[probe][fbdev] unavailable: framebuffer is not open\n");
        return;
    }

    struct fb_fix_screeninfo finfo;
    memset(&finfo, 0, sizeof(finfo));
    if (ioctl(g_fbfd, FBIOGET_FSCREENINFO, &finfo) < 0) {
        printf("[probe][fbdev] FBIOGET_FSCREENINFO failed: %s\n", strerror(errno));
    } else {
        printf("[probe][fbdev] finfo id=\"%.*s\" smem_len=%u type=%u visual=%u line_length=%u\n",
               (int)sizeof(finfo.id), finfo.id, (unsigned int)finfo.smem_len,
               (unsigned int)finfo.type, (unsigned int)finfo.visual,
               (unsigned int)finfo.line_length);
    }

    struct fb_var_screeninfo vinfo;
    memset(&vinfo, 0, sizeof(vinfo));
    if (ioctl(g_fbfd, FBIOGET_VSCREENINFO, &vinfo) < 0) {
        printf("[probe][fbdev] FBIOGET_VSCREENINFO failed: %s\n", strerror(errno));
    } else {
        printf("[probe][fbdev] vinfo xres=%u yres=%u xres_virtual=%u yres_virtual=%u "
               "xoffset=%u yoffset=%u bits_per_pixel=%u grayscale=%u rotate=%u\n",
               vinfo.xres, vinfo.yres, vinfo.xres_virtual, vinfo.yres_virtual,
               vinfo.xoffset, vinfo.yoffset, vinfo.bits_per_pixel,
               vinfo.grayscale, vinfo.rotate);
        printf("[probe][fbdev] channel red=(%u,%u,%u) green=(%u,%u,%u) "
               "blue=(%u,%u,%u) transp=(%u,%u,%u)\n",
               vinfo.red.offset, vinfo.red.length, vinfo.red.msb_right,
               vinfo.green.offset, vinfo.green.length, vinfo.green.msb_right,
               vinfo.blue.offset, vinfo.blue.length, vinfo.blue.msb_right,
               vinfo.transp.offset, vinfo.transp.length, vinfo.transp.msb_right);
    }

    FBInkConfig cfg;
    memset(&cfg, 0, sizeof(cfg));
    cfg.is_quiet = true;
    FBInkState state;
    memset(&state, 0, sizeof(state));
    fbink_get_state(&cfg, &state);
    printf("[probe][fbink] view_width=%u view_height=%u screen_width=%u screen_height=%u "
           "bpp=%u current_rota=%u can_rotate=%u ntx_boot_rota=%u ntx_rota_quirk=%u "
           "device_id=%u device_name=\"%.*s\" device_codename=\"%.*s\" "
           "device_platform=\"%.*s\"\n",
           state.view_width, state.view_height, state.screen_width, state.screen_height,
           state.bpp, state.current_rota, state.can_rotate, state.ntx_boot_rota,
           state.ntx_rota_quirk, (unsigned int)state.device_id,
           (int)sizeof(state.device_name), state.device_name,
           (int)sizeof(state.device_codename), state.device_codename,
           (int)sizeof(state.device_platform), state.device_platform);

    printf("[probe][hwtcon] sizeof(struct hwtcon_rect)=%zu\n",
           sizeof(struct hwtcon_rect));
    PRINT_HWTCON_FIELD(hwtcon_rect, top);
    PRINT_HWTCON_FIELD(hwtcon_rect, left);
    PRINT_HWTCON_FIELD(hwtcon_rect, width);
    PRINT_HWTCON_FIELD(hwtcon_rect, height);

    printf("[probe][hwtcon] sizeof(struct hwtcon_update_marker_data)=%zu\n",
           sizeof(struct hwtcon_update_marker_data));
    PRINT_HWTCON_FIELD(hwtcon_update_marker_data, update_marker);
    PRINT_HWTCON_FIELD(hwtcon_update_marker_data, collision_test);

    printf("[probe][hwtcon] sizeof(struct hwtcon_update_data)=%zu\n",
           sizeof(struct hwtcon_update_data));
    PRINT_HWTCON_FIELD(hwtcon_update_data, update_region);
    PRINT_HWTCON_FIELD(hwtcon_update_data, waveform_mode);
    PRINT_HWTCON_FIELD(hwtcon_update_data, update_mode);
    PRINT_HWTCON_FIELD(hwtcon_update_data, update_marker);
    PRINT_HWTCON_FIELD(hwtcon_update_data, flags);
    PRINT_HWTCON_FIELD(hwtcon_update_data, dither_mode);

    PRINT_HWTCON_IOCTL(HWTCON_SET_NIGHTMODE);
    PRINT_HWTCON_IOCTL(HWTCON_SET_WAVEFORM_MODES);
    PRINT_HWTCON_IOCTL(HWTCON_SET_TEMPERATURE);
    PRINT_HWTCON_IOCTL(HWTCON_SET_AUTO_UPDATE_MODE);
    PRINT_HWTCON_IOCTL(HWTCON_GET_TEMPERATURE);
    PRINT_HWTCON_IOCTL(HWTCON_SEND_UPDATE);
    PRINT_HWTCON_IOCTL(HWTCON_WAIT_FOR_UPDATE_SUBMISSION);
    PRINT_HWTCON_IOCTL(HWTCON_WAIT_FOR_UPDATE_COMPLETE);
    PRINT_HWTCON_IOCTL(HWTCON_GET_WORK_BUFFER);
    PRINT_HWTCON_IOCTL(HWTCON_SET_PWRDOWN_DELAY);
    PRINT_HWTCON_IOCTL(HWTCON_GET_PWRDOWN_DELAY);
    PRINT_HWTCON_IOCTL(HWTCON_SET_PAUSE);
    PRINT_HWTCON_IOCTL(HWTCON_SET_RESUME);
    PRINT_HWTCON_IOCTL(HWTCON_GET_PAUSE);
    PRINT_HWTCON_IOCTL(HWTCON_SET_CFA_MODE);
    PRINT_HWTCON_IOCTL(HWTCON_GET_CFA_MODE);
    PRINT_HWTCON_IOCTL(HWTCON_GET_PANEL_INFO);

    PRINT_HWTCON_CONSTANT(HWTCON_WAVEFORM_MODE_INIT);
    PRINT_HWTCON_CONSTANT(HWTCON_WAVEFORM_MODE_DU);
    PRINT_HWTCON_CONSTANT(HWTCON_WAVEFORM_MODE_GC16);
    PRINT_HWTCON_CONSTANT(HWTCON_WAVEFORM_MODE_GL16);
    PRINT_HWTCON_CONSTANT(HWTCON_WAVEFORM_MODE_GLR16);
    PRINT_HWTCON_CONSTANT(HWTCON_WAVEFORM_MODE_REAGL);
    PRINT_HWTCON_CONSTANT(HWTCON_WAVEFORM_MODE_A2);
    PRINT_HWTCON_CONSTANT(HWTCON_WAVEFORM_MODE_GCK16);
    PRINT_HWTCON_CONSTANT(HWTCON_WAVEFORM_MODE_GLKW16);
    PRINT_HWTCON_CONSTANT(HWTCON_WAVEFORM_MODE_GCC16);
    PRINT_HWTCON_CONSTANT(HWTCON_WAVEFORM_MODE_GLRC16);
    PRINT_HWTCON_CONSTANT(HWTCON_WAVEFORM_MODE_AUTO);
    PRINT_HWTCON_CONSTANT(UPDATE_MODE_PARTIAL);
    PRINT_HWTCON_CONSTANT(UPDATE_MODE_FULL);
    PRINT_HWTCON_CONSTANT(WAVEFORM_TYPE_4BIT);
    PRINT_HWTCON_CONSTANT(WAVEFORM_TYPE_5BIT);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_FORCE_A2_OUTPUT);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_FORCE_A2_OUTPUT_WHITE);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_FORCE_A2_OUTPUT_BLACK);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_CFA_FLDS_MASK);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_CFA_EINK_AIE_S4);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_CFA_EINK_AIE_S7);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_CFA_EINK_AIE_S9);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_CFA_EINK_G0);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_CFA_EINK_G1);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_CFA_EINK_NORMAL);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_CFA_EINK_G2);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_CFA_EINK_NTX);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_CFA_EINK_NTX_SF);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_CFA_SKIP);
    PRINT_HWTCON_CONSTANT(TEMP_USE_SENSOR);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y8_Y4_Q);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y8_Y2_Q);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y8_Y1_Q);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y4_Y2_Q);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y4_Y1_Q);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y8_Y4_B);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y8_Y2_B);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y8_Y1_B);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y4_Y2_B);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y4_Y1_B);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y8_Y4_S);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y8_Y2_S);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y8_Y1_S);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y4_Y2_S);
    PRINT_HWTCON_CONSTANT(HWTCON_FLAG_USE_DITHERING_Y4_Y1_S);
    PRINT_HWTCON_CONSTANT(HWTCON_CFA_MODE_NONE);
    PRINT_HWTCON_CONSTANT(HWTCON_CFA_MODE_EINK_G1);
    PRINT_HWTCON_CONSTANT(HWTCON_CFA_MODE_EINK_AIE_S4);
    PRINT_HWTCON_CONSTANT(HWTCON_CFA_MODE_EINK_AIE_S7);
    PRINT_HWTCON_CONSTANT(HWTCON_CFA_MODE_EINK_AIE_S9);
    PRINT_HWTCON_CONSTANT(HWTCON_CFA_MODE_EINK_G0);
    PRINT_HWTCON_CONSTANT(HWTCON_CFA_MODE_EINK_G2);
    PRINT_HWTCON_CONSTANT(HWTCON_CFA_MODE_NTX);
    PRINT_HWTCON_CONSTANT(HWTCON_CFA_MODE_NTX_SF);
    PRINT_HWTCON_CONSTANT(HWTCON_CFA_MODE_EINK_NORMAL);
    PRINT_HWTCON_CONSTANT(HWTCON_CFA_MODE_DEFAULT);
    fflush(stdout);
}

#undef PRINT_HWTCON_FIELD
#undef PRINT_HWTCON_CONSTANT
#undef PRINT_HWTCON_IOCTL

#endif /* KDP_MOCK_FBINK */
