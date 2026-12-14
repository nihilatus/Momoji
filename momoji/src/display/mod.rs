pub mod fbdev;
pub mod hwtcon;

use fbdev::FbDev;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waveform {
    Du,
    #[allow(dead_code)]
    A2,
    Gc16,
    #[allow(dead_code)]
    Auto,
}

impl Waveform {
    fn code(self) -> i32 {
        match self {
            Self::Du => 0,
            Self::A2 => 1,
            Self::Gc16 => 2,
            Self::Auto => 3,
        }
    }
}

pub trait DisplayBackend {
    #[allow(clippy::too_many_arguments)]
    fn draw_gray(
        &self,
        data: &[u8],
        width: u16,
        height: u16,
        x: u16,
        y: u16,
        waveform: Waveform,
        is_flashing: bool,
    ) -> Result<(), i32>;

    fn wait_for_complete(&self) -> Result<(), i32>;
}

pub struct EinkDisplay {
    pub width: u16,
    pub height: u16,
    fb: FbDev,
}

impl EinkDisplay {
    pub fn open() -> Result<Self, i32> {
        let fb = FbDev::open()?;
        Ok(Self {
            width: fb.width(),
            height: fb.height(),
            fb,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_gray(
        &self,
        data: &[u8],
        width: u16,
        height: u16,
        x: u16,
        y: u16,
        waveform: Waveform,
        is_flashing: bool,
    ) -> Result<(), i32> {
        let required_len = usize::from(width)
            .checked_mul(usize::from(height))
            .ok_or(-1)?;
        if data.len() < required_len {
            return Err(-1);
        }

        self.fb
            .draw_gray(data, width, height, x, y, waveform.code(), is_flashing)
    }

    pub fn wait_for_complete(&self) -> Result<(), i32> {
        self.fb.wait_for_complete()
    }

    pub fn print_probe_info(&self) {
        self.fb.print_probe_info();
    }
}

impl DisplayBackend for EinkDisplay {
    fn draw_gray(
        &self,
        data: &[u8],
        width: u16,
        height: u16,
        x: u16,
        y: u16,
        waveform: Waveform,
        is_flashing: bool,
    ) -> Result<(), i32> {
        EinkDisplay::draw_gray(self, data, width, height, x, y, waveform, is_flashing)
    }

    fn wait_for_complete(&self) -> Result<(), i32> {
        EinkDisplay::wait_for_complete(self)
    }
}

#[cfg(test)]
mod tests {
    use super::{EinkDisplay, Waveform};

    #[test]
    fn draw_gray_rejects_a_buffer_shorter_than_its_dimensions() {
        let display = EinkDisplay::open().unwrap();
        assert_eq!(
            display.draw_gray(&[0; 3], 2, 2, 0, 0, Waveform::Gc16, false),
            Err(-1)
        );
    }
}
