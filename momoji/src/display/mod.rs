pub mod fbdev;
pub mod hwtcon;

use fbdev::FbDev;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waveform {
    Du,
    #[allow(dead_code)] // waveform variant reserved for the hwtcon ABI; not yet emitted
    A2,
    Gc16,
    #[allow(dead_code)] // waveform variant reserved for future automatic selection
    Auto,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DrawGrayStats {
    pub blit_us: u64,
    pub ioctl_us: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayError {
    InvalidBuffer,
    InvalidLayout,
    Os(i32),
}

impl std::fmt::Display for DisplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidBuffer => write!(f, "invalid pixel buffer length or dimensions"),
            Self::InvalidLayout => write!(f, "invalid framebuffer layout or pixel format"),
            Self::Os(errno) => write!(f, "{}", std::io::Error::from_raw_os_error(*errno)),
        }
    }
}

impl std::error::Error for DisplayError {}

pub(crate) fn validate_gray_buffer(
    data: &[u8],
    width: u16,
    height: u16,
) -> Result<(), DisplayError> {
    let required_len = usize::from(width)
        .checked_mul(usize::from(height))
        .ok_or(DisplayError::InvalidBuffer)?;
    if data.len() < required_len {
        return Err(DisplayError::InvalidBuffer);
    }
    Ok(())
}

#[cfg(test)]
pub struct NullDisplay;

#[cfg(test)]
impl DisplayBackend for NullDisplay {
    #[allow(clippy::too_many_arguments)] // draw_gray shape mirrors the fbdev/hwtcon hardware call
    fn draw_gray(
        &self,
        data: &[u8],
        width: u16,
        height: u16,
        _x: u16,
        _y: u16,
        _waveform: Waveform,
        _is_flashing: bool,
    ) -> Result<(), DisplayError> {
        validate_gray_buffer(data, width, height)
    }

    fn wait_for_complete(&self) -> Result<(), DisplayError> {
        Ok(())
    }
}

pub trait DisplayBackend {
    #[allow(clippy::too_many_arguments)] // draw_gray shape mirrors the fbdev/hwtcon hardware call
    fn draw_gray(
        &self,
        data: &[u8],
        width: u16,
        height: u16,
        x: u16,
        y: u16,
        waveform: Waveform,
        is_flashing: bool,
    ) -> Result<(), DisplayError>;

    fn wait_for_complete(&self) -> Result<(), DisplayError>;

    fn last_draw_stats(&self) -> Option<DrawGrayStats> {
        None
    }
}

pub struct EinkDisplay {
    pub width: u16,
    pub height: u16,
    fb: FbDev,
}

impl EinkDisplay {
    pub fn open() -> Result<Self, DisplayError> {
        let fb = FbDev::open()?;
        Ok(Self {
            width: fb.width(),
            height: fb.height(),
            fb,
        })
    }

    #[allow(clippy::too_many_arguments)] // draw_gray shape mirrors the fbdev/hwtcon hardware call
    pub fn draw_gray(
        &self,
        data: &[u8],
        width: u16,
        height: u16,
        x: u16,
        y: u16,
        waveform: Waveform,
        is_flashing: bool,
    ) -> Result<(), DisplayError> {
        validate_gray_buffer(data, width, height)?;

        self.fb
            .draw_gray(data, width, height, x, y, waveform, is_flashing)
    }

    pub fn wait_for_complete(&self) -> Result<(), DisplayError> {
        self.fb.wait_for_complete()
    }

    pub fn last_draw_stats(&self) -> Option<DrawGrayStats> {
        self.fb.last_draw_stats()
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
    ) -> Result<(), DisplayError> {
        EinkDisplay::draw_gray(self, data, width, height, x, y, waveform, is_flashing)
    }

    fn wait_for_complete(&self) -> Result<(), DisplayError> {
        EinkDisplay::wait_for_complete(self)
    }

    fn last_draw_stats(&self) -> Option<DrawGrayStats> {
        EinkDisplay::last_draw_stats(self)
    }
}

#[cfg(test)]
mod tests;
