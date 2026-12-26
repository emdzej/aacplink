use std::time::Duration;

use aacplink_protocol::{HEADER_LEN, Header, Incoming, Outgoing};
use rusb::{Context, Device, DeviceHandle, Direction, TransferType, UsbContext};
use tracing::{debug, info};

use crate::{Error, Result};

/// (vendor, product) IDs of known adapters.
pub const KNOWN_DEVICES: &[(u16, u16)] = &[(0x1314, 0x1520), (0x1314, 0x1521)];

const WRITE_TIMEOUT: Duration = Duration::from_secs(1);
/// Once a header has arrived its payload follows immediately; allow a slow bus.
const PAYLOAD_TIMEOUT: Duration = Duration::from_secs(2);

/// An opened adapter with its interface claimed.
pub struct Dongle {
    handle: DeviceHandle<Context>,
    iface: u8,
    ep_in: u8,
    ep_out: u8,
}

impl Dongle {
    pub fn find(ctx: &Context) -> Result<Option<Device<Context>>> {
        for dev in ctx.devices()?.iter() {
            let Ok(d) = dev.device_descriptor() else {
                continue;
            };
            if KNOWN_DEVICES.contains(&(d.vendor_id(), d.product_id())) {
                return Ok(Some(dev));
            }
        }
        Ok(None)
    }

    /// Reset the adapter. It drops off the bus for 1-3 s and must be found again.
    /// node-CarPlay found that skipping this leaves the firmware in a stale state.
    pub fn reset(dev: &Device<Context>) -> Result<()> {
        let h = dev.open()?;
        match h.reset() {
            // A reset that re-enumerates the device is reported as "not found" by libusb.
            Ok(()) | Err(rusb::Error::NotFound) | Err(rusb::Error::NoDevice) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn open(dev: &Device<Context>) -> Result<Self> {
        let d = dev.device_descriptor()?;
        let handle = dev.open()?;
        // Linux: harmless no-op elsewhere.
        let _ = handle.set_auto_detach_kernel_driver(true);
        if handle.active_configuration().ok() != Some(1) {
            let _ = handle.set_active_configuration(1);
        }
        let config = dev.active_config_descriptor()?;
        let iface = config
            .interfaces()
            .next()
            .and_then(|i| i.descriptors().next())
            .ok_or(Error::NoEndpoints)?;
        let mut ep_in = None;
        let mut ep_out = None;
        for ep in iface.endpoint_descriptors() {
            if ep.transfer_type() != TransferType::Bulk {
                continue;
            }
            match ep.direction() {
                Direction::In => ep_in = ep_in.or(Some(ep.address())),
                Direction::Out => ep_out = ep_out.or(Some(ep.address())),
            }
        }
        let (Some(ep_in), Some(ep_out)) = (ep_in, ep_out) else {
            return Err(Error::NoEndpoints);
        };
        let iface = iface.interface_number();
        handle.claim_interface(iface)?;
        let product = handle
            .read_product_string_ascii(&d)
            .unwrap_or_else(|_| "?".into());
        info!(
            "opened adapter {:04x}:{:04x} \"{product}\" iface {iface} in 0x{ep_in:02x} out 0x{ep_out:02x}",
            d.vendor_id(),
            d.product_id()
        );
        Ok(Self {
            handle,
            iface,
            ep_in,
            ep_out,
        })
    }

    pub fn send(&self, msg: &Outgoing) -> Result<()> {
        let buf = msg.encode();
        if !matches!(msg, Outgoing::HeartBeat | Outgoing::Microphone(_)) {
            debug!(kind = ?msg.kind(), len = buf.len(), "send");
        }
        let written = self.handle.write_bulk(self.ep_out, &buf, WRITE_TIMEOUT)?;
        if written != buf.len() {
            return Err(Error::ShortWrite {
                written,
                len: buf.len(),
            });
        }
        Ok(())
    }

    /// Write pre-encoded bytes (for experiments with undocumented messages).
    pub fn send_raw(&self, buf: &[u8]) -> Result<()> {
        self.handle.write_bulk(self.ep_out, buf, WRITE_TIMEOUT)?;
        Ok(())
    }

    /// Wait up to `timeout` for the next message. `Ok(None)` on timeout.
    pub fn recv(&self, timeout: Duration) -> Result<Option<Incoming>> {
        let mut hdr = [0u8; HEADER_LEN];
        match self.handle.read_bulk(self.ep_in, &mut hdr, timeout) {
            Ok(HEADER_LEN) => {}
            Ok(n) => {
                // Not a header: drop it; the next transfer realigns us.
                debug!("discarding {n}-byte fragment");
                return Ok(None);
            }
            Err(rusb::Error::Timeout) => return Ok(None),
            Err(e) => return Err(e.into()),
        }
        let header = Header::parse(&hdr)?;
        let mut payload = vec![0u8; header.len as usize];
        let mut got = 0;
        while got < payload.len() {
            got += self
                .handle
                .read_bulk(self.ep_in, &mut payload[got..], PAYLOAD_TIMEOUT)?;
        }
        Ok(Some(Incoming::decode(header, payload)?))
    }
}

impl Drop for Dongle {
    fn drop(&mut self) {
        let _ = self.handle.release_interface(self.iface);
    }
}
