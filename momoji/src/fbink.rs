#[cfg(not(feature = "legacy-fbink"))]
use crate::display::fbdev::FbDev;

#[cfg(feature = "legacy-fbink")]
extern "C" {
    fn kdp_fb_init(out_w: *mut i32, out_h: *mut i32) -> i32;
    fn kdp_fb_close();
    fn kdp_fb_draw_gray(
        data: *const u8,
        w: i32,
        h: i32,
        x: i32,
        y: i32,
        wfm_code: i32,
        is_flashing: i32,
    ) -> i32;
    fn kdp_fb_print_probe_info();
}

pub struct FbInk {
    pub width: u16,
    pub height: u16,
    #[cfg(all(target_os = "linux", not(feature = "legacy-fbink"), not(test)))]
    native: FbDev,
    #[cfg(all(not(feature = "legacy-fbink"), any(not(target_os = "linux"), test)))]
    mock: FbDev,
}

impl FbInk {
    pub fn open() -> Result<Self, i32> {
        #[cfg(feature = "legacy-fbink")]
        {
            let mut width = 0;
            let mut height = 0;
            let rc = unsafe { kdp_fb_init(&mut width, &mut height) };
            if rc != 0 {
                return Err(rc);
            }
            return Ok(Self {
                width: width.max(0) as u16,
                height: height.max(0) as u16,
            });
        }

        #[cfg(all(target_os = "linux", not(feature = "legacy-fbink"), not(test)))]
        {
            let native = FbDev::open()?;
            return Ok(Self {
                width: native.width(),
                height: native.height(),
                native,
            });
        }

        #[cfg(all(not(feature = "legacy-fbink"), any(not(target_os = "linux"), test)))]
        {
            let mock = FbDev::open()?;
            Ok(Self {
                width: mock.width(),
                height: mock.height(),
                mock,
            })
        }
    }

    pub fn draw_gray(
        &self,
        data: &[u8],
        width: u16,
        height: u16,
        x: u16,
        y: u16,
        waveform: i32,
        is_flashing: bool,
    ) -> Result<(), i32> {
        let required_len = usize::from(width)
            .checked_mul(usize::from(height))
            .ok_or(-1)?;
        if data.len() < required_len {
            return Err(-1);
        }

        #[cfg(feature = "legacy-fbink")]
        {
            let rc = unsafe {
                kdp_fb_draw_gray(
                    data.as_ptr(),
                    i32::from(width),
                    i32::from(height),
                    i32::from(x),
                    i32::from(y),
                    waveform,
                    if is_flashing { 1 } else { 0 },
                )
            };
            return if rc < 0 { Err(rc) } else { Ok(()) };
        }

        #[cfg(all(target_os = "linux", not(feature = "legacy-fbink"), not(test)))]
        {
            self.native
                .draw_gray(data, width, height, x, y, waveform, is_flashing)
        }

        #[cfg(all(not(feature = "legacy-fbink"), any(not(target_os = "linux"), test)))]
        {
            self.mock
                .draw_gray(data, width, height, x, y, waveform, is_flashing)
        }
    }

    pub fn wait_for_complete(&self) -> Result<(), i32> {
        #[cfg(all(target_os = "linux", not(feature = "legacy-fbink"), not(test)))]
        {
            self.native.wait_for_complete()
        }
        #[cfg(feature = "legacy-fbink")]
        {
            Ok(())
        }
        #[cfg(all(not(feature = "legacy-fbink"), any(not(target_os = "linux"), test)))]
        {
            self.mock.wait_for_complete()
        }
    }

    pub fn print_probe_info(&self) {
        #[cfg(feature = "legacy-fbink")]
        unsafe {
            kdp_fb_print_probe_info();
        }
        #[cfg(all(target_os = "linux", not(feature = "legacy-fbink"), not(test)))]
        self.native.print_probe_info();
        #[cfg(all(not(feature = "legacy-fbink"), any(not(target_os = "linux"), test)))]
        self.mock.print_probe_info();
    }
}

#[cfg(feature = "legacy-fbink")]
impl Drop for FbInk {
    fn drop(&mut self) {
        unsafe { kdp_fb_close() };
    }
}

#[cfg(test)]
mod tests {
    use super::FbInk;

    #[test]
    fn draw_gray_rejects_a_buffer_shorter_than_its_dimensions() {
        let fb = FbInk::open().unwrap();
        assert_eq!(fb.draw_gray(&[0; 3], 2, 2, 0, 0, 2, false), Err(-1));
    }
}
