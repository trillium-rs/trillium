use fieldwork::Fieldwork;
use std::time::Duration;

/// TCP keepalive probe timing for a [`Transport`](crate::Transport).
///
/// With keepalive on, the operating system probes a connection once it has been silent for
/// [`idle`](Self::idle), repeats the probe every [`interval`](Self::interval), and closes the
/// connection when [`retries`](Self::retries) consecutive probes go unanswered. A peer that is
/// still reachable answers the probes however quiet it is, so keepalive only ends connections
/// whose peer went away without closing.
///
/// Not every platform can set every value. A transport applies the ones its platform supports
/// and leaves the rest at the operating system's defaults.
///
/// The default values are chosen to be reasonable for either end of an HTTP connection, and are
/// not covered by this crate's compatibility guarantees: any release may adjust them. If you want
/// sensible timing, [`TcpKeepalive::default`] is always a good choice. If you depend on specific
/// timing, set every value yourself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Fieldwork)]
#[fieldwork(get, set, with)]
pub struct TcpKeepalive {
    /// How long a connection stays silent before the first probe is sent.
    ///
    /// **Default**: 60 seconds
    #[field(copy)]
    idle: Duration,

    /// The time between probes once probing has started.
    ///
    /// **Default**: 10 seconds
    #[field(copy)]
    interval: Duration,

    /// How many consecutive unanswered probes close the connection.
    ///
    /// **Default**: 3
    retries: u32,
}

impl TcpKeepalive {
    /// Keepalive timing with the default values.
    pub const fn new() -> Self {
        Self {
            idle: Duration::from_secs(60),
            interval: Duration::from_secs(10),
            retries: 3,
        }
    }
}

impl Default for TcpKeepalive {
    fn default() -> Self {
        Self::new()
    }
}
