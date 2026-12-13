#ifndef KDP_SHIM_H
#define KDP_SHIM_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* =========================================================================
 * Waveform codes passed from Rust FFI to kdp_fb_draw_gray()
 * ========================================================================= */
enum kdp_wfm_code {
    KDP_WFM_DU   = 0,
    KDP_WFM_A2   = 1,
    KDP_WFM_GC16 = 2
};

/* =========================================================================
 * FBInk e-ink framebuffer display FFI shim (fbink_shim.c)
 * ========================================================================= */
int  kdp_fb_init(int *out_w, int *out_h);
void kdp_fb_close(void);
int  kdp_fb_save_screen(void);
int  kdp_fb_restore_screen(void);
int  kdp_fb_draw_gray(const uint8_t *data, int w, int h, int x, int y, int wfm_code, int is_flashing);
int  kdp_fb_full_refresh(void);
int  kdp_fb_soft_refresh(void);
int  kdp_fb_clear(uint8_t gray);
int  kdp_fb_print_status(const char *msg);

#ifdef __cplusplus
}
#endif

#endif /* KDP_SHIM_H */
