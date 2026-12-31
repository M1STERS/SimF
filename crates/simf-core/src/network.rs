//! What passes between a part that has a radio (a microcontroller whose program uses
//! Wi-Fi) and a network outside the circuit: a part takes [`NetworkInput`]s
//! ([`Subsystem::send_network`](crate::Subsystem::send_network)) and gives
//! [`NetworkOutput`]s ([`Subsystem::take_network`](crate::Subsystem::take_network)),
//! each at its time.
//!
//! Frames are Ethernet frames without their check sequence, from the destination's
//! address on: what a Wi-Fi driver gives a program's network stack and takes from it.
//! The engine only carries them.

/// Which of a part's two interfaces a frame belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// The network the part makes, which devices join.
    AccessPoint,
    /// The network the part joins.
    Station,
}

/// What a network does to a part. Its `Debug` says whether there is a password, not which.
#[derive(Clone, PartialEq, Eq)]
pub enum NetworkInput {
    /// The device with this address asks to join the part's access point. The part answers
    /// [`NetworkOutput::Joined`] or [`NetworkOutput::Refused`].
    Join {
        /// The device.
        mac: [u8; 6],
        /// The password it gives, if any.
        password: Option<String>,
    },
    /// The device with this address leaves the part's access point.
    Leave {
        /// The device.
        mac: [u8; 6],
    },
    /// The network the part finds when it looks for one to join, from now on. One it has
    /// joined already, it stays on.
    Around {
        /// The network's name; `None`, as at the start: whatever name the part looks for,
        /// with any password.
        name: Option<String>,
        /// Its password; `None` for an open network.
        password: Option<String>,
    },
    /// A frame arrives, whole at this time.
    Frame {
        /// Where.
        side: Side,
        /// The frame.
        bytes: Vec<u8>,
    },
    /// What another radio near it sent.
    Air(Air),
}

impl std::fmt::Debug for NetworkInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NetworkInput::Join { mac, password } => f
                .debug_struct("Join")
                .field("mac", mac)
                .field("password", &password.as_ref().map(|_| "(not shown)"))
                .finish(),
            NetworkInput::Around { name, password } => f
                .debug_struct("Around")
                .field("name", name)
                .field("password", &password.as_ref().map(|_| "(not shown)"))
                .finish(),
            NetworkInput::Leave { mac } => f.debug_struct("Leave").field("mac", mac).finish(),
            NetworkInput::Frame { side, bytes } => f
                .debug_struct("Frame")
                .field("side", side)
                .field("bytes", bytes)
                .finish(),
            NetworkInput::Air(air) => f.debug_tuple("Air").field(air).finish(),
        }
    }
}

/// What a part does on a network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkOutput {
    /// Its access point is up; again when its settings change.
    AccessPoint {
        /// The network's name.
        name: String,
        /// Whether joining needs a password.
        password: bool,
    },
    /// Its access point is down, and every device that had joined it is off it.
    AccessPointStopped,
    /// The device joined its access point.
    Joined {
        /// The device.
        mac: [u8; 6],
    },
    /// The device could not join its access point.
    Refused {
        /// The device.
        mac: [u8; 6],
        /// Why.
        why: String,
    },
    /// The part joined a network.
    Connected {
        /// The network's name.
        name: String,
    },
    /// The part is off the network it had joined.
    Disconnected,
    /// A frame, sent whole by this time.
    Frame {
        /// From which interface.
        side: Side,
        /// The frame.
        bytes: Vec<u8>,
    },
    /// What it sends to the other radios near it: the engine gives it to the other parts of
    /// the circuit that have one ([`NetworkInput::Air`]), and to who runs the simulation.
    Air(Air),
}

/// What one radio sends to those near it. Each part hears all of it and takes what is for
/// it. Addresses are those the radios use, the first byte sent first.
#[derive(Clone, PartialEq, Eq)]
pub enum Air {
    /// A Wi-Fi access point is up, or its settings changed.
    AccessPoint {
        /// Its address.
        mac: [u8; 6],
        /// The network's name.
        name: Vec<u8>,
        /// The security it asks for (Espressif's `wifi_auth_mode_t`: 0 for none).
        security: u8,
        /// Its channel.
        channel: u8,
    },
    /// A Wi-Fi access point is down.
    AccessPointOff {
        /// Its address.
        mac: [u8; 6],
    },
    /// A Wi-Fi station asks an access point to let it in.
    Join {
        /// The station.
        from: [u8; 6],
        /// The access point.
        to: [u8; 6],
        /// The password it gives.
        password: Vec<u8>,
    },
    /// An access point's answer to a [`Air::Join`].
    Joined {
        /// The access point.
        from: [u8; 6],
        /// The station.
        to: [u8; 6],
        /// 0 if it is in; else why not (Espressif's `wifi_err_reason_t`).
        reason: u8,
    },
    /// A Wi-Fi station leaves an access point, or an access point puts a station out.
    Left {
        /// Who leaves or puts out.
        from: [u8; 6],
        /// The other.
        to: [u8; 6],
        /// Why (`wifi_err_reason_t`).
        reason: u8,
    },
    /// An Ethernet frame between a station and its access point.
    Frame {
        /// Who sends it.
        from: [u8; 6],
        /// Who takes it.
        to: [u8; 6],
        /// The frame.
        bytes: Vec<u8>,
    },
    /// An ESP-NOW packet.
    EspNow {
        /// Who sends it.
        from: [u8; 6],
        /// Who takes it: `FF:FF:FF:FF:FF:FF` for all.
        to: [u8; 6],
        /// The channel it is sent on.
        channel: u8,
        /// The two keys that hide it, if it is encrypted.
        keys: Option<([u8; 16], [u8; 16])>,
        /// Its data.
        bytes: Vec<u8>,
    },
    /// The radio's own answer to an [`Air::EspNow`] that arrived.
    EspNowTaken {
        /// Who took it.
        from: [u8; 6],
        /// Who sent it.
        to: [u8; 6],
    },
    /// A Bluetooth packet.
    Bluetooth(BluetoothAir),
}

/// What a Bluetooth radio sends to those near it.
#[derive(Clone, PartialEq, Eq)]
pub enum BluetoothAir {
    /// Its program switched it on. No radio wave: it tells the simulation that there is one.
    On {
        /// Its public address.
        from: BluetoothAddress,
    },
    /// A Bluetooth LE advertisement.
    Advert {
        /// Its sender.
        from: BluetoothAddress,
        /// Whether one may connect to it.
        connectable: bool,
        /// Whether it answers a scanner that asks for more.
        scannable: bool,
        /// Whom it calls, if it calls one device only.
        to: Option<BluetoothAddress>,
        /// Its data, and its answer to a scanner.
        data: Vec<u8>,
        /// See `data`.
        answer: Vec<u8>,
    },
    /// Asks an advertiser, or a device of the older Bluetooth, for a connection.
    Connect {
        /// Who asks.
        from: BluetoothAddress,
        /// Whom.
        to: BluetoothAddress,
        /// LE: the connection's interval, its latency and its time-out, in the units of
        /// the Bluetooth Core Specification (1.25 ms, events, 10 ms). 0 for the older one.
        timing: [u16; 3],
        /// The older Bluetooth's class of device of who asks.
        class: u32,
    },
    /// Answers a [`BluetoothAir::Connect`]: 0 if connected, else the Specification's error.
    Connected {
        /// Who answers.
        from: BluetoothAddress,
        /// Who asked.
        to: BluetoothAddress,
        /// 0, or why not.
        status: u8,
    },
    /// Data over a connection: a piece of a packet of the logical link.
    Data {
        /// Who sends it.
        from: BluetoothAddress,
        /// Who takes it.
        to: BluetoothAddress,
        /// Whether it goes on with the packet of the piece before.
        more: bool,
        /// The piece.
        bytes: Vec<u8>,
    },
    /// New times of an LE connection (see [`BluetoothAir::Connect`]).
    Timing {
        /// Who sets them.
        from: BluetoothAddress,
        /// The other end.
        to: BluetoothAddress,
        /// Interval, latency, time-out.
        timing: [u16; 3],
    },
    /// Asks the other end of an LE connection to encrypt it.
    Encrypt {
        /// Who asks.
        from: BluetoothAddress,
        /// The other end.
        to: BluetoothAddress,
        /// Which key: the numbers the other end gave it with.
        random: [u8; 8],
        /// See `random`.
        diversifier: u16,
        /// The key itself: the other end compares it with its own.
        key: [u8; 16],
    },
    /// Answers a [`BluetoothAir::Encrypt`]: 0 if both have the same key, else the
    /// Specification's error.
    Encrypted {
        /// Who answers.
        from: BluetoothAddress,
        /// Who asked.
        to: BluetoothAddress,
        /// 0, or why not.
        status: u8,
    },
    /// The older Bluetooth: a step of two devices getting to know each other, or of
    /// checking that they do.
    Pair {
        /// Who sends it.
        from: BluetoothAddress,
        /// Who takes it.
        to: BluetoothAddress,
        /// The step.
        step: Pairing,
    },
    /// The end of a connection.
    Disconnect {
        /// Who ends it.
        from: BluetoothAddress,
        /// The other end.
        to: BluetoothAddress,
        /// Why (the Specification's error).
        reason: u8,
    },
    /// The older Bluetooth: who is near?
    Inquiry {
        /// Who asks.
        from: BluetoothAddress,
    },
    /// Answers an [`BluetoothAir::Inquiry`].
    Here {
        /// Who answers.
        from: BluetoothAddress,
        /// Who asked.
        to: BluetoothAddress,
        /// Its class of device.
        class: u32,
        /// Its extended answer, where its name is.
        extended: Vec<u8>,
    },
    /// The older Bluetooth: asks for a device's name.
    AskName {
        /// Who asks.
        from: BluetoothAddress,
        /// Whom.
        to: BluetoothAddress,
    },
    /// Answers a [`BluetoothAir::AskName`].
    Name {
        /// Who answers.
        from: BluetoothAddress,
        /// Who asked.
        to: BluetoothAddress,
        /// Its name, in UTF-8.
        name: Vec<u8>,
    },
}

/// A step of the older Bluetooth's Secure Simple Pairing (Core Specification 4.2, Vol 2,
/// Part F, 4.2), as two radios of a simulation take it: they agree on a key without the
/// sums a listener would have to break.
#[derive(Clone, PartialEq, Eq)]
pub enum Pairing {
    /// Asks to pair: what the device can show and read (`IO_Capability`), and the
    /// `Authentication_Requirements` it has.
    Ask {
        /// See above.
        io: u8,
        /// See above.
        needs: u8,
    },
    /// Its answer, the same of the other device.
    Answer {
        /// See [`Pairing::Ask`].
        io: u8,
        /// See [`Pairing::Ask`].
        needs: u8,
    },
    /// The number both show, and the key they will have.
    Number {
        /// Six digits.
        number: u32,
        /// The key.
        key: [u8; 16],
    },
    /// Its user says that the numbers are the same, or not.
    Confirm(bool),
    /// Shows that it has the key of an earlier pairing.
    Known {
        /// The key.
        key: [u8; 16],
    },
    /// Answers a [`Pairing::Known`]: 0 if it has the same, else the Specification's error.
    Checked {
        /// 0, or why not.
        status: u8,
    },
}

/// A Bluetooth device's address, the first byte written first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BluetoothAddress {
    /// The older Bluetooth's (BR/EDR), or LE's.
    pub kind: BluetoothKind,
    /// The six bytes.
    pub bytes: [u8; 6],
}

/// What a [`BluetoothAddress`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BluetoothKind {
    /// Of the older Bluetooth (BR/EDR).
    Classic,
    /// Of LE, public.
    Public,
    /// Of LE, random.
    Random,
}

/// Not the passwords nor the keys in it.
impl std::fmt::Debug for Air {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Air::AccessPoint { .. } => "AccessPoint",
            Air::AccessPointOff { .. } => "AccessPointOff",
            Air::Join { .. } => "Join",
            Air::Joined { .. } => "Joined",
            Air::Left { .. } => "Left",
            Air::Frame { .. } => "Frame",
            Air::EspNow { .. } => "EspNow",
            Air::EspNowTaken { .. } => "EspNowTaken",
            Air::Bluetooth(b) => return b.fmt(f),
        };
        f.debug_struct(name).finish_non_exhaustive()
    }
}

/// Not the keys nor the numbers in it.
impl std::fmt::Debug for Pairing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Pairing::Ask { .. } => "Ask",
            Pairing::Answer { .. } => "Answer",
            Pairing::Number { .. } => "Number",
            Pairing::Confirm(_) => "Confirm",
            Pairing::Known { .. } => "Known",
            Pairing::Checked { .. } => "Checked",
        };
        f.debug_struct(name).finish_non_exhaustive()
    }
}

/// Not the keys in it.
impl std::fmt::Debug for BluetoothAir {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            BluetoothAir::On { .. } => "On",
            BluetoothAir::Advert { .. } => "Advert",
            BluetoothAir::Connect { .. } => "Connect",
            BluetoothAir::Connected { .. } => "Connected",
            BluetoothAir::Data { .. } => "Data",
            BluetoothAir::Timing { .. } => "Timing",
            BluetoothAir::Encrypt { .. } => "Encrypt",
            BluetoothAir::Encrypted { .. } => "Encrypted",
            BluetoothAir::Pair { .. } => "Pair",
            BluetoothAir::Disconnect { .. } => "Disconnect",
            BluetoothAir::Inquiry { .. } => "Inquiry",
            BluetoothAir::Here { .. } => "Here",
            BluetoothAir::AskName { .. } => "AskName",
            BluetoothAir::Name { .. } => "Name",
        };
        f.debug_struct(name).finish_non_exhaustive()
    }
}
