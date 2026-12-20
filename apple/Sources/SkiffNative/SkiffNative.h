#ifndef SKIFF_NATIVE_H
#define SKIFF_NATIVE_H
#include <stdint.h>

// Scalar tags only. The viewer owns all data and lifetimes. From low to high,
// phase (4 bits), expectation (4), effect (8), four ordered commands (4 each).
uint32_t skiff_viewer_step_v1(uint32_t phase, uint32_t expectation, uint32_t signal);

// First five bytes, little-endian. Zero means more input, UINT64_MAX means
// overlong. Otherwise the result is (length << 8) | bytes_consumed.
uint64_t skiff_frame_length_v1(uint64_t bytes, uint32_t count);
#endif
