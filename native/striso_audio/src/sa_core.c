/* The audio math of striso_audio: see sa_core.h. */
#include "sa_core.h"
#include "striso_audio.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>

#ifndef M_PI
#define M_PI 3.14159265358979323846
#endif

/* ---------------------------------------------------------------- resampler kernels */

static double bessel_i0(double x) {
    double sum = 1, term = 1, q = x * x / 4;
    for (int k = 1; k < 60; k++) {
        term *= q / ((double)k * k);
        sum += term;
        if (term < sum * 1e-17) break;
    }
    return sum;
}

void sa_sinc_table(float* table, double cutoff, double beta) {
    double i0b = bessel_i0(beta);
    double h[SA_TAPS];
    for (int ph = 0; ph <= SA_PHASES; ph++) {
        double frac = (double)ph / SA_PHASES, sum = 0;
        for (int k = 0; k < SA_TAPS; k++) {
            /* distance from the output position to input sample k of the window */
            double u = frac + (SA_HALF - 1) - k;
            double z = cutoff * u;
            double s = fabs(z) < 1e-12 ? 1.0 : sin(M_PI * z) / (M_PI * z);
            double q = u / SA_HALF;
            double win = q * q >= 1 ? 0.0 : bessel_i0(beta * sqrt(1 - q * q)) / i0b;
            h[k] = cutoff * s * win;
            sum += h[k];
        }
        for (int k = 0; k < SA_TAPS; k++) table[ph * SA_TAPS + k] = (float)(h[k] / sum);
    }
}

/* ---------------------------------------------------------------- passthrough */

#define SA_KP 0.5            /* ratio correction per second of fill error */
#define SA_KI 0.08           /* per second^2 */
#define SA_MAXCORR 0.004     /* +-4000 ppm at most (7 cents; real clocks differ by < 200 ppm) */
#define SA_FILL_TAU 0.2      /* s, smoothing of the virtual fill */
#define SA_FADE_IN_S 0.005
#define SA_FADE_OUT_S 0.002
#define SA_HYST_S 0.00025    /* the target only moves down by more than this */
#define SA_CALM_US 15000000u /* the margin shrinks after this long without an underrun */
#define SA_SHRINK_US 10000000u /* how often the margin may shrink to what the observed slack allows */
#define SA_SLACK_BIG 1e6     /* the slack's windowed minimum is kept as a maximum of BIG - slack */
#define SA_KEEP_S 0.0005     /* the slack the margin keeps in hand over the lowest one observed */
#define SA_GROW_US 1000000u    /* at most once a second, the margin grows when the slack ran low */
#define SA_START_MARGIN_S 0.001 /* the margin to start with (the servo finds the drift meanwhile) */
#define SA_LATE_CAP_S 0.05   /* the input's lateness the target plans for, at most (a stall longer than
                                that is a stall, not a pattern: it primes again) */
#define SA_RING_S 0.5        /* the ring: room for the largest target and the cut-back's headroom */
#define SA_SEQ_TRIES 1000    /* looks at the published input view before the last one is taken */

/* ---------------------------------------------------------------- output stage */

void sa_out_init(sa_out* o, double fs) {
    o->gain_s = -1;
    o->k = (float)(1 - exp(-1 / (0.01 * fs)));
}

float sa_out_block(sa_out* o, float* out, uint32_t n, float gain) {
    float peak = 0;
    for (uint32_t i = 0; i < n; i++) {
        const float g = sa_out_gain(o, gain);
        const float l = sa_safe(out[2 * i] * g), r = sa_safe(out[2 * i + 1] * g);
        out[2 * i] = l;
        out[2 * i + 1] = r;
        const float m = fabsf(l) > fabsf(r) ? fabsf(l) : fabsf(r);
        if (m > peak) peak = m;
    }
    return peak;
}

static void rs_reset(sa_pass* p) {
    memset(p->x, 0, (size_t)SA_HALF * 2 * sizeof(float));
    p->have = SA_HALF;
    p->pos = SA_HALF - 1;
}

int sa_pass_init(sa_pass* p, double fs_in, double fs_out, uint32_t in_hint) {
    memset(p, 0, sizeof(*p));
    if (fs_in <= 0 || fs_out <= 0) return -1;
    /* the resampler's history holds SA_MAXRATIO input frames per output frame, the servo's
       correction included: a pair of rates beyond it can't play at its pitch */
    if (fs_in / fs_out > SA_MAXRATIO / 1.01) return -1;
    const double ring = SA_RING_S * fs_in;
    if (ioq_ring_init(&p->ring, ring > 16384 ? (uint32_t)ring : 16384) != 0) return -1;
    p->fs_in = fs_in;
    p->fs_out = fs_out;
    p->ratio_nom = fs_in / fs_out;
    p->table = (float*)malloc(sizeof(float) * (SA_PHASES + 1) * SA_TAPS);
    p->x = (float*)calloc((size_t)SA_HIST * 2, sizeof(float));
    if (!p->table || !p->x) {
        sa_pass_free(p);
        return -1;
    }
    /* below the output's Nyquist when going down in rate */
    sa_sinc_table(p->table, 0.94 * (p->ratio_nom > 1 ? 1 / p->ratio_nom : 1.0), 7.0);
    rs_reset(p);
    p->in_hint = in_hint > 0 ? in_hint : 128;
    p->tout.preroll = 1;
    sa_out_init(&p->out, fs_out); /* (the first pull takes the gain as it is) */
    /* start with room for the servo to find the clocks' drift; stable playing gives it back */
    p->margin = SA_START_MARGIN_S * fs_in;
    return 0;
}

void sa_pass_set_output(sa_pass* p, uint32_t out_hint, double out_slack_us) {
    p->out_hint = out_hint;
    p->out_slack_us = out_slack_us;
}

void sa_pass_free(sa_pass* p) {
    ioq_ring_free(&p->ring);
    free(p->table);
    free(p->x);
    p->table = NULL;
    p->x = NULL;
}

void sa_pass_push(sa_pass* p, const float* in, uint32_t frames, uint32_t now_us) {
    uint32_t gap = ioq_timing_cb(&p->tin, frames, now_us);
    if (gap) {
        ioq_st(&p->last_in_gap_us, gap);
        double nom = p->tin.nominal_us;
        if (nom > 0 && p->tin.bursts > 4 && gap > 1.5 * nom + 500) {
            ioq_inc(&p->in_late);
            ioq_evq_push(&p->ev_in, SA_EV_IN_LATE, now_us, (int32_t)gap, (int32_t)nom, (int32_t)ioq_ring_fill(&p->ring));
        }
    }
    /* what the output side plans for: the longest wait for the input, its biggest burst */
    double wait = ioq_wmax_get(&p->tin.gap_w) * 1e-6 * p->fs_in;
    double burst = ioq_wmax_get(&p->tin.burst_w);
    if (p->tin.frames > burst) burst = p->tin.frames;
    ioq_stf(&p->st_in_gap, (float)wait);
    ioq_stf(&p->st_in_burst, (float)burst);

    ioq_inc(&p->seq); /* odd: the view is being written */
    uint32_t n = ioq_ring_write(&p->ring, in, frames);
    ioq_st(&p->stamp_us, now_us);
    uint32_t nom[2];
    memcpy(nom, &p->tin.nominal_us, sizeof nom);
    ioq_st(&p->pub_nominal[0], nom[0]);
    ioq_st(&p->pub_nominal[1], nom[1]);
    ioq_st(&p->pub_bursts, p->tin.bursts);
    ioq_inc(&p->seq); /* even: whole */
    if (n < frames) {
        ioq_inc(&p->overruns);
        /* (while priming nothing reads the ring: one event a second, not one a block) */
        if (ioq_ld(&p->overruns) == 1 || (uint32_t)(now_us - p->overrun_ev_us) >= 1000000u) {
            p->overrun_ev_us = now_us;
            ioq_evq_push(&p->ev_in, SA_EV_IN_OVERRUN, now_us, (int32_t)(frames - n), (int32_t)ioq_ring_fill(&p->ring), 0);
        }
    }
    ioq_inc(&p->pushes);
}

/* One pull's look at the input side: what the last push published, as one (the ring's fill with
   its block's time), and what the input showed. */
typedef struct {
    uint32_t stamp_us; /* when its last block came */
    uint32_t fill;     /* frames in the ring */
    double nominal_us; /* its typical interval (0: not known yet) */
    uint32_t bursts;   /* its bursts so far */
    double wait;       /* its longest wait of the last half minute (input frames; at least its buffer) */
    double burst;      /* its biggest burst of the last half minute (at least its buffer) */
    double el;         /* frames it has produced since its last block (at most one longest wait) */
} input_view;

static input_view look_at_input(sa_pass* p, uint32_t now_us) {
    input_view in;
    /* a push writes it in a few stores; a capture thread stopped in the middle of one (preempted,
       stuck) must not stop the output: after SA_SEQ_TRIES the last look is taken (its fill and its
       time at most one block apart) */
    for (int tries = 0;; tries++) {
        const uint32_t s = ioq_ld(&p->seq);
        in.stamp_us = ioq_ld(&p->stamp_us);
        in.fill = ioq_ring_fill(&p->ring);
        uint32_t nom[2] = {ioq_ld(&p->pub_nominal[0]), ioq_ld(&p->pub_nominal[1])};
        memcpy(&in.nominal_us, nom, sizeof nom);
        in.bursts = ioq_ld(&p->pub_bursts);
        ioq_fence(); /* every load above before the second look at seq */
        if (((s & 1) == 0 && ioq_ld(&p->seq) == s) || tries >= SA_SEQ_TRIES) break;
    }
    const uint32_t s1 = in.stamp_us;
    in.wait = ioq_ldf(&p->st_in_gap);
    in.burst = ioq_ldf(&p->st_in_burst);
    if (in.wait < p->in_hint) in.wait = p->in_hint;
    if (in.burst < 1) in.burst = p->in_hint;
    in.el = 0;
    if (ioq_ld(&p->pushes) > 0) {
        in.el = (double)(int32_t)(now_us - s1) * 1e-6 * p->fs_in;
        if (in.el < 0) in.el = 0;
        if (in.el > in.wait) in.el = in.wait;
    }
    return in;
}

/* the input the resampler holds beyond its read point */
static double backlog(const sa_pass* p) { return (double)p->have - p->pos; }

/* The input's wait the target plans for: its typical wait + its worst lateness of the last half
   minute, at most SA_LATE_CAP_S (a longer stall primes again). */
static double planned_wait(const sa_pass* p, const input_view* in) {
    const double fs_in = p->fs_in;
    double in_typ = in->nominal_us > 0 ? in->nominal_us * 1e-6 * fs_in : p->in_hint;
    if (in_typ < p->in_hint) in_typ = p->in_hint;
    double in_late = in->wait - in_typ;
    if (in_late < 0) in_late = 0;
    if (in_late > SA_LATE_CAP_S * fs_in) in_late = SA_LATE_CAP_S * fs_in;
    return in_typ + in_late;
}

/* The target: what the ring must hold so the output never finds it empty. The input's typical wait
   + its worst lateness of the last half minute + the output's typical take + the resampler's
   look-ahead + the margin, with hysteresis (up at once, down only by more than SA_HYST_S). The
   margin follows the ring's observed lowest slack (follow_slack): the joint lateness of both sides,
   as it really happened, so a late input and a big output take only count when they coincided, and
   a late output wake-up (which leaves the ring fuller, not emptier) does not count at all. */
static double target_of(sa_pass* p, const input_view* in, double out_burst, uint32_t now_us) {
    const double fs_in = p->fs_in;
    double computed = planned_wait(p, in) + out_burst * p->ratio_nom + SA_HALF + 2 + p->margin;
    const double hyst = SA_HYST_S * fs_in;
    if (computed > p->target_used || computed < p->target_used - hyst) p->target_used = computed;
    double target = p->target_used;
    /* the target reported (and its events): only moves of half a millisecond */
    if (p->started && fabs(target - p->target) >= 24 * fs_in / 48000) {
        ioq_inc(&p->retargets);
        ioq_evq_push(&p->ev_out, SA_EV_TARGET, now_us, (int32_t)target, (int32_t)p->target, target < p->target ? 1 : 0);
        p->target = target;
    } else if (!p->started) {
        p->target = target;
    }
    return target;
}

/* the virtual fill: the ring, the resampler's backlog and what the input produced since its last block */
static double virtual_fill(const sa_pass* p, const input_view* in) { return in->fill + backlog(p) + in->el; }

/* Priming: once the virtual fill reaches the target (and the input's timing is known: a few bursts,
   so the target plans for its interval), the stream starts at the target. 1 when it plays from
   this block on. */
static int start_stream(sa_pass* p, input_view* in, double target, uint32_t n, uint32_t now_us) {
    double fv = virtual_fill(p, in);
    double need0 = ceil((n - 1) * p->ratio_nom) + SA_HALF + 2;
    int timed = p->fixed_ratio > 0 || in->bursts >= 4;
    if (!(fv >= target && in->fill >= need0 && timed)) return 0;
    /* what came in while waiting would only wind up the servo (silence so far: nothing is heard of
       the cut) */
    double extra = fv - target;
    if (extra > in->fill - need0) extra = in->fill - need0;
    if (extra >= 1) {
        ioq_ring_skip(&p->ring, (uint32_t)extra);
        in->fill = ioq_ring_fill(&p->ring);
    }
    rs_reset(p);
    p->stream_us = now_us;
    p->running = 1;
    p->fade = 0;
    if (!p->started) {
        p->fill_s = virtual_fill(p, in);
        p->integ = 0;
        p->ring_s = in->fill + SA_HALF;
    }
    p->calm_t0 = now_us;
    p->started = 1;
    p->target = target;
    ioq_evq_push(&p->ev_out, SA_EV_STREAM, now_us, (int32_t)target, (int32_t)p->margin, 0);
    return 1;
}

static void play_silence(sa_pass* p, float* out, uint32_t n, double dt, double target) {
    memset(out, 0, (size_t)n * 2 * sizeof(float));
    if (p->tap) memset(p->tap, 0, (size_t)n * 2 * sizeof(float));
    p->peak *= (float)exp(-dt / 0.3);
    ioq_stf(&p->st_peak, p->peak);
    ioq_st(&p->streaming, 0);
    ioq_stf(&p->st_target, (float)target);
    ioq_stf(&p->st_margin, (float)p->margin);
}

/* The drift servo: a PI on the smoothed virtual fill's distance from the target (a: the smoothing
   of this block). Returns the rate correction (relative), within +-SA_MAXCORR. */
static double servo_step(sa_pass* p, double fv, double target, double a, double dt, uint32_t now_us) {
    p->fill_s += a * (fv - p->fill_s);
    double e = (p->fill_s - target) / p->fs_in; /* seconds */
    p->integ += e * dt;
    const double ilim = SA_MAXCORR / SA_KI;
    if (p->integ > ilim) p->integ = ilim;
    if (p->integ < -ilim) p->integ = -ilim;
    double corr = SA_KP * e + SA_KI * p->integ;
    int at_limit = 0;
    if (corr > SA_MAXCORR) {
        corr = SA_MAXCORR;
        at_limit = 1;
    }
    if (corr < -SA_MAXCORR) {
        corr = -SA_MAXCORR;
        at_limit = 1;
    }
    /* (right after priming the fill overshoots by up to an input burst: not worth a word) */
    if (at_limit && p->fixed_ratio <= 0 && (uint32_t)(now_us - p->stream_us) > 1000000u) {
        if (!p->clamped || (uint32_t)(now_us - p->clamp_us) > 1000000u) {
            ioq_inc(&p->clamps);
            ioq_evq_push(&p->ev_out, SA_EV_SERVO_LIMIT, now_us, (int32_t)(corr * 1e6), (int32_t)(fv - target), 0);
            p->clamp_us = now_us;
        }
        p->clamped = 1;
    } else {
        p->clamped = 0;
    }
    return corr;
}

/* How a block reads its input: from p->pos at rate r, changing by dr per output frame, silent from
   stop_at on. */
typedef struct {
    double r, dr;
    uint32_t stop_at;
    uint32_t deficit; /* frames the ring was short of (0: it had them all) */
} block_take;

/* Brings the history up to need_have frames from the ring. When the ring runs dry (a replug, a
   stalled input), what is left is stretched over the block while it fades out, so the sound ends
   smoothly instead of at a hard edge. */
static block_take bring_in(sa_pass* p, uint32_t need_have, uint32_t n, double r) {
    block_take t = {r, 0, n, 0};
    uint32_t need = need_have > p->have ? need_have - p->have : 0;
    if (need == 0) return t;
    uint32_t got = ioq_ring_read(&p->ring, p->x + (size_t)p->have * 2, need);
    p->have += got;
    if (got == need) return t;
    t.deficit = need - got;
    /* the rate ramps down linearly from r so the reads end at the last real input:
       (r + r_end) / 2 * (n - 1) = what is left; no kink when at least half is there */
    double left = (double)p->have - SA_HALF - 1 - p->pos;
    if (left < 0) left = 0;
    double r1 = n > 1 ? 2 * left / (n - 1) - r : 0;
    if (r1 >= 0) {
        t.dr = n > 1 ? (r1 - r) / (n - 1) : 0;
    } else {
        /* less than half a block left: slow down from the rate it had (no pitch jump) to a stop
           where the input ends, and be silent from there */
        double m = r > 0 ? 2 * left / r : 0;
        t.dr = m > 1 ? -r / m : -r;
        t.stop_at = (uint32_t)ceil(m);
        if (t.stop_at < 1) t.stop_at = 1;
    }
    return t;
}

/* How a block ends: playing on, running dry (the whole block fades out to silence at its stop, and
   the output primes again), or cut back after a stall (its last frames fade out, the ring is cut to
   the target, the next block fades in). */
typedef enum { BLOCK_PLAYS, BLOCK_RUNS_DRY, BLOCK_CUT } block_end;

/* drops the history behind the resampler's window, at read position pos */
static void drop_behind(sa_pass* p, double pos) {
    int drop = (int)floor(pos) - (SA_HALF - 1);
    if (drop > (int)p->have) drop = (int)p->have;
    if (drop > 0) {
        memmove(p->x, p->x + (size_t)drop * 2, (size_t)(p->have - drop) * 2 * sizeof(float));
        p->have -= drop;
        pos -= drop;
    }
    p->pos = pos;
}

/* The resampler at read position pos: the windowed sinc of the two nearest phases, interpolated. */
static void resample_at(const sa_pass* p, double pos, float* yl, float* yr) {
    int ip = (int)pos;
    double frac = pos - ip;
    double fp = frac * SA_PHASES;
    int ph = (int)fp;
    if (ph >= SA_PHASES) ph = SA_PHASES - 1;
    float b = (float)(fp - ph), a0 = 1 - b;
    const float* h0 = p->table + ph * SA_TAPS;
    const float* h1 = h0 + SA_TAPS;
    const float* xs = p->x + (size_t)(ip - (SA_HALF - 1)) * 2;
    float l = 0, r = 0;
    for (int k = 0; k < SA_TAPS; k++) {
        float h = a0 * h0[k] + b * h1[k];
        l += h * xs[2 * k];
        r += h * xs[2 * k + 1];
    }
    *yl = l;
    *yr = r;
}

/* A block's fades: in after a start (by step_in a frame, up to 1); out, when it does not play on,
   from frame `from` to silence at frame `end` (running dry: the whole block; cut: its last
   SA_FADE_OUT_S). */
typedef struct {
    int out;
    uint32_t from, end;
    float step_in;
} fade_plan;

static fade_plan plan_fades(const sa_pass* p, uint32_t n, const block_take* t, block_end end) {
    const double fs_out = p->fs_out;
    uint32_t fade_in = (uint32_t)(SA_FADE_IN_S * fs_out), fade_out = (uint32_t)(SA_FADE_OUT_S * fs_out);
    if (fade_in < 1) fade_in = 1;
    if (fade_out < 1) fade_out = 1;
    fade_plan f;
    f.out = end != BLOCK_PLAYS;
    f.end = t->stop_at < n ? t->stop_at : n;
    f.from = end == BLOCK_RUNS_DRY ? 0 : (f.end > fade_out ? f.end - fade_out : 0);
    f.step_in = 1.0f / fade_in;
    return f;
}

/* the fade at frame i, from the one before */
static float next_fade(float fade, const fade_plan* f, uint32_t i) {
    if (f->out && i >= f->from) {
        uint32_t left = f->end > i ? f->end - i : 0; /* frames until silence, this one included */
        return left <= 1 ? 0.0f : fade - fade / (float)left;
    }
    if (fade < 1) {
        fade += f->step_in;
        if (fade > 1) fade = 1;
    }
    return fade;
}

/* The resampler, the fades and the gain: n frames into out (and the tap, before the fades and the
   gain), read as t says. Returns the block's peak. */
static float render(sa_pass* p, float* out, uint32_t n, const block_take* t, block_end end, float gain) {
    const fade_plan fades = plan_fades(p, n, t, end);
    float peak = 0;
    double pos = p->pos, r = t->r, dr = t->dr;
    for (uint32_t i = 0; i < n; i++) {
        float yl, yr;
        resample_at(p, pos, &yl, &yr);
        p->fade = next_fade(p->fade, &fades, i);
        if (p->tap) {
            p->tap[2 * i] = yl;
            p->tap[2 * i + 1] = yr;
        }
        float g = p->fade * sa_out_gain(&p->out, gain);
        float ol = sa_safe(yl * g), orr = sa_safe(yr * g);
        out[2 * i] = ol;
        out[2 * i + 1] = orr;
        float m = fabsf(ol) > fabsf(orr) ? fabsf(ol) : fabsf(orr);
        if (m > peak) peak = m;
        pos += r;
        r += dr;
        if (r < 0) r = 0, dr = 0;
    }
    drop_behind(p, pos);
    return peak;
}

/* more margin, 50 ms at most */
static void grow_margin(sa_pass* p, double grow) {
    double cap = 0.05 * p->fs_in;
    p->margin = p->margin + grow > cap ? cap : p->margin + grow;
}

/* The ring ran dry: the output primes again, with more margin (what was missing and then some, at
   most 3 ms for one dropout: a stall is not a pattern; follow_slack keeps what keeps happening). */
static void ran_dry(sa_pass* p, uint32_t deficit, const input_view* in, uint32_t now_us) {
    const double fs_in = p->fs_in;
    p->running = 0;
    p->fade = 0;
    double grow = 1.5 * deficit + 16;
    if (grow < 0.25e-3 * fs_in) grow = 0.25e-3 * fs_in;
    if (grow > 3e-3 * fs_in) grow = 3e-3 * fs_in;
    grow_margin(p, grow);
    ioq_inc(&p->underruns);
    /* the cause: the input is late right now (its last block is older than its interval allows), or not */
    uint32_t since = now_us - in->stamp_us, nom = (uint32_t)in->nominal_us;
    int input_late = nom > 0 && since > 1.5 * nom + 500;
    ioq_evq_push(&p->ev_out, SA_EV_RING_EMPTY, now_us, (int32_t)deficit, (int32_t)since, input_late);
    p->calm_t0 = now_us;
}

/* Too full after a stall: the ring is cut back to the target less the input's wait it plans for
   (what the output needs until the input's next block). */
static void cut_back(sa_pass* p, double target, double wait, uint32_t now_us) {
    uint32_t f = ioq_ring_fill(&p->ring);
    double keep = target - wait;
    if (keep < 0) keep = 0;
    if (f > keep) ioq_ring_skip(&p->ring, f - (uint32_t)keep);
    rs_reset(p);
    p->fade = 0;
    p->fill_s = target;
    ioq_inc(&p->resyncs);
    ioq_evq_push(&p->ev_out, SA_EV_RESYNC, now_us, (int32_t)(f > keep ? f - (uint32_t)keep : 0), (int32_t)f, 0);
}

/* The margin follows the ring's slack while it plays. The slack came close to nothing (the input
   late while the output took): more margin at once, as much as was missing, before it becomes a
   dropout (once a second at most: the servo needs a moment to raise the fill). Calm for
   SA_SHRINK_US: give back a quarter of what the lowest slack of the last half minute left over the
   slack to keep (at most 8 frames: slowly, the servo drains it at < 20 ppm). */
static void follow_slack(sa_pass* p, double slack, uint32_t now_us) {
    const double fs_in = p->fs_in, keep = SA_KEEP_S * fs_in;
    if (slack < keep && (uint32_t)(now_us - p->grow_us) >= SA_GROW_US && (uint32_t)(now_us - p->stream_us) > SA_GROW_US) {
        grow_margin(p, keep - slack);
        p->grow_us = now_us;
        p->calm_t0 = now_us;
    } else if ((uint32_t)(now_us - p->calm_t0) >= SA_SHRINK_US) {
        float w = ioq_wmax_get(&p->slack_w);
        double lo = SA_SLACK_BIG - w;
        if (w > 0 && (uint32_t)(now_us - p->stream_us) > 30000000u && p->margin > 0 && lo > keep + 8) {
            double dec = 0.25 * (lo - keep);
            if (dec > 8 * fs_in / 48000) dec = 8 * fs_in / 48000;
            if (dec > p->margin) dec = p->margin;
            p->margin -= dec;
        }
        p->calm_t0 = now_us;
    }
}

static void publish(sa_pass* p, float peak, double dt, double target, double corr) {
    float decay = (float)exp(-dt / 0.3);
    p->peak = peak > p->peak * decay ? peak : p->peak * decay;
    ioq_stf(&p->st_peak, p->peak);
    ioq_stf(&p->st_fill, (float)p->fill_s);
    ioq_stf(&p->st_ring, (float)(p->ring_s > 0 ? p->ring_s : 0));
    ioq_stf(&p->st_target, (float)target);
    ioq_stf(&p->st_margin, (float)p->margin);
    ioq_stf(&p->st_ppm, (float)(corr * 1e6));
    ioq_st(&p->streaming, p->running ? 1u : 0u);
}

/* One block of at most SA_MAXBLOCK output frames. out_burst: the output's typical take. */
static void pull_block(sa_pass* p, float* out, uint32_t n, uint32_t now_us, float gain, double out_burst) {
    const double dt = n / p->fs_out;
    input_view in = look_at_input(p, now_us);
    double target = target_of(p, &in, out_burst, now_us);
    if (!p->running && !start_stream(p, &in, target, n, now_us)) {
        play_silence(p, out, n, dt, target);
        return;
    }
    const double fv = virtual_fill(p, &in);
    const double a = 1 - exp(-dt / SA_FILL_TAU); /* this block's smoothing of the fill and the ring's delay */
    double corr = servo_step(p, fv, target, a, dt, now_us);
    double r = p->fixed_ratio > 0 ? p->fixed_ratio : p->ratio_nom * (1 + corr);
    /* after a stall the ring may hold far too much: cut back (faded) */
    double too_full = target + (4.0 * in.burst > 2048 + n ? 4.0 * in.burst : 2048.0 + n);

    uint32_t need_have = (uint32_t)floor(p->pos + (n - 1) * r) + SA_HALF + 1;
    /* how much was to spare: the ring's real slack at this pull (the margin follows it) */
    double slack = in.fill + (double)p->have - need_have;
    ioq_wmax_put(&p->slack_w, (float)(SA_SLACK_BIG - slack), now_us); /* a windowed minimum */
    /* the ring's real delay, for the latency: what waits beyond the read point, mid-take */
    p->ring_s += a * ((in.fill + backlog(p) - 0.5 * n * r) - p->ring_s);

    block_take take = bring_in(p, need_have, n, r);
    block_end end = take.deficit > 0 ? BLOCK_RUNS_DRY : fv > too_full ? BLOCK_CUT : BLOCK_PLAYS;
    float peak = render(p, out, n, &take, end, gain);
    switch (end) {
    case BLOCK_RUNS_DRY: ran_dry(p, take.deficit, &in, now_us); break;
    case BLOCK_CUT: cut_back(p, target, planned_wait(p, &in), now_us); break;
    case BLOCK_PLAYS: follow_slack(p, slack, now_us); break;
    }
    publish(p, peak, dt, target, corr);
}

/* An output burst came late; later than the device can bridge, it played silence (exclusive mode:
   more than one period late; shared: more than the rest of its buffer). */
static void note_output_gap(sa_pass* p, uint32_t gap, uint32_t now_us) {
    double nom = p->tout.nominal_us;
    if (!(nom > 0 && p->tout.bursts > 4 && gap > 1.5 * nom + 500)) return;
    double slack = p->out_slack_us > 0 ? p->out_slack_us : nom;
    int glitch = p->running && gap > nom + slack + 250;
    ioq_inc(&p->out_late);
    if (glitch) ioq_inc(&p->out_glitches);
    ioq_evq_push(&p->ev_out, SA_EV_OUT_LATE, now_us, (int32_t)gap, (int32_t)nom, glitch);
}

/* The output's typical take: its bursts (smoothed), at least its device buffer and this pull (a
   late wake-up's double take shows in the slack, if it matters). Until it has played a moment (and
   while priming), its biggest burst so far: a device's first bursts are often larger than its
   usual ones. */
static double output_take(sa_pass* p, uint32_t frames, uint32_t now_us) {
    double ob = p->tout.burst_s;
    if (!p->running || (uint32_t)(now_us - p->stream_us) < 2000000u) {
        double mx = ioq_wmax_get(&p->tout.burst_w);
        if (!p->tout.preroll && p->tout.frames > mx) mx = p->tout.frames; /* (not the pre-roll under way) */
        if (mx > ob) ob = mx;
    }
    if (p->out_hint > ob) ob = p->out_hint;
    if (frames > ob) ob = frames;
    return ob;
}

void sa_pass_pull(sa_pass* p, float* out, uint32_t frames, uint32_t now_us, float gain) {
    uint32_t gap = ioq_timing_cb(&p->tout, frames, now_us);
    if (gap) note_output_gap(p, gap, now_us);
    const double ob = output_take(p, frames, now_us);
    while (frames > 0) {
        uint32_t n = frames > SA_MAXBLOCK ? SA_MAXBLOCK : frames;
        pull_block(p, out, n, now_us, gain, ob);
        out += (size_t)n * 2;
        if (p->tap) p->tap += (size_t)n * 2;
        frames -= n;
        now_us += (uint32_t)(n * 1e6 / p->fs_out);
    }
}

void sa_meter(const float* in, uint32_t frames, double fs, float* peak_l, float* peak_r) {
    float l = 0, r = 0;
    for (uint32_t i = 0; i < frames; i++) {
        float a = fabsf(in[2 * i]), b = fabsf(in[2 * i + 1]);
        if (a > l) l = a;
        if (b > r) r = b;
    }
    float decay = (float)exp(-(double)frames / (0.3 * fs));
    *peak_l = l > *peak_l * decay ? l : *peak_l * decay;
    *peak_r = r > *peak_r * decay ? r : *peak_r * decay;
}

/* ---------------------------------------------------------------- WAV writer */

static void put16(unsigned char* b, uint32_t v) {
    b[0] = (unsigned char)v;
    b[1] = (unsigned char)(v >> 8);
}
static void put32(unsigned char* b, uint32_t v) {
    b[0] = (unsigned char)v;
    b[1] = (unsigned char)(v >> 8);
    b[2] = (unsigned char)(v >> 16);
    b[3] = (unsigned char)(v >> 24);
}

static int wav_header(sa_wav* w, unsigned char* h) {
    int bytes = w->bits == 16 ? 2 : (w->bits == 24 ? 3 : 4);
    uint32_t block = (uint32_t)(bytes * w->channels);
    int fl = w->bits < 0;
    uint64_t pad = w->data_bytes & 1;
    uint32_t off = 0;
    memcpy(h, "RIFF", 4);
    put32(h + 4, (uint32_t)((fl ? 50 : 36) + w->data_bytes + pad));
    memcpy(h + 8, "WAVE", 4);
    memcpy(h + 12, "fmt ", 4);
    put32(h + 16, fl ? 18 : 16);
    put16(h + 20, fl ? 3 : 1); /* WAVE_FORMAT_IEEE_FLOAT : WAVE_FORMAT_PCM */
    put16(h + 22, (uint32_t)w->channels);
    put32(h + 24, w->rate);
    put32(h + 28, w->rate * block);
    put16(h + 32, block);
    put16(h + 34, (uint32_t)(bytes * 8));
    off = 36;
    if (fl) {
        put16(h + 36, 0); /* cbSize */
        memcpy(h + 38, "fact", 4);
        put32(h + 42, 4);
        put32(h + 46, w->frames);
        off = 50;
    }
    memcpy(h + off, "data", 4);
    put32(h + off + 4, (uint32_t)w->data_bytes);
    return (int)(off + 8);
}

int sa_wav_begin(sa_wav* w, void* f, uint32_t rate, int channels, int bits) {
    memset(w, 0, sizeof(*w));
    if (!f || (bits != 16 && bits != 24 && bits != -32) || channels < 1 || channels > 8) return SA_ERR_BAD_ARG;
    w->f = f;
    w->bits = bits;
    w->channels = channels;
    w->rate = rate;
    unsigned char h[64];
    int len = wav_header(w, h);
    w->data_offset = (uint32_t)len;
    w->tmp_frames = 4096;
    w->tmp = (unsigned char*)malloc((size_t)w->tmp_frames * channels * 4);
    if (!w->tmp) return SA_ERR_FILE;
    setvbuf((FILE*)f, NULL, _IOFBF, 1 << 16);
    if (fwrite(h, 1, (size_t)len, (FILE*)f) != (size_t)len) {
        w->error = SA_ERR_FILE;
        return SA_ERR_FILE;
    }
    return SA_OK;
}

static int32_t to_int(float x, double scale, int32_t lo, int32_t hi) {
    double v = floor((double)x * scale + 0.5);
    if (v < lo) return lo;
    if (v > hi) return hi;
    return (int32_t)v;
}

int sa_wav_write(sa_wav* w, const float* src, uint32_t frames) {
    if (w->error) return w->error;
    int bytes = w->bits == 16 ? 2 : (w->bits == 24 ? 3 : 4);
    while (frames > 0) {
        uint32_t n = frames > w->tmp_frames ? w->tmp_frames : frames;
        size_t samples = (size_t)n * w->channels;
        size_t len = samples * bytes;
        if (w->data_bytes + len > SA_WAV_MAX_DATA) {
            w->error = SA_ERR_FILE_FULL;
            return w->error;
        }
        unsigned char* o = w->tmp;
        for (size_t i = 0; i < samples; i++) {
            float x = src[i];
            if (w->bits == 16) {
                int32_t v = to_int(x, 32768.0, -32768, 32767);
                o[0] = (unsigned char)v;
                o[1] = (unsigned char)(v >> 8);
                o += 2;
            } else if (w->bits == 24) {
                int32_t v = to_int(x, 8388608.0, -8388608, 8388607);
                o[0] = (unsigned char)v;
                o[1] = (unsigned char)(v >> 8);
                o[2] = (unsigned char)(v >> 16);
                o += 3;
            } else {
                uint32_t u;
                memcpy(&u, &x, 4);
                put32(o, u);
                o += 4;
            }
        }
        if (fwrite(w->tmp, 1, len, (FILE*)w->f) != len) {
            w->error = SA_ERR_FILE;
            return w->error;
        }
        w->data_bytes += len;
        w->frames += n;
        src += samples;
        frames -= n;
    }
    return SA_OK;
}

int sa_wav_update_header(sa_wav* w) {
    if (!w->f) return SA_ERR_FILE;
    unsigned char h[64];
    int len = wav_header(w, h);
    FILE* f = (FILE*)w->f;
    if (fflush(f) != 0 || fseek(f, 0, SEEK_SET) != 0 || fwrite(h, 1, (size_t)len, f) != (size_t)len || fseek(f, 0, SEEK_END) != 0 || fflush(f) != 0) {
        if (!w->error) w->error = SA_ERR_FILE;
        return SA_ERR_FILE;
    }
    return SA_OK;
}

int sa_wav_end(sa_wav* w) {
    int rc = SA_OK;
    if (!w->f) return SA_ERR_FILE;
    FILE* f = (FILE*)w->f;
    if (w->data_bytes & 1) {
        unsigned char z = 0;
        if (fwrite(&z, 1, 1, f) != 1) rc = SA_ERR_FILE;
    }
    if (sa_wav_update_header(w) != SA_OK) rc = SA_ERR_FILE;
    if (fclose(f) != 0) rc = SA_ERR_FILE;
    w->f = NULL;
    free(w->tmp);
    w->tmp = NULL;
    if (rc == SA_OK && w->error && w->error != SA_ERR_FILE_FULL) rc = w->error;
    return rc;
}
