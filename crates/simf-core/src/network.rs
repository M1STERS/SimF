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
}
