//! The network cards of PCs.

use libdelta::Result;
use libdelta::delta_abi::{
    ControllerInfo, NET_ATHEROS, NET_ATHEROS_FAST, NET_E100, NET_E1000, NET_IGB, NET_RTL8139,
    NET_RTL8169, errno,
};

use crate::{atheros, e100, e1000, rtl8139, rtl8169, run};

/// Offers the network of the card. Only returns if that fails.
pub fn serve(info: &ControllerInfo) -> Result<()> {
    match info.kind {
        NET_E1000 => run(e1000::E1000::new(info.virt_base, false)?, info.kind),
        NET_IGB => run(e1000::E1000::new(info.virt_base, true)?, info.kind),
        NET_E100 => run(e100::E100::new(info.virt_base)?, info.kind),
        NET_ATHEROS | NET_ATHEROS_FAST => {
            let gigabit = info.kind == NET_ATHEROS;
            run(atheros::Atheros::new(info.virt_base, gigabit)?, info.kind)
        }
        NET_RTL8139 => run(rtl8139::Rtl8139::new(info.virt_base as u16)?, info.kind),
        NET_RTL8169 => run(rtl8169::Rtl8169::new(info.virt_base)?, info.kind),
        _ => Err(errno::ENODEV),
    }
}
