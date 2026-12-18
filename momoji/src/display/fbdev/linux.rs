use super::super::hwtcon::{
    next_update_marker, update_mode, waveform_mode, HwtconRect, HwtconUpdateData,
    HwtconUpdateMarkerData, FBIOGET_FSCREENINFO, FBIOGET_VSCREENINFO, HWTCON_SEND_UPDATE,
    HWTCON_WAIT_FOR_UPDATE_COMPLETE,
};
use super::super::{DisplayError, DrawGrayStats, Waveform};
use super::{blit_gray, BlitInfo, Channel, FbBitfield, FbFixScreenInfo, FbVarScreenInfo};
use std::cell::Cell;
use std::fs::OpenOptions;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::time::Instant;

fn blit_info(fix: &FbFixScreenInfo, var: &FbVarScreenInfo) -> BlitInfo {
    let channel = |field: FbBitfield| Channel {
        offset: field.offset,
        length: field.length,
        msb_right: field.msb_right,
    };
    BlitInfo {
        xres: var.xres as usize,
        yres: var.yres as usize,
        xoffset: var.xoffset as usize,
        yoffset: var.yoffset as usize,
        line_length: fix.line_length as usize,
        bits_per_pixel: var.bits_per_pixel,
        red: channel(var.red),
        green: channel(var.green),
        blue: channel(var.blue),
        transp: channel(var.transp),
    }
}

pub struct FbDev {
    fd: OwnedFd,
    mapping: std::ptr::NonNull<u8>,
    mapping_len: usize,
    finfo: FbFixScreenInfo,
    vinfo: FbVarScreenInfo,
    update_marker: Cell<u32>,
    last_marker: Cell<u32>,
    perf_debug: bool,
    last_draw_stats: Cell<Option<DrawGrayStats>>,
}

impl FbDev {
    pub fn open() -> Result<Self, DisplayError> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/fb0")
            .map_err(|err| DisplayError::Os(err.raw_os_error().unwrap_or(libc::EIO)))?;
        let fd = OwnedFd::from(file);

        let mut finfo = FbFixScreenInfo::default();
        let mut vinfo = FbVarScreenInfo::default();
        // SAFETY: `fd` is a live `/dev/fb0` descriptor and `finfo` matches `FBIOGET_FSCREENINFO`.
        if unsafe { ioctl_ptr(fd.as_fd(), FBIOGET_FSCREENINFO, &mut finfo) } < 0 {
            return Err(DisplayError::Os(last_errno()));
        }
        // SAFETY: `fd` is a live `/dev/fb0` descriptor and `vinfo` matches `FBIOGET_VSCREENINFO`.
        if unsafe { ioctl_ptr(fd.as_fd(), FBIOGET_VSCREENINFO, &mut vinfo) } < 0 {
            return Err(DisplayError::Os(last_errno()));
        }

        let mapping_len =
            usize::try_from(finfo.smem_len).map_err(|_| DisplayError::InvalidLayout)?;
        if mapping_len == 0
            || mapping_len > isize::MAX as usize
            || vinfo.xres == 0
            || vinfo.yres == 0
        {
            return Err(DisplayError::InvalidLayout);
        }
        // SAFETY: `fd` refers to `/dev/fb0`, `mapping_len` is non-zero and fits in `isize`, and
        // `MAP_SHARED` maps the framebuffer memory with offset 0.
        let mapping_ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                mapping_len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                0,
            )
        };
        if mapping_ptr == libc::MAP_FAILED {
            return Err(DisplayError::Os(last_errno()));
        }
        let mapping = match std::ptr::NonNull::new(mapping_ptr.cast::<u8>()) {
            Some(ptr) => ptr,
            None => {
                // SAFETY: `mapping_ptr` came from the preceding successful `libc::mmap` call with `mapping_len` bytes.
                unsafe { libc::munmap(mapping_ptr, mapping_len) };
                return Err(DisplayError::Os(libc::EIO));
            }
        };
        Ok(Self {
            fd,
            mapping,
            mapping_len,
            finfo,
            vinfo,
            update_marker: Cell::new(0),
            last_marker: Cell::new(0),
            perf_debug: super::perf_debug_env(),
            last_draw_stats: Cell::new(None),
        })
    }

    pub fn width(&self) -> u16 {
        self.vinfo.xres.min(u32::from(u16::MAX)) as u16
    }

    pub fn height(&self) -> u16 {
        self.vinfo.yres.min(u32::from(u16::MAX)) as u16
    }

    pub fn last_draw_stats(&self) -> Option<DrawGrayStats> {
        self.last_draw_stats.get()
    }

    #[allow(clippy::too_many_arguments)] // mirrors the DisplayBackend::draw_gray signature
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
        if self.perf_debug {
            self.last_draw_stats.set(None);
        }
        let t_blit = self.perf_debug.then(Instant::now);
        // SAFETY: The mapping remains valid for the lifetime of FbDev and has mapping_len bytes.
        // FbDev contains Cell and is !Sync, and this call has no reentrancy or aliasing.
        let frame =
            unsafe { std::slice::from_raw_parts_mut(self.mapping.as_ptr(), self.mapping_len) };
        let blit_result = blit_gray(
            frame,
            blit_info(&self.finfo, &self.vinfo),
            data,
            usize::from(width),
            usize::from(height),
            usize::from(x),
            usize::from(y),
        );
        let blit_us = t_blit.map(|s| super::duration_us(s.elapsed())).unwrap_or(0);
        let Some(rect) = blit_result? else {
            if self.perf_debug {
                self.last_draw_stats.set(Some(DrawGrayStats {
                    blit_us,
                    ioctl_us: 0,
                }));
            }
            return Ok(());
        };

        let marker = next_update_marker(self.update_marker.get());
        let mut update = HwtconUpdateData {
            update_region: HwtconRect {
                top: u32::try_from(rect.y).map_err(|_| DisplayError::InvalidLayout)?,
                left: u32::try_from(rect.x).map_err(|_| DisplayError::InvalidLayout)?,
                width: u32::try_from(rect.width).map_err(|_| DisplayError::InvalidLayout)?,
                height: u32::try_from(rect.height).map_err(|_| DisplayError::InvalidLayout)?,
            },
            waveform_mode: waveform_mode(waveform),
            update_mode: update_mode(is_flashing),
            update_marker: marker,
            flags: 0,
            dither_mode: 0,
        };
        let t_ioctl = self.perf_debug.then(Instant::now);
        // SAFETY: `self.fd` is the live `/dev/fb0` descriptor and `update` is a valid `HwtconUpdateData`.
        let rc = unsafe { ioctl_ptr(self.fd.as_fd(), HWTCON_SEND_UPDATE, &mut update) };
        let ioctl_err = (rc < 0).then(last_errno);
        if let Some(s) = t_ioctl {
            self.last_draw_stats.set(Some(DrawGrayStats {
                blit_us,
                ioctl_us: super::duration_us(s.elapsed()),
            }));
        }
        if let Some(errno) = ioctl_err {
            return Err(DisplayError::Os(errno));
        }
        self.update_marker.set(marker);
        self.last_marker.set(marker);
        Ok(())
    }

    pub fn wait_for_complete(&self) -> Result<(), DisplayError> {
        let marker = self.last_marker.get();
        if marker == 0 {
            return Ok(());
        }
        let mut request = HwtconUpdateMarkerData {
            update_marker: marker,
            collision_test: 0,
        };
        loop {
            // SAFETY: `self.fd` is the live `/dev/fb0` descriptor and `request` is a valid `HwtconUpdateMarkerData`.
            let rc = unsafe {
                ioctl_ptr(
                    self.fd.as_fd(),
                    HWTCON_WAIT_FOR_UPDATE_COMPLETE,
                    &mut request,
                )
            };
            if rc >= 0 {
                return Ok(());
            }
            let error = last_errno();
            if error == libc::EINTR {
                continue;
            }
            return Err(DisplayError::Os(error));
        }
    }

    #[expect(
        clippy::print_stdout,
        reason = "--probe-hw output intentionally uses stdout"
    )]
    pub fn print_probe_info(&self) {
        // c_char is i8 on x86_64 Linux and u8 on ARMv7 Linux.
        #[allow(clippy::unnecessary_cast)]
        let id = self
            .finfo
            .id
            .iter()
            .map(|&byte| byte as u8)
            .take_while(|&byte| byte != 0)
            .collect::<Vec<_>>();
        println!("[probe][display] backend=native-hwtcon");
        println!(
            "[probe][fbdev] finfo id=\"{}\" smem_len={} type={} visual={} line_length={}",
            String::from_utf8_lossy(&id),
            self.finfo.smem_len,
            self.finfo.kind,
            self.finfo.visual,
            self.finfo.line_length
        );
        println!(
            "[probe][fbdev] vinfo xres={} yres={} xres_virtual={} yres_virtual={} xoffset={} yoffset={} bits_per_pixel={} grayscale={} rotate={}",
            self.vinfo.xres,
            self.vinfo.yres,
            self.vinfo.xres_virtual,
            self.vinfo.yres_virtual,
            self.vinfo.xoffset,
            self.vinfo.yoffset,
            self.vinfo.bits_per_pixel,
            self.vinfo.grayscale,
            self.vinfo.rotate
        );
        println!(
            "[probe][fbdev] channel red=({},{},{}) green=({},{},{}) blue=({},{},{}) transp=({},{},{})",
            self.vinfo.red.offset,
            self.vinfo.red.length,
            self.vinfo.red.msb_right,
            self.vinfo.green.offset,
            self.vinfo.green.length,
            self.vinfo.green.msb_right,
            self.vinfo.blue.offset,
            self.vinfo.blue.length,
            self.vinfo.blue.msb_right,
            self.vinfo.transp.offset,
            self.vinfo.transp.length,
            self.vinfo.transp.msb_right
        );
    }
}

impl Drop for FbDev {
    fn drop(&mut self) {
        // Rust runs Drop before releasing fields, so munmap completes before OwnedFd closes.
        // SAFETY: `self.mapping` was returned by `libc::mmap` with `self.mapping_len` and `Drop` runs once.
        unsafe { libc::munmap(self.mapping.as_ptr().cast(), self.mapping_len) };
    }
}

/// # Safety
/// Caller must ensure `argument` points to valid, properly aligned storage matching `request` on `fd`.
unsafe fn ioctl_ptr<T>(fd: BorrowedFd<'_>, request: u32, argument: *mut T) -> libc::c_int {
    // SAFETY: Caller guarantees `argument` matches the kernel ioctl `request` on the live `fd`.
    libc::ioctl(fd.as_raw_fd(), request as _, argument)
}

fn last_errno() -> i32 {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EIO)
}
