use super::super::{DisplayError, Waveform};
use super::{blit_gray, BlitInfo, Channel};

pub struct FbDev {
    width: u16,
    height: u16,
}

impl FbDev {
    pub fn open() -> Result<Self, DisplayError> {
        Ok(Self {
            width: 1072,
            height: 1448,
        })
    }

    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn height(&self) -> u16 {
        self.height
    }

    #[allow(clippy::too_many_arguments)] // mirrors the DisplayBackend::draw_gray signature
    pub fn draw_gray(
        &self,
        data: &[u8],
        width: u16,
        height: u16,
        x: u16,
        y: u16,
        _waveform: Waveform,
        _is_flashing: bool,
    ) -> Result<(), DisplayError> {
        let mut memory = vec![0; usize::from(self.width) * usize::from(self.height) * 4];
        let info = BlitInfo {
            xres: usize::from(self.width),
            yres: usize::from(self.height),
            line_length: usize::from(self.width) * 4,
            bits_per_pixel: 32,
            red: Channel {
                offset: 0,
                length: 8,
                msb_right: 0,
            },
            green: Channel {
                offset: 8,
                length: 8,
                msb_right: 0,
            },
            blue: Channel {
                offset: 16,
                length: 8,
                msb_right: 0,
            },
            transp: Channel {
                offset: 24,
                length: 8,
                msb_right: 0,
            },
            ..BlitInfo::default()
        };
        blit_gray(
            &mut memory,
            info,
            data,
            usize::from(width),
            usize::from(height),
            usize::from(x),
            usize::from(y),
        )?;
        Ok(())
    }

    pub fn wait_for_complete(&self) -> Result<(), DisplayError> {
        Ok(())
    }

    pub fn print_probe_info(&self) {
        println!("[probe][display] backend=mock-fbdev");
    }
}
