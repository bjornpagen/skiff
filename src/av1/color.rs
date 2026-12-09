//! CICP color description written into the AV1 sequence header.
//!
//! Captured framebuffers are sRGB (BT.709 primaries, sRGB transfer), converted to I420 via
//! libyuv `ARGBToI420` (BT.601 matrix, studio range).

use super::ffi;

pub(crate) const PRIMARIES: ffi::AomColorPrimaries = ffi::AOM_CICP_CP_BT_709;
pub(crate) const TRANSFER: ffi::AomTransferCharacteristics = ffi::AOM_CICP_TC_SRGB;
pub(crate) const MATRIX: ffi::AomMatrixCoefficients = ffi::AOM_CICP_MC_BT_601;
pub(crate) const RANGE: ffi::AomColorRange = ffi::AOM_CR_STUDIO_RANGE;
