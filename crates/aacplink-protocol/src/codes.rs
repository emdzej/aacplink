//! Numeric codes used on the wire. Every enum keeps unknown values (`Other`) instead of
//! failing, because adapter firmware versions keep adding new ones.

macro_rules! wire_enum {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $var:ident = $val:expr),* $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$vm])* $var,)*
            Other(u32),
        }

        impl From<u32> for $name {
            fn from(v: u32) -> Self {
                match v {
                    $($val => Self::$var,)*
                    other => Self::Other(other),
                }
            }
        }

        impl From<$name> for u32 {
            fn from(v: $name) -> u32 {
                match v {
                    $($name::$var => $val,)*
                    $name::Other(other) => other,
                }
            }
        }
    };
}

wire_enum!(
    /// Message type field of the header.
    MessageType {
        Open = 0x01,
        Plugged = 0x02,
        Phase = 0x03,
        Unplugged = 0x04,
        Touch = 0x05,
        VideoData = 0x06,
        AudioData = 0x07,
        Command = 0x08,
        LogoType = 0x09,
        BluetoothAddress = 0x0A,
        BluetoothPin = 0x0C,
        BluetoothDeviceName = 0x0D,
        WifiDeviceName = 0x0E,
        DisconnectPhone = 0x0F,
        BluetoothPairedList = 0x12,
        ManufacturerInfo = 0x14,
        CloseDongle = 0x15,
        MultiTouch = 0x17,
        HiCarLink = 0x18,
        BoxSettings = 0x19,
        /// Clears the remembered phone (host → adapter).
        ForgetBluetoothAddr = 0x22,
        /// Adapter is connecting to the phone with this address.
        BluetoothConnectStart = 0x23,
        BluetoothConnected = 0x24,
        BluetoothDisconnect = 0x25,
        /// Adapter is discoverable and waiting for a phone to pair.
        BluetoothListen = 0x26,
        /// Pairing PIN to show the user.
        ConnectionPinCode = 0x2B,
        MediaData = 0x2A,
        SendFile = 0x99,
        HeartBeat = 0xAA,
        SoftwareVersion = 0xCC,
    }
);

wire_enum!(
    /// What kind of phone session the adapter established.
    PhoneType {
        AndroidMirror = 1,
        CarPlay = 3,
        IPhoneMirror = 4,
        AndroidAuto = 5,
        HiCar = 6,
    }
);

wire_enum!(
    /// `Command` (0x08) values, sent in both directions.
    Command {
        Invalid = 0,
        StartRecordAudio = 1,
        StopRecordAudio = 2,
        /// CarPlay "back to car" (OEM icon) pressed.
        RequestHostUi = 3,
        Siri = 5,
        /// Use the host's microphone (audio is sent over USB).
        Mic = 7,
        /// Ask for a key frame.
        Frame = 12,
        /// Use the adapter's own microphone.
        BoxMic = 15,
        EnableNightMode = 16,
        DisableNightMode = 17,
        /// Phone streams audio over Bluetooth to the car directly.
        AudioTransferOn = 22,
        /// Default: phone streams audio to the adapter, which forwards it over USB.
        AudioTransferOff = 23,
        Wifi24g = 24,
        Wifi5g = 25,
        Left = 100,
        Right = 101,
        SelectDown = 104,
        SelectUp = 105,
        Back = 106,
        Up = 113,
        Down = 114,
        Home = 200,
        Play = 201,
        Pause = 202,
        PlayOrPause = 203,
        Next = 204,
        Prev = 205,
        AcceptPhone = 300,
        RejectPhone = 301,
        RequestVideoFocus = 500,
        ReleaseVideoFocus = 501,
        WifiEnable = 1000,
        AutoConnectEnable = 1001,
        WifiConnect = 1002,
        ScanningDevice = 1003,
        DeviceFound = 1004,
        DeviceNotFound = 1005,
        ConnectDeviceFailed = 1006,
        BtConnected = 1007,
        BtDisconnected = 1008,
        WifiConnected = 1009,
        WifiDisconnected = 1010,
        BtPairStart = 1011,
        /// Host → adapter: enter pairing mode.
        WifiPair = 1012,
        GetBluetoothOnlineList = 1013,
    }
);

wire_enum!(
    /// In-band audio control, carried in an `AudioData` message with a 1-byte body.
    AudioCommand {
        OutputStart = 1,
        OutputStop = 2,
        InputConfig = 3,
        PhonecallStart = 4,
        PhonecallStop = 5,
        NaviStart = 6,
        NaviStop = 7,
        SiriStart = 8,
        SiriStop = 9,
        MediaStart = 10,
        MediaStop = 11,
        AlertStart = 12,
        AlertStop = 13,
    }
);

/// PCM format selected by the `decode_type` field of `AudioData`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioFormat {
    /// All formats are signed 16-bit little-endian interleaved.
    pub fn from_decode_type(t: u32) -> Option<Self> {
        let (sample_rate, channels) = match t {
            1 | 2 => (44_100, 2),
            3 => (8_000, 1),
            4 => (48_000, 2),
            5 => (16_000, 1),
            6 => (24_000, 1),
            7 => (16_000, 2),
            _ => return None,
        };
        Some(Self {
            sample_rate,
            channels,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_values_roundtrip() {
        assert_eq!(Command::from(12), Command::Frame);
        assert_eq!(Command::from(4242), Command::Other(4242));
        assert_eq!(u32::from(Command::Other(4242)), 4242);
        assert_eq!(u32::from(MessageType::HeartBeat), 0xAA);
    }
}
