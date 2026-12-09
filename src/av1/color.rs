//! CICP color description written into the AV1 sequence header, derived exhaustively from
//! `crate::convert::COLOR` so picture fill, libyuv conversion, and bitstream signaling share
//! one source of truth and cannot drift.

use super::ffi;
use crate::convert::{ColorSpace, COLOR};

pub(crate) struct Cicp {
    pub primaries: ffi::AomColorPrimaries,
    pub transfer: ffi::AomTransferCharacteristics,
    pub matrix: ffi::AomMatrixCoefficients,
    pub range: ffi::AomColorRange,
}

pub(crate) const fn cicp() -> Cicp {
    match COLOR {
        ColorSpace::SrgbFullBt601 => Cicp {
            primaries: ffi::AOM_CICP_CP_BT_709,
            transfer: ffi::AOM_CICP_TC_SRGB,
            matrix: ffi::AOM_CICP_MC_BT_601,
            range: ffi::AOM_CR_FULL_RANGE,
        },
    }
}
