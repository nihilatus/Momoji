use super::RecordedDrawCall;
use momoji::bluetooth::{BluetoothBackend, BtStatusSnapshot, ConnectOutcome};
use momoji::display::{DisplayBackend, DisplayError, DrawGrayRequest};
use momoji::hardware::{DeviceState, HardwareBackend};
use momoji::kernel::{BtDeviceRow, BtErrorKind, BtStatusKind, SysfsKeyboardNode};
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex};

pub struct VirtualEinkDisplay {
    pub width: usize,
    pub height: usize,
    panel_pixels: RefCell<Vec<u8>>,
    pending_calls: RefCell<Vec<RecordedDrawCall>>,
    wait_calls: Cell<usize>,
    last_captured_wait_calls: Cell<usize>,
}

impl VirtualEinkDisplay {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            panel_pixels: RefCell::new(vec![0xFFu8; width * height]),
            pending_calls: RefCell::new(Vec::new()),
            wait_calls: Cell::new(0),
            last_captured_wait_calls: Cell::new(0),
        }
    }

    pub fn take_calls(&self) -> Vec<RecordedDrawCall> {
        std::mem::take(&mut *self.pending_calls.borrow_mut())
    }

    pub fn take_wait_calls_delta(&self) -> usize {
        let total = self.wait_calls.get();
        let prev = self.last_captured_wait_calls.replace(total);
        total.saturating_sub(prev)
    }

    pub fn wait_calls(&self) -> usize {
        self.wait_calls.get()
    }

    pub fn panel_pixels(&self) -> Vec<u8> {
        self.panel_pixels.borrow().clone()
    }
}

impl DisplayBackend for VirtualEinkDisplay {
    fn width(&self) -> u16 {
        self.width as u16
    }
    fn height(&self) -> u16 {
        self.height as u16
    }
    fn draw_gray(&self, req: DrawGrayRequest<'_>) -> Result<(), DisplayError> {
        let (w, h, x0, y0) = (
            usize::from(req.width),
            usize::from(req.height),
            usize::from(req.x),
            usize::from(req.y),
        );
        let required = w.checked_mul(h).ok_or(DisplayError::InvalidBuffer)?;
        if req.data.len() < required {
            return Err(DisplayError::InvalidBuffer);
        }
        if x0.saturating_add(w) > self.width || y0.saturating_add(h) > self.height {
            return Err(DisplayError::InvalidLayout);
        }
        let mut panel = self.panel_pixels.borrow_mut();
        for row in 0..h {
            let dst_start = (y0 + row) * self.width + x0;
            let src_start = row * w;
            panel[dst_start..dst_start + w].copy_from_slice(&req.data[src_start..src_start + w]);
        }
        self.pending_calls.borrow_mut().push(RecordedDrawCall {
            x: req.x,
            y: req.y,
            w: req.width,
            h: req.height,
            waveform: req.waveform,
            is_flashing: req.is_flashing,
        });
        Ok(())
    }

    fn wait_for_complete(&self) -> Result<(), DisplayError> {
        self.wait_calls.set(self.wait_calls.get() + 1);
        Ok(())
    }
}

pub struct VirtualHardware {
    pub state: DeviceState,
}

impl Default for VirtualHardware {
    fn default() -> Self {
        Self {
            state: DeviceState {
                brightness: 30,
                warmth: 20,
                battery_pct: 85,
                has_brightness: true,
                has_warmth: true,
                is_charging: false,
            },
        }
    }
}

impl HardwareBackend for VirtualHardware {
    fn set_frontlight(&mut self, brightness: Option<u8>, warmth: Option<u8>) {
        if let Some(b) = brightness {
            self.state.brightness = b.min(100);
        }
        if let Some(w) = warmth {
            self.state.warmth = w.min(100);
        }
    }

    fn read_state(&mut self) -> DeviceState {
        self.state
    }
}

#[derive(Clone)]
pub struct MockBtState {
    pub powered: bool,
    pub scanning: bool,
    pub status: BtStatusKind,
    pub devices: Vec<BtDeviceRow>,
    pub uhid_nodes: Vec<SysfsKeyboardNode>,
}

impl Default for MockBtState {
    fn default() -> Self {
        Self {
            powered: true,
            scanning: false,
            status: BtStatusKind::Idle,
            devices: Vec::new(),
            uhid_nodes: Vec::new(),
        }
    }
}

pub struct VirtualBluetoothBackend {
    shared: Arc<Mutex<MockBtState>>,
}

impl VirtualBluetoothBackend {
    pub fn new(shared: Arc<Mutex<MockBtState>>) -> Self {
        Self { shared }
    }
}

impl BluetoothBackend for VirtualBluetoothBackend {
    fn refresh_status(&mut self) -> BtStatusSnapshot {
        let st = self.shared.lock().unwrap();
        BtStatusSnapshot {
            powered: st.powered,
            scanning: st.scanning,
            status: st.status.clone(),
            pairing_prompt: None,
            connecting_mac: None,
            devices: st.devices.clone(),
            was_activated: st.powered,
        }
    }

    fn set_powered(&mut self, enabled: bool) -> Result<(), BtErrorKind> {
        let mut st = self.shared.lock().unwrap();
        st.powered = enabled;
        if !enabled {
            st.scanning = false;
            st.status = BtStatusKind::Custom("Bluetooth オフ".to_string());
        } else {
            st.status = BtStatusKind::Idle;
        }
        Ok(())
    }

    fn set_scanning(&mut self, enabled: bool) -> Result<(), BtErrorKind> {
        let mut st = self.shared.lock().unwrap();
        st.scanning = enabled;
        st.status = if enabled {
            BtStatusKind::Custom("周辺デバイスをスキャン中...".to_string())
        } else {
            BtStatusKind::Idle
        };
        Ok(())
    }

    fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, BtErrorKind> {
        let mut st = self.shared.lock().unwrap();
        for dev in &mut st.devices {
            if dev.mac.eq_ignore_ascii_case(mac) {
                dev.connected = true;
                dev.paired = true;
                return Ok(ConnectOutcome {
                    mac: dev.mac.clone(),
                    name: Some(dev.name.clone()),
                    paired: true,
                });
            }
        }
        Err(BtErrorKind::Raw("対象デバイスが見つかりません".to_string()))
    }

    fn disconnect_device(&mut self, mac: &str) -> Result<(), BtErrorKind> {
        let mut st = self.shared.lock().unwrap();
        for dev in &mut st.devices {
            if dev.mac.eq_ignore_ascii_case(mac) {
                dev.connected = false;
                return Ok(());
            }
        }
        Ok(())
    }

    fn remove_device(&mut self, mac: &str) -> Result<(), BtErrorKind> {
        let mut st = self.shared.lock().unwrap();
        st.devices.retain(|d| !d.mac.eq_ignore_ascii_case(mac));
        Ok(())
    }
}
