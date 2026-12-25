use super::coordinator::PairingCoordinator;
use std::sync::Arc;
use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedObjectPath;

pub(super) struct MomojiAgent {
    pub(super) coord: Arc<PairingCoordinator>,
}

#[interface(name = "org.bluez.Agent1")]
impl MomojiAgent {
    fn release(&self) {
        eprintln!("[bt-agent] Release()");
        self.coord.sink.clear();
    }

    /// Legacy (pre-SSP) keyboards: Kobo picks a PIN, user types it on the keyboard + Enter.
    fn request_pin_code(&self, device: OwnedObjectPath) -> String {
        let pin = self.coord.on_agent1_request_pin_code(device.clone());
        eprintln!("[bt-agent] RequestPinCode({}) -> {}", device.as_str(), pin);
        pin
    }

    fn display_pin_code(&self, device: OwnedObjectPath, pincode: String) {
        eprintln!(
            "[bt-agent] DisplayPinCode({}, {})",
            device.as_str(),
            pincode
        );
        self.coord.on_agent1_display_pin(device, pincode);
    }

    fn request_passkey(&self, device: OwnedObjectPath) -> u32 {
        let pk = self.coord.on_agent1_request_passkey(device.clone());
        eprintln!(
            "[bt-agent] RequestPasskey({}) -> {:06}",
            device.as_str(),
            pk
        );
        pk
    }

    /// SSP passkey entry: Kobo displays, the keyboard types.
    fn display_passkey(&self, device: OwnedObjectPath, passkey: u32, entered: u16) {
        eprintln!(
            "[bt-agent] DisplayPasskey({}, {:06}, entered={})",
            device.as_str(),
            passkey,
            entered
        );
        self.coord
            .on_agent1_display_passkey(device, passkey, entered);
    }

    /// SSP numeric comparison (e.g. Android HID keyboard emulator). Waits for user confirmation
    /// or cancellation in the E-Ink UI. Async so the D-Bus executor
    /// stays free to dispatch `Cancel()` while waiting.
    async fn request_confirmation(
        &self,
        device: OwnedObjectPath,
        passkey: u32,
    ) -> zbus::fdo::Result<()> {
        eprintln!(
            "[bt-agent] RequestConfirmation({}, {:06}) -> waiting for user",
            device.as_str(),
            passkey
        );
        let res = self
            .coord
            .on_agent1_request_confirmation(device.clone(), passkey)
            .await;
        eprintln!(
            "[bt-agent] RequestConfirmation({}) -> {:?}",
            device.as_str(),
            res.is_ok()
        );
        res
    }

    fn request_authorization(&self, device: OwnedObjectPath) {
        eprintln!(
            "[bt-agent] RequestAuthorization({}) -> accept",
            device.as_str()
        );
        self.coord.on_agent1_request_authorization(device);
    }

    fn authorize_service(&self, device: OwnedObjectPath, uuid: String) {
        eprintln!(
            "[bt-agent] AuthorizeService({}, {}) -> accept",
            device.as_str(),
            uuid
        );
    }

    fn cancel(&self) {
        eprintln!("[bt-agent] Cancel()");
        self.coord.sink.clear();
    }
}

pub(super) struct MomojiBroadcastAgent;

#[interface(name = "com.kobo.bluetooth.BroadcastAgent1")]
impl MomojiBroadcastAgent {
    #[zbus(signal)]
    async fn request_confirmed(
        emitter: &SignalEmitter<'_>,
        device: OwnedObjectPath,
        accepted: bool,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn displayed_pin_code(
        emitter: &SignalEmitter<'_>,
        device: OwnedObjectPath,
        accepted: bool,
    ) -> zbus::Result<()>;
}
