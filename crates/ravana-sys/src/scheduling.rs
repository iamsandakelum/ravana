//! Hardware-accelerated GPU scheduling on a card: whether the card and its
//! driver support it and whether it is on now, as the kernel reports it,
//! and the switch Windows keeps for it in the registry, which takes effect
//! only when the PC restarts. Where the switch is set the other way from
//! what the card has, a restart is still to come if the switch was written
//! since the PC started; if it was written before, Windows did not follow
//! it. Where the kernel does not say, the switch alone tells.

use windows::Wdk::Graphics::Direct3D::{
    D3DKMT_CLOSEADAPTER, D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO, D3DKMT_WDDM_2_7_CAPS,
    D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo,
    KMTQAITYPE_WDDM_2_7_CAPS,
};
use windows::Win32::Foundation::LUID;

use crate::{clock, registry};

/// The registry key that holds the switch, under `HKEY_LOCAL_MACHINE`.
pub const KEY: &str = r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers";

/// The switch's value under [`KEY`]: 2 for on, 1 for off.
pub const VALUE: &str = "HwSchMode";

/// The bit of `D3DKMT_WDDM_2_7_CAPS` set where the card and its driver
/// support it.
const SUPPORTED: u32 = 1;

/// The bit set where it is on now.
const ENABLED: u32 = 1 << 1;

/// The bit set where Windows' own policy has it on for the card.
const BY_DEFAULT: u32 = 1 << 2;

/// What the kernel reports of hardware-accelerated GPU scheduling on a
/// card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Caps {
    /// Whether the card and its driver support it.
    pub supported: bool,
    /// Whether it is on now.
    pub enabled: bool,
    /// Whether Windows' own policy has it on for the card.
    pub by_default: bool,
}

impl Caps {
    /// The caps `bits`, the value of `D3DKMT_WDDM_2_7_CAPS`, give; its
    /// other bits are left.
    const fn of_bits(bits: u32) -> Self {
        Self {
            supported: bits & SUPPORTED != 0,
            enabled: bits & ENABLED != 0,
            by_default: bits & BY_DEFAULT != 0,
        }
    }
}

/// The switch Windows keeps in the registry, as its settings set it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Switch {
    /// Turned on.
    On,
    /// Turned off.
    Off,
    /// Not set, or set to a value Windows does not give it: the card's
    /// driver and Windows' policy decide.
    Unset,
}

impl Switch {
    /// The switch a registry value of `value` sets; none read is unset.
    const fn of_value(value: Option<u32>) -> Self {
        match value {
            Some(2) => Self::On,
            Some(1) => Self::Off,
            _ => Self::Unset,
        }
    }

    /// The switch as the registry holds it now.
    pub fn read() -> Self {
        Self::of_value(registry::read_dword(KEY, VALUE))
    }

    /// The switch in a word or two, for the log.
    pub const fn words(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::Unset => "not set",
        }
    }
}

/// How the switch stands against what the card has now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Set as the card has it, or not set.
    Agrees,
    /// Set the other way since the PC started: the next restart turns the
    /// card so.
    Restart,
    /// Set the other way before the PC started: Windows did not follow it.
    Unheeded,
}

impl Standing {
    /// How `switch` stands against a card on now when `on`, the switch's
    /// key written since the PC started when `turned`.
    pub const fn of(on: bool, switch: Switch, turned: bool) -> Self {
        let against = match switch {
            Switch::On => !on,
            Switch::Off => on,
            Switch::Unset => false,
        };
        match (against, turned) {
            (false, _) => Self::Agrees,
            (true, true) => Self::Restart,
            (true, false) => Self::Unheeded,
        }
    }
}

/// Hardware-accelerated GPU scheduling on a card, as far as Windows tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheduling {
    /// The card or its driver does not support it.
    Unsupported,
    /// The card supports it.
    Supported {
        /// Whether it is on now.
        on: bool,
        /// Whether Windows' own policy has it on for the card.
        by_default: bool,
        /// How the switch stands against it.
        switch: Standing,
    },
    /// The kernel did not say: the switch alone tells.
    Switch(Switch),
}

impl Scheduling {
    /// The state `caps` and `switch` give, the switch's key written since
    /// the PC started when `turned`: unsupported where the kernel says the
    /// card does not support it; supported, the switch standing against it
    /// as [`Standing::of`] says; the switch alone where the kernel did not
    /// say.
    pub const fn of(caps: Option<Caps>, switch: Switch, turned: bool) -> Self {
        match caps {
            None => Self::Switch(switch),
            Some(caps) if !caps.supported => Self::Unsupported,
            Some(caps) => Self::Supported {
                on: caps.enabled,
                by_default: caps.by_default,
                switch: Standing::of(caps.enabled, switch, turned),
            },
        }
    }

    /// The state on the card whose locally unique id is `luid`, its high
    /// part over its low part, as the kernel reports it and the registry
    /// holds the switch.
    pub fn read(luid: u64) -> Self {
        Self::of(caps(luid), Switch::read(), turned())
    }

    /// Whether it is off on the card: supported and off now, whatever the
    /// switch says, or the switch alone turned off where the kernel does
    /// not say.
    pub const fn off(self) -> bool {
        matches!(
            self,
            Self::Supported { on: false, .. } | Self::Switch(Switch::Off)
        )
    }

    /// The state in a few words, for the log.
    pub const fn words(self) -> &'static str {
        match self {
            Self::Unsupported => "not supported",
            Self::Supported {
                on: true,
                switch: Standing::Agrees,
                ..
            } => "on",
            Self::Supported {
                on: false,
                switch: Standing::Agrees,
                ..
            } => "off",
            Self::Supported {
                on: true,
                switch: Standing::Restart,
                ..
            } => "on until the PC restarts",
            Self::Supported {
                on: false,
                switch: Standing::Restart,
                ..
            } => "off until the PC restarts",
            Self::Supported {
                on: true,
                switch: Standing::Unheeded,
                ..
            } => "on though switched off",
            Self::Supported {
                on: false,
                switch: Standing::Unheeded,
                ..
            } => "off though switched on",
            Self::Switch(_) => "not reported",
        }
    }
}

/// Whether the switch's key was written since the PC started; so too where
/// when it was written does not read.
fn turned() -> bool {
    registry::written(KEY).is_none_or(|written| written >= clock::started())
}

/// The kernel's id of the card `luid`, its high part over its low part.
fn kernel_luid(luid: u64) -> LUID {
    LUID {
        LowPart: u32::try_from(luid & u64::from(u32::MAX)).unwrap_or_default(),
        HighPart: u32::try_from(luid >> 32).unwrap_or_default().cast_signed(),
    }
}

/// What the kernel reports of hardware-accelerated GPU scheduling on the
/// card `luid`, its high part over its low part; none where the card does
/// not open or the kernel does not say, as before Windows 10 2004 or with
/// a driver older than WDDM 2.7.
pub fn caps(luid: u64) -> Option<Caps> {
    let mut open = D3DKMT_OPENADAPTERFROMLUID {
        AdapterLuid: kernel_luid(luid),
        hAdapter: 0,
    };
    if !unsafe { D3DKMTOpenAdapterFromLuid(&raw mut open) }.is_ok() {
        return None;
    }
    let bits = caps_bits(open.hAdapter);
    let close = D3DKMT_CLOSEADAPTER {
        hAdapter: open.hAdapter,
    };
    let _ = unsafe { D3DKMTCloseAdapter(&raw const close) };
    bits.map(Caps::of_bits)
}

/// The value of `D3DKMT_WDDM_2_7_CAPS` of the card open as `adapter`; none
/// where the kernel does not say.
fn caps_bits(adapter: u32) -> Option<u32> {
    let mut caps = D3DKMT_WDDM_2_7_CAPS::default();
    let mut asked = D3DKMT_QUERYADAPTERINFO {
        hAdapter: adapter,
        Type: KMTQAITYPE_WDDM_2_7_CAPS,
        pPrivateDriverData: (&raw mut caps).cast(),
        PrivateDriverDataSize: u32::try_from(size_of::<D3DKMT_WDDM_2_7_CAPS>()).ok()?,
    };
    if !unsafe { D3DKMTQueryAdapterInfo(&raw mut asked) }.is_ok() {
        return None;
    }
    Some(unsafe { caps.Anonymous.Value })
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};

    use super::{Caps, Scheduling, Standing, Switch, caps, kernel_luid, turned};

    /// Each of the three bits reads alone, with the others or none, and
    /// the bits past them are left: 0xB, as an RTX card with scheduling
    /// on reports it, is supported and on, not by Windows' policy.
    #[test]
    fn reads_the_bits() {
        for bits in 0..8_u32 {
            let caps = Caps::of_bits(bits);
            assert_eq!(caps.supported, bits & 1 != 0, "{bits}");
            assert_eq!(caps.enabled, bits & 2 != 0, "{bits}");
            assert_eq!(caps.by_default, bits & 4 != 0, "{bits}");
            assert_eq!(Caps::of_bits(bits | 0xFFFF_FFF8), caps, "{bits}");
        }
        assert_eq!(
            Caps::of_bits(0xB),
            Caps {
                supported: true,
                enabled: true,
                by_default: false,
            }
        );
    }

    /// The switch reads on at 2, off at 1, and unset when missing or at a
    /// value Windows does not give it.
    #[test]
    fn reads_the_switch() {
        assert_eq!(Switch::of_value(Some(2)), Switch::On);
        assert_eq!(Switch::of_value(Some(1)), Switch::Off);
        for value in [None, Some(0), Some(3), Some(u32::MAX)] {
            assert_eq!(Switch::of_value(value), Switch::Unset, "{value:?}");
        }
        assert_eq!(
            [Switch::On, Switch::Off, Switch::Unset].map(Switch::words),
            ["on", "off", "not set"]
        );
    }

    /// A switch set as the card has it, or not set, agrees whenever it was
    /// written; set the other way, it is a restart to come when written
    /// since the PC started, and unheeded when written before.
    #[test]
    fn stands_against_the_card() {
        for turned in [false, true] {
            for on in [false, true] {
                assert_eq!(Standing::of(on, Switch::Unset, turned), Standing::Agrees);
            }
            assert_eq!(Standing::of(true, Switch::On, turned), Standing::Agrees);
            assert_eq!(Standing::of(false, Switch::Off, turned), Standing::Agrees);
        }
        assert_eq!(Standing::of(false, Switch::On, true), Standing::Restart);
        assert_eq!(Standing::of(true, Switch::Off, true), Standing::Restart);
        assert_eq!(Standing::of(false, Switch::On, false), Standing::Unheeded);
        assert_eq!(Standing::of(true, Switch::Off, false), Standing::Unheeded);
    }

    /// A card that does not support it reads unsupported whatever the
    /// switch says and whenever it was written; one that does reads on or
    /// off as the kernel says, by Windows' policy or not, the switch
    /// standing against it; where the kernel does not say, the switch
    /// alone. Off is a card supporting it with it off now, or the switch
    /// alone turned off.
    #[test]
    fn decodes_each_state() {
        let switches = [Switch::On, Switch::Off, Switch::Unset];
        for turned in [false, true] {
            for switch in switches {
                for bits in [0, 2, 4, 6] {
                    let read = Scheduling::of(Some(Caps::of_bits(bits)), switch, turned);
                    assert_eq!(read, Scheduling::Unsupported, "{bits} {switch:?}");
                    assert!(!read.off());
                }
                let alone = Scheduling::of(None, switch, turned);
                assert_eq!(alone, Scheduling::Switch(switch));
                assert_eq!(alone.off(), switch == Switch::Off);
            }
        }
        let read =
            |bits: u32, switch, turned| Scheduling::of(Some(Caps::of_bits(bits)), switch, turned);
        let state = |on, by_default, switch| Scheduling::Supported {
            on,
            by_default,
            switch,
        };
        assert_eq!(
            read(0b011, Switch::On, true),
            state(true, false, Standing::Agrees)
        );
        assert_eq!(
            read(0b011, Switch::Off, true),
            state(true, false, Standing::Restart)
        );
        assert_eq!(
            read(0b011, Switch::Off, false),
            state(true, false, Standing::Unheeded)
        );
        assert_eq!(
            read(0b011, Switch::Unset, true),
            state(true, false, Standing::Agrees)
        );
        assert_eq!(
            read(0b001, Switch::On, true),
            state(false, false, Standing::Restart)
        );
        assert_eq!(
            read(0b001, Switch::On, false),
            state(false, false, Standing::Unheeded)
        );
        assert_eq!(
            read(0b001, Switch::Off, false),
            state(false, false, Standing::Agrees)
        );
        assert_eq!(
            read(0b001, Switch::Unset, false),
            state(false, false, Standing::Agrees)
        );
        assert_eq!(
            read(0b101, Switch::Unset, false),
            state(false, true, Standing::Agrees)
        );
        assert_eq!(
            read(0b111, Switch::Off, true),
            state(true, true, Standing::Restart)
        );
        for switch in switches {
            for turned in [false, true] {
                assert!(read(0b001, switch, turned).off());
                assert!(read(0b101, switch, turned).off());
                assert!(!read(0b011, switch, turned).off());
                assert!(!read(0b111, switch, turned).off());
            }
        }
    }

    /// Each state reads in its own words.
    #[test]
    fn words_each_state() {
        let state = |on, switch| Scheduling::Supported {
            on,
            by_default: false,
            switch,
        };
        let read = [
            Scheduling::Unsupported,
            state(true, Standing::Agrees),
            state(false, Standing::Agrees),
            state(true, Standing::Restart),
            state(false, Standing::Restart),
            state(true, Standing::Unheeded),
            state(false, Standing::Unheeded),
            Scheduling::Switch(Switch::Off),
        ]
        .map(Scheduling::words);
        assert_eq!(
            read,
            [
                "not supported",
                "on",
                "off",
                "on until the PC restarts",
                "off until the PC restarts",
                "on though switched off",
                "off though switched on",
                "not reported",
            ]
        );
    }

    /// A card's id splits into the kernel's low and high parts.
    #[test]
    fn splits_the_id() {
        let luid = kernel_luid(0x8000_0001_0001_4E2A);
        assert_eq!(luid.LowPart, 0x0001_4E2A);
        assert_eq!(luid.HighPart, i32::MIN + 1);
        let small = kernel_luid(0x14E2A);
        assert_eq!((small.LowPart, small.HighPart), (0x14E2A, 0));
    }

    /// Every card DXGI lists opens by its id and says something or nothing,
    /// never on without support, and reads as a state the same way twice;
    /// an id no card has says nothing. The switch's key was written since
    /// the PC started exactly when its time is after the start.
    #[test]
    fn reads_this_pcs_cards() {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.unwrap();
        let mut seen = 0;
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(seen) } {
            let description = unsafe { adapter.GetDesc1() }.unwrap();
            let id = description.AdapterLuid;
            let luid = (u64::from(id.HighPart.cast_unsigned()) << 32) | u64::from(id.LowPart);
            if let Some(caps) = caps(luid) {
                assert!(caps.supported || !caps.enabled, "{caps:?}");
            }
            assert_eq!(Scheduling::read(luid), Scheduling::read(luid));
            seen += 1;
        }
        assert!(seen > 0);
        assert_eq!(caps(0), None);
        let written = crate::registry::written(super::KEY).unwrap();
        assert_eq!(turned(), written >= crate::clock::started());
    }
}
