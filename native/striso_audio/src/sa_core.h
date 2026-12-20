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
 * typical take + the resampler's look-ahead + a margin that grows after an underrun (or when the
 * ring's slack ran low) and shrinks again after stable playing (only as far as the lowest slack of
 * the last half minute allows). Measuring bursts, not callbacks, matters: miniaudio splits a device
 * buffer into several callbacks, and a shared-mode input brings ten 1 ms packets at once.
 * Underrun: the block fades out, the output primes again and fades in. Too full (after a stall):
 * fade out, cut back to the target, fade in.
 */
#ifndef SA_CORE_H
#define SA_CORE_H

#include <stdint.h>
#include <string.h>

#include "ioquay_util.h" /* the atomics, the ring, the burst timing, the event queue: ioquay's */

/* ---------------------------------------------------------------- resampler */
#define SA_TAPS 64
#define SA_HALF (SA_TAPS / 2)
#define SA_PHASES 256
#define SA_MAXBLOCK 2048     /* output frames per inner step (longer pulls are split) */
#define SA_MAXRATIO 8.0      /* input frames per output frame, at most (192 kHz in, 24 kHz out); a
                                pair of rates beyond it (with the servo's room) is refused */
#define SA_HIST (SA_TAPS + (int)(SA_MAXBLOCK * SA_MAXRATIO) + 16)

/* Fills table ((SA_PHASES + 1) * SA_TAPS) with Kaiser-windowed sinc kernels, cutoff relative to
 * the input's Nyquist, each phase normalised to unity gain at DC. */
void sa_sinc_table(float* table, double cutoff, double beta);

/* ---------------------------------------------------------------- output stage */

/* The output's last step, the passthrough's and a source's alike: the gain smoothed over about
 * 10 ms (a gain change never steps), every sample made safe for the device (NaN to 0, clamped to
 * +-1). */
typedef struct sa_out {
    float gain_s; /* the smoothed gain (< 0: the next frame starts at the gain as it is) */
    float k;      /* the smoothing per frame */
} sa_out;

void sa_out_init(sa_out* o, double fs);

/* The gain for the next frame: one step of the smoothing towards `gain`. */
static inline float sa_out_gain(sa_out* o, float gain) {
    if (o->gain_s < 0) o->gain_s = gain;
    o->gain_s += o->k * (gain - o->gain_s);
    return o->gain_s;
}

/* A sample the device may play: NaN is 0, the rest within +-1. */
static inline float sa_safe(float x) { return x > 1 ? 1 : (x < -1 ? -1 : (x == x ? x : 0)); }

/* A source's n stereo frames in place: the smoothed gain, made safe. Returns their peak. */
float sa_out_block(sa_out* o, float* out, uint32_t n, float gain);

/* ---------------------------------------------------------------- passthrough */
typedef struct sa_pass {
    ioq_ring ring;
    /* producer side (capture thread) */
    volatile uint32_t overruns;
    volatile uint32_t pushes;
    volatile uint32_t in_late;    /* input bursts later than they should be */
    volatile uint32_t st_in_gap;  /* float: the largest input interval of the last half minute, input frames */
    volatile uint32_t st_in_burst;/* float: the largest input burst of the last half minute, frames */
    volatile uint32_t last_in_gap_us; /* the interval before the latest input burst */
    uint32_t overrun_ev_us; /* when the last overrun event went (one a second at most) */
    ioq_timing tin;
    ioq_evq ev_in;
    /* what sa_pass_push publishes for the output side, as one: a seqlock (odd while a push writes;
       the reader tries again until it read the same even number before and after) */
    volatile uint32_t seq;
    volatile uint32_t stamp_us;       /* when the last input block arrived */
    volatile uint32_t pub_nominal[2]; /* the input's typical interval (tin.nominal_us, a double) */
    volatile uint32_t pub_bursts;     /* its bursts so far (tin.bursts) */

    /* consumer side (playback thread) */
    double fs_in, fs_out, ratio_nom;
    float* table;
    float* x;           /* SA_HIST stereo frames of input history */
    uint32_t have;      /* valid frames in x */
    double pos;         /* read position in x (frames) */
    int running;        /* 0: priming (silence until the ring reaches the target) */
    int started;        /* has run once (the servo state is kept across underruns) */
    float fade;         /* 0..1 */
    sa_out out;         /* the gain, smoothed */
    double integ, fill_s, target, margin;
    double in_hint;     /* the input device's buffer (frames): the smallest interval to plan for */
    double out_hint;    /* the output device's buffer (output frames): the smallest burst to plan for */
    double out_slack_us;/* how late an output burst may be before the device runs dry (0: one interval) */
    double target_used; /* the target with hysteresis */
    uint32_t calm_t0;   /* since when the margin has not moved (it shrinks after SA_SHRINK_US of calm) */
    uint32_t clamp_us;  /* when the servo last reported hitting its limit */
    uint32_t stream_us; /* when it last started playing */
    int clamped;
    ioq_timing tout;
    ioq_evq ev_out;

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
    ioq_wmax slack_w;    /* the lowest slack of the last half minute (as 1e6 - slack): the margin follows it */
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
