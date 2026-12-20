/* striso_audio's test build (striso_audio_testing: SA_TESTING, on ioquay's test build): what the
 * tests, striso_audio_check and the install gate (tool/audio_gate.py) drive, and the self-test. The
 * library the app ships (striso_audio) has none of these functions; everything else is the same. */
#ifndef STRISO_AUDIO_TEST_H
#define STRISO_AUDIO_TEST_H

#include "striso_audio.h"

#ifdef __cplusplus
extern "C" {
#endif

/* The null backend only: every every_n-th buffer of the input (and, with output 1, of the output)
 * comes late_us late (ms resolution): the whole buffer, as when a device wakes late (ioquay's
 * ioq_test_late_buffers). 0 turns it off. */
SA_API void sa_test_late_buffers(int32_t late_us, int32_t every_n, int32_t output);

/* The null backend only: the input delivers a sine of hz at amplitude (both channels) instead of
 * the null capture device's silence, so the passthrough carries a known signal. hz 0: silence again. */
SA_API void sa_test_input(float hz, float amplitude);

/* The null backend only: an output asked exclusive behaves as an exclusive output whose system
 * volume is volume (linear, 0..1; the library applies it, as it does a real one's). < 0 (the
 * default): off, the output plays at 1. */
SA_API void sa_test_output_volume(float volume);

/* Self-tests of the passthrough math, the resampler, the drift servo, the WAV writer and a
 * session on the null backend. Writes a report (UTF-8 lines) into report and its scratch files
 * into dir. Returns the number of failures. Must not run while the app uses the library. */
SA_API int32_t sa_selftest(const char* dir, char* report, int32_t report_size);

#ifdef __cplusplus
}
#endif

#endif
