//! - **Layer**: Layer 2（E-Ink 顯示驅動）
//! - **唯一職責**: 封裝 `/dev/fb0` 與 MTK `hwtcon` ioctl、UAPI 結構佈局與 `DisplayBackend::draw_gray` 原生灰階送出。
//! - **禁止事項**: 禁止版面排版、字形量測、前光控制與座標旋轉；僅接受已投影之原生像素。
//! - **擴充接縫**: 主機模擬與單元測試透過實作 `DisplayBackend` 注入替身。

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

#[derive(Debug, Clone, Copy)]
pub struct DrawGrayRequest<'a> {
    pub data: &'a [u8],
    pub width: u16,
    pub height: u16,
    pub x: u16,
    pub y: u16,
    pub waveform: Waveform,
    pub is_flashing: bool,
}

impl<'a> DrawGrayRequest<'a> {
    pub const fn full_screen(
        data: &'a [u8],
        width: u16,
        height: u16,
        waveform: Waveform,
        is_flashing: bool,
    ) -> Self {
        Self::region(data, (0, 0, width, height), waveform, is_flashing)
    }

    pub const fn region(
        data: &'a [u8],
        rect: (u16, u16, u16, u16),
        waveform: Waveform,
        is_flashing: bool,
    ) -> Self {
        let (x, y, width, height) = rect;
        Self {
            data,
            width,
            height,
            x,
            y,
            waveform,
            is_flashing,
        }
    }
}

#[cfg(test)]
pub struct NullDisplay;

#[cfg(test)]
impl DisplayBackend for NullDisplay {
    fn width(&self) -> u16 {
        1072
    }

    fn height(&self) -> u16 {
        1448
    }

    fn draw_gray(&self, req: DrawGrayRequest<'_>) -> Result<(), DisplayError> {
        validate_gray_buffer(req.data, req.width, req.height)
    }

    fn wait_for_complete(&self) -> Result<(), DisplayError> {
        Ok(())
    }
}

pub trait DisplayBackend {
    fn width(&self) -> u16;

    fn height(&self) -> u16;

    fn draw_gray(&self, req: DrawGrayRequest<'_>) -> Result<(), DisplayError>;

    fn wait_for_complete(&self) -> Result<(), DisplayError>;

    fn last_draw_stats(&self) -> Option<DrawGrayStats> {
        None
    }

    fn print_probe_info(&self) {}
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

    pub fn draw_gray(&self, req: DrawGrayRequest<'_>) -> Result<(), DisplayError> {
        validate_gray_buffer(req.data, req.width, req.height)?;

        self.fb.draw_gray(req)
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
    fn width(&self) -> u16 {
        self.width
    }

    fn height(&self) -> u16 {
        self.height
    }

    fn draw_gray(&self, req: DrawGrayRequest<'_>) -> Result<(), DisplayError> {
        EinkDisplay::draw_gray(self, req)
    }

    fn wait_for_complete(&self) -> Result<(), DisplayError> {
        EinkDisplay::wait_for_complete(self)
    }

    fn last_draw_stats(&self) -> Option<DrawGrayStats> {
        EinkDisplay::last_draw_stats(self)
    }

    fn print_probe_info(&self) {
        EinkDisplay::print_probe_info(self);
    }
}

#[cfg(test)]
mod tests;
