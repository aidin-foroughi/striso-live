/* The audio math of striso_audio, free of devices and threads so the self-test can run it on a
 * simulated clock: atomics, a lock-free single-producer single-consumer ring, a windowed-sinc
 * resampler and the passthrough (ring + resampler + drift servo + fades + gain).
 *
 * The passthrough, input clock to output clock:
 *   capture callback  -> sa_pass_push: frames into the ring, the time of the block noted
 *   playback callback -> sa_pass_pull: the "virtual fill" (ring + resampler backlog + the frames
 *       the input has produced since its last block, from the time) is smoothed and held at a
 *       target by a PI servo on the resampling ratio, so the ring neither runs dry nor fills up
 *       when the two devices' clocks differ (they always do: the Striso runs on its codec clock).
 *       A correction of 100 ppm is 0.17 cents: inaudible.
 * The target is what the ring must hold so the output never finds it empty: the longest wait for
 * the input (its largest interval between bursts, measured over the last half minute) + the output's
 * largest single take + the resampler's look-ahead + a small safety, + a margin that grows after an
 * underrun and shrinks again after stable playing (hysteresis: only when the smallest slack seen
 * allows it). Measuring bursts, not callbacks, matters: miniaudio splits a device buffer into
 * several callbacks, and a shared-mode input brings ten 1 ms packets at once.
 * Underrun: the block fades out, the output primes again and fades in. Too full (after a stall):
 * fade out, cut back to the target, fade in.
 */
#ifndef SA_CORE_H
#define SA_CORE_H

#include <stdint.h>
#include <string.h>

#include "nio_util.h" /* the atomics, the ring, the burst timing, the event queue: native-io's */

/* ---------------------------------------------------------------- resampler */
#define SA_TAPS 64
#define SA_HALF (SA_TAPS / 2)
#define SA_PHASES 256
#define SA_MAXBLOCK 2048     /* output frames per inner step (longer pulls are split) */
#define SA_MAXRATIO 4.0      /* input frames per output frame, at most */
#define SA_HIST (SA_TAPS + (int)(SA_MAXBLOCK * SA_MAXRATIO) + 16)

/* Fills table ((SA_PHASES + 1) * SA_TAPS) with Kaiser-windowed sinc kernels, cutoff relative to
 * the input's Nyquist, each phase normalised to unity gain at DC. */
void sa_sinc_table(float* table, double cutoff, double beta);

/* ---------------------------------------------------------------- passthrough */
typedef struct sa_pass {
    nio_ring ring;
    /* producer side (capture thread) */
    volatile uint32_t stamp_us;   /* when the last input block arrived */
    volatile uint32_t last_block; /* its size in frames */
    volatile uint32_t overruns;
    volatile uint32_t pushes;
    volatile uint32_t in_late;    /* input bursts later than they should be */
    volatile uint32_t st_in_gap;  /* float: the largest input interval of the last half minute, input frames */
    volatile uint32_t st_in_burst;/* float: the largest input burst of the last half minute, frames */
    volatile uint32_t last_in_gap_us; /* the interval before the latest input burst */
    nio_timing tin;
    nio_evq ev_in;

    /* consumer side (playback thread) */
    double fs_in, fs_out, ratio_nom;
    float* table;
    float* x;           /* SA_HIST stereo frames of input history */
    uint32_t have;      /* valid frames in x */
    double pos;         /* read position in x (frames) */
    int running;        /* 0: priming (silence until the ring reaches the target) */
    int started;        /* has run once (the servo state is kept across underruns) */
    float fade;         /* 0..1 */
    float gain_s;       /* smoothed gain */
    double integ, fill_s, target, margin;
    double in_hint;     /* the input device's buffer (frames): the smallest interval to plan for */
    double out_hint;    /* the output device's buffer (output frames): the smallest burst to plan for */
    double out_slack_us;/* how late an output burst may be before the device runs dry (0: one interval) */
    uint32_t out_period;
    double target_used; /* the target with hysteresis */
    uint32_t calm_since_us, calm_t0; /* tightening: no underrun since; the window's start */
    double min_slack;   /* the smallest margin before a pull in this window (input frames) */
    uint32_t clamp_us;  /* when the servo last reported hitting its limit */
    uint32_t stream_us; /* when it last started playing */
    int clamped;
    nio_timing tout;
    nio_evq ev_out;

    /* statistics, read by the control thread */
    volatile uint32_t underruns, resyncs, streaming, out_late, out_glitches, clamps, retargets;
    volatile uint32_t st_fill;    /* float: smoothed virtual fill, input frames */
    volatile uint32_t st_ring;    /* float: mean delay in the ring and the resampler, input frames */
    volatile uint32_t st_target;  /* float: input frames */
    volatile uint32_t st_ppm;     /* float */
    volatile uint32_t st_peak;    /* float: output peak (decaying) */
    volatile uint32_t st_margin;  /* float: the extra margin after underruns, input frames */
    double ring_s;
    float peak;
    double fixed_ratio; /* tests: > 0 replaces the servo */
    nio_wmax slack_w;    /* the lowest slack of the last half minute (as 1e6 - slack): the margin follows it */
    uint32_t grow_us;   /* when the margin last grew for a low slack */
    float* tap;         /* measurements: when set (by the caller, for one pull), the output before the fades and the
                           gain, stereo, as many frames as the pull (0 while priming) */
} sa_pass;

/* in_hint: the input device's buffer in frames; out_hint: the output device's (output frames);
 * out_slack_us: how late an output burst may come before the device plays silence (exclusive mode:
 * one period; shared: the rest of the buffer). Hints are floors; the target follows what arrives. */
int sa_pass_init(sa_pass* p, double fs_in, double fs_out, uint32_t in_hint);
void sa_pass_set_output(sa_pass* p, uint32_t out_hint, double out_slack_us);
void sa_pass_free(sa_pass* p);
void sa_pass_push(sa_pass* p, const float* in, uint32_t frames, uint32_t now_us);
void sa_pass_pull(sa_pass* p, float* out, uint32_t frames, uint32_t now_us, float gain);

/* Peak of a stereo block per channel, folded into decaying meters (tau about 300 ms). */
void sa_meter(const float* in, uint32_t frames, double fs, float* peak_l, float* peak_r);

/* ---------------------------------------------------------------- WAV writer */
typedef struct sa_wav {
    void* f;              /* FILE* */
    int bits;             /* 16, 24, -32 (float) */
    int channels;
    uint32_t rate;
    uint32_t data_offset; /* where the samples start */
    uint64_t data_bytes;
    uint32_t frames;
    int error;            /* SA_ERR_* once a write failed */
    unsigned char* tmp;   /* conversion buffer */
    uint32_t tmp_frames;
} sa_wav;

/* f: an open FILE* (binary, write). 0 ok. */
int sa_wav_begin(sa_wav* w, void* f, uint32_t rate, int channels, int bits);
/* Interleaved float frames, converted to the file's format. 0 ok, else an SA_ERR_*. */
int sa_wav_write(sa_wav* w, const float* src, uint32_t frames);
/* Writes the RIFF and data sizes for what is in the file now (the file stays open, at its end). */
int sa_wav_update_header(sa_wav* w);
/* Updates the header, closes the file. 0 ok. */
int sa_wav_end(sa_wav* w);
/* The largest data size a RIFF file holds (with some room). */
#define SA_WAV_MAX_DATA 0xFFF00000ull

#endif
