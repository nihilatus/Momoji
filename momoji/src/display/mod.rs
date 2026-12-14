pub mod fbdev;
pub mod hwtcon;

use fbdev::FbDev;

pub struct EinkDisplay {
    pub width: u16,
    pub height: u16,
    #[cfg(all(target_os = "linux", not(test)))]
    native: FbDev,
    #[cfg(any(not(target_os = "linux"), test))]
    mock: FbDev,
}

impl EinkDisplay {
    pub fn open() -> Result<Self, i32> {
        #[cfg(all(target_os = "linux", not(test)))]
        {
            let native = FbDev::open()?;
            Ok(Self {
                width: native.width(),
                height: native.height(),
                native,
            })
        }

        #[cfg(any(not(target_os = "linux"), test))]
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

        #[cfg(all(target_os = "linux", not(test)))]
        {
            self.native
                .draw_gray(data, width, height, x, y, waveform, is_flashing)
        }

        #[cfg(any(not(target_os = "linux"), test))]
        {
            self.mock
                .draw_gray(data, width, height, x, y, waveform, is_flashing)
        }
    }

    pub fn wait_for_complete(&self) -> Result<(), i32> {
        #[cfg(all(target_os = "linux", not(test)))]
        {
            self.native.wait_for_complete()
        }
        #[cfg(any(not(target_os = "linux"), test))]
        {
            self.mock.wait_for_complete()
        }
    }

    pub fn print_probe_info(&self) {
        #[cfg(all(target_os = "linux", not(test)))]
        self.native.print_probe_info();
        #[cfg(any(not(target_os = "linux"), test))]
        self.mock.print_probe_info();
    }
}

#[cfg(test)]
mod tests {
    use super::EinkDisplay;

    #[test]
    fn draw_gray_rejects_a_buffer_shorter_than_its_dimensions() {
        let display = EinkDisplay::open().unwrap();
        assert_eq!(display.draw_gray(&[0; 3], 2, 2, 0, 0, 2, false), Err(-1));
    }
}
