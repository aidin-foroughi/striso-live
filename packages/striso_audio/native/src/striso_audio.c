/* striso_audio: the Striso's USB audio input through the computer (see striso_audio.h).
 *
 * The devices are native-io's (third_party/native-io: WASAPI, Core Audio, the null backend; one
 * enumeration with each device's bus and USB IDs; streams with their callbacks on the devices'
 * real-time threads; MMCSS, the 1 ms timer and power throttling on Windows; an exclusive output's
 * system volume). This file is Striso Live's layer on it:
 *   control thread (this file)  applies the wanted state (sa_configure) by opening and closing
 *       native-io streams, finds the Striso (USB VID/PID), notices lost devices, writes the WAV
 *       file, drains the callbacks' event queues and native-io's events into the event log,
 *       publishes the status.
 *   capture callback            meters, pushes into the passthrough ring and the recording ring
 *   playback callback           pulls from the passthrough (resampler + drift servo + gain), or
 *                               plays the source (sa_set_source)
 * The callbacks never lock, allocate, log or touch the disk: they use atomics and lock-free
 * single-producer queues only. The caller's threads (Dart) only take the request lock for a few
 * copies, which the callbacks never take.
 */
#include "striso_audio.h"
#include "nio.h"
#include "sa_core.h"
#include "sa_platform.h"

#include <ctype.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
typedef SRWLOCK sa_mutex;
static void mx_init(sa_mutex* m) { InitializeSRWLock(m); }
static void mx_lock(sa_mutex* m) { AcquireSRWLockExclusive(m); }
static void mx_unlock(sa_mutex* m) { ReleaseSRWLockExclusive(m); }
#else
#include <pthread.h>
typedef pthread_mutex_t sa_mutex;
static void mx_init(sa_mutex* m) { pthread_mutex_init(m, NULL); }
static void mx_lock(sa_mutex* m) { pthread_mutex_lock(m); }
static void mx_unlock(sa_mutex* m) { pthread_mutex_unlock(m); }
#endif

#define SA_STRISO_VID 0xF055
#define SA_STRISO_PID 0x57C0

#define SA_MAXDEV 64
#define SA_NAME 256
#define SA_EVLOG 512

typedef struct {
    char input[SA_NAME], output[SA_NAME];
    int32_t run, period, monitor, exclusive;
} sa_want;

static struct {
    int inited;
    int32_t backend;
    sa_mutex lock; /* requests, device lists, published status, the event log */
    sa_thread thread;
    volatile uint32_t quit;
    volatile uint32_t ready; /* 1: up, 2: failed */
    uint64_t t0_us;          /* sa_init's time: the events' zero */

    /* requests (under lock) */
    sa_want want;
    uint32_t want_gen;
    char rec_path[2048];
    int32_t rec_on;
    uint32_t rec_gen;
    uint32_t enum_req;

    /* control thread only */
    sa_want cur;
    uint32_t cur_gen, cur_rec_gen, enum_done;
    nio_stream *cap, *play;
    int cap_open, play_open;
    int32_t cap_state, cap_error, cap_result, play_state, play_error, play_result;
    int32_t cap_rate, cap_channels, cap_period, cap_exclusive, cap_bits;
    int32_t cap_buffer, cap_dmin, cap_ddef, cap_lat, cap_excl_result;
    int32_t play_rate, play_period, play_periods, play_exclusive;
    int32_t play_buffer, play_dmin, play_ddef, play_lat, play_excl_result, play_transport, play_actual;
    int32_t rt_control, timer_1ms, power_off;
    int32_t rec_bits_choice;
    sa_pass* pass_owned;
    nio_ring rec_ring;
    int rec_open;
    sa_wav wav;
    int32_t rec_state, rec_error, rec_bits;
    uint32_t rec_header_us;
    uint32_t wd_count, wd_us; /* watchdog: capture callbacks seen and when they last moved */
    uint32_t mic_asked;
    int32_t mic;     /* the last answer of nio_mic_status (asking costs a call to the system) */
    uint32_t mic_us; /* when */
    uint32_t nio_seq; /* native-io's events read so far */

    /* shared with the audio callbacks */
    void* volatile pass; /* sa_pass* */
    void* volatile rec;  /* nio_ring* */
    void* volatile src_fn, *volatile src_user; /* sa_set_source */
    volatile uint32_t src_busy;                /* the output callback is inside the source (sa_set_source waits for 0) */
    volatile uint32_t cb_enter, cb_exit;
    volatile uint32_t cap_callbacks, play_callbacks;
    volatile uint32_t gain_bits, lvl_l, lvl_r, rec_dropped;
    volatile uint32_t vol_test_bits; /* sa_test_output_volume, float; < 0 off */
    float peak_l, peak_r;            /* capture callback's meter state */

    /* published (under lock) */
    sa_status st;
    sa_device caps[SA_MAXDEV], plays[SA_MAXDEV];
    int ncap, nplay;
    volatile uint32_t devices_gen;
    sa_event evlog[SA_EVLOG];
    uint32_t ev_seq;
    uint32_t ev_lost;
    uint64_t ev_last_t;
} G;

/* ======================================================================== measurements (API 3)
 *
 * sa_probe: the callbacks record timing marks (one queue per device thread) and copy the input as
 * it arrives, the output before its gain and the output as the device gets it (every gain applied,
 * before the conversion to the device's format) into three taps; the caller reads them (under
 * G.lock, which the callbacks never take). A device's queue and tap are reset only while that
 * device is closed (no callback runs), when it opens: session goes up and frames start at 0. */
#define SA_MARKQ 8192
#define SA_TAP_FRAMES 131072 /* 2.7 s at 48 kHz */
#define SA_SCRATCH 16384

typedef struct {
    sa_mark it[SA_MARKQ];
    volatile uint32_t w, r;
} sa_markq;

static struct {
    int alloc;
    volatile uint32_t on, guard, lost, violations;
    sa_markq qcap, qplay;
    nio_ring tap[3];                /* 0 the input, 1 the output before its gain, 2 the output as the device gets it */
    volatile uint32_t tap_state[3]; /* 0 waiting for its first frame, 1 running, 2 stopped (overflowed) */
    int64_t tap_first[3];           /* the device frame of the tap's first frame (set by the producer) */
    int64_t tap_read[3];            /* consumer */
    int32_t tap_session[3];
    float* scratch;                 /* playback thread: the output before its gain */
    /* capture thread */
    int64_t cap_pkt_frames;
    int32_t cap_session;
    /* playback thread */
    int32_t play_session;
    double play_rate;
    volatile uint32_t cpu_cap, cpu_play, busy_cap, busy_play, clock_ok;
} P;

static void markq_push(sa_markq* q, const sa_mark* m) {
    uint32_t w = nio_ld(&q->w);
    if (w - nio_ld(&q->r) >= SA_MARKQ) {
        nio_inc(&P.lost);
        return;
    }
    q->it[w % SA_MARKQ] = *m;
    nio_st(&q->w, w + 1);
}

/* resets of one side's queue and tap: the control thread, with that device closed */
static void probe_reset(int capture) {
    mx_lock(&G.lock);
    sa_markq* q = capture ? &P.qcap : &P.qplay;
    nio_st(&q->w, 0);
    nio_st(&q->r, 0);
    for (int k = capture ? 0 : 1; k <= (capture ? 0 : 2); k++) {
        if (P.alloc) {
            nio_st(&P.tap[k].w, 0);
            nio_st(&P.tap[k].r, 0);
        }
        nio_st(&P.tap_state[k], 0);
        P.tap_read[k] = 0;
    }
    if (capture) {
        P.cap_pkt_frames = 0;
        P.tap_session[0] = ++P.cap_session;
    } else {
        P.tap_session[1] = P.tap_session[2] = ++P.play_session;
    }
    mx_unlock(&G.lock);
}

/* a producer's tap write: latches its first frame, stops for good when it would overflow */
static void tap_write(int k, const float* x, uint32_t n, int64_t frame) {
    uint32_t s = nio_ld(&P.tap_state[k]);
    if (s == 2 || !P.alloc) return;
    if (s == 0) {
        P.tap_first[k] = frame;
        nio_st(&P.tap_state[k], 1);
    }
    uint32_t w = nio_ring_write(&P.tap[k], x, n);
    if (w < n) {
        nio_addu(&P.lost, n - w);
        nio_st(&P.tap_state[k], 2);
    }
}

/* ======================================================================== small helpers */

static void copy_name(char* dst, const char* src) {
    size_t n = src ? strlen(src) : 0;
    if (n >= SA_NAME) n = SA_NAME - 1;
    if (n) memcpy(dst, src, n);
    dst[n] = 0;
}

static int contains_ci(const char* hay, const char* needle) {
    size_t n = strlen(needle);
    for (; *hay; hay++) {
        size_t i = 0;
        while (i < n && hay[i] && tolower((unsigned char)hay[i]) == tolower((unsigned char)needle[i])) i++;
        if (i == n) return 1;
    }
    return 0;
}

/* waits until a capture callback that may hold an old pointer has returned */
static int quiesce_capture(void) {
    uint32_t e = nio_ld(&G.cb_enter);
    for (int i = 0; i < 500; i++) {
        if ((int32_t)(nio_ld(&G.cb_exit) - e) >= 0) return 1;
        nio_sleep_ms(1);
    }
    return 0;
}

/* ======================================================================== event log */

/* the callbacks' 32-bit microsecond stamps, extended against the 64-bit clock (they are at most
 * seconds old when drained) */
static uint64_t ev_time(uint32_t t32) {
    uint64_t now = (uint64_t)nio_clock_us();
    uint64_t t = now - (uint32_t)((uint32_t)now - t32);
    return t > G.t0_us ? t - G.t0_us : 0;
}

static void log_event(int32_t type, uint64_t t_us, int32_t a, int32_t b, int32_t c) {
    mx_lock(&G.lock);
    /* the queues are drained one after the other: keep the log in time order */
    if (t_us < G.ev_last_t) t_us = G.ev_last_t;
    G.ev_last_t = t_us;
    sa_event* e = &G.evlog[G.ev_seq % SA_EVLOG];
    e->seq = ++G.ev_seq;
    e->type = type;
    e->t_lo = (uint32_t)t_us;
    e->t_hi = (uint32_t)(t_us >> 32);
    e->a = a;
    e->b = b;
    e->c = c;
    e->reserved = 0;
    mx_unlock(&G.lock);
}

static void drain_queue(nio_evq* q) {
    nio_evq_item it;
    while (nio_evq_pop(q, &it)) log_event(it.type, ev_time(it.t_us), it.a, it.b, it.c);
}

/* the devices' real-time setup, from native-io's event log */
static void drain_nio(void) {
    nio_event ev[64];
    const int cap = G.cap ? nio_stream_number(G.cap) : -1, play = G.play ? nio_stream_number(G.play) : -1;
    int n;
    while ((n = nio_events(G.nio_seq, ev, 64)) > 0) {
        for (int i = 0; i < n; i++) {
            G.nio_seq = ev[i].seq;
            if (ev[i].type != NIO_EV_RT || (ev[i].stream != cap && ev[i].stream != play)) continue;
            const uint64_t t = (uint64_t)ev[i].t_us;
            log_event(SA_EV_RT, t > G.t0_us ? t - G.t0_us : 0, ev[i].capture, ev[i].a, 0);
        }
    }
}

static void drain_events(void) {
    drain_nio();
    sa_pass* p = G.pass_owned;
    if (p) {
        drain_queue(&p->ev_in);
        drain_queue(&p->ev_out);
    }
}

/* an event of the control thread, after what the callbacks reported before it */
static void log_now(int32_t type, int32_t a, int32_t b, int32_t c) {
    drain_events();
    log_event(type, (uint64_t)nio_clock_us() - G.t0_us, a, b, c);
}

static uint32_t events_lost(void) {
    uint32_t n = G.ev_lost + nio_events_lost();
    sa_pass* p = G.pass_owned;
    if (p) n += nio_ld(&p->ev_in.lost) + nio_ld(&p->ev_out.lost);
    return n;
}

/* ======================================================================== callbacks */

/* the capture thread: every buffer the input device hands over, before its callbacks */
static void cap_packet(void* user, int32_t n, int32_t flags, int64_t pos, int64_t dev_us) {
    (void)user;
    if (nio_ld(&P.on)) {
        sa_mark m;
        memset(&m, 0, sizeof(m));
        m.kind = SA_MARK_CAP_PACKET;
        m.n = n;
        m.session = P.cap_session;
        m.flags = ((flags & NIO_BLOCK_DISCONTINUITY) ? 1 : 0) | ((flags & NIO_BLOCK_TIME_ERROR) ? 2 : 0);
        m.frame = P.cap_pkt_frames;
        m.t_us = nio_clock_us();
        m.dev_pos = pos;
        m.dev_us = dev_us;
        markq_push(&P.qcap, &m);
    }
    P.cap_pkt_frames += n;
}

/* end of a callback while probing: its mark, the thread's CPU time */
static void probe_cb_mark(sa_markq* q, int kind, int32_t session, int64_t frame, uint32_t n, uint64_t t0, int64_t dev_pos, int64_t dev_us,
                          volatile uint32_t* busy_sum, volatile uint32_t* cpu) {
    uint64_t t1 = (uint64_t)nio_clock_us();
    sa_mark m;
    memset(&m, 0, sizeof(m));
    m.kind = kind;
    m.n = (int32_t)n;
    m.session = session;
    m.frame = frame;
    m.t_us = (int64_t)t0;
    m.dev_pos = dev_pos;
    m.dev_us = dev_us;
    m.busy_us = (int32_t)(t1 - t0);
    markq_push(q, &m);
    nio_addu(busy_sum, (uint32_t)(t1 - t0));
    nio_st(cpu, nio_thread_cpu_us());
}

static void capture_cb(void* user, float* x, const nio_block* b) {
    (void)user;
    nio_inc(&G.cb_enter);
    const int probing = (int)nio_ld(&P.on);
    const uint64_t t0 = probing ? (uint64_t)nio_clock_us() : 0;
    const uint32_t n = (uint32_t)b->frames;
    const int64_t frame0 = b->frame;
    if (b->channels == 2 && probing) tap_write(0, x, n, frame0);
    if (b->channels == 2) {
        uint32_t now = nio_now_us32();
        sa_meter(x, n, (double)b->rate, &G.peak_l, &G.peak_r);
        nio_stf(&G.lvl_l, G.peak_l);
        nio_stf(&G.lvl_r, G.peak_r);
        sa_pass* p = (sa_pass*)nio_ldp(&G.pass);
        if (p) sa_pass_push(p, x, n, now);
        nio_ring* r = (nio_ring*)nio_ldp(&G.rec);
        if (r) {
            uint32_t w = nio_ring_write(r, x, n);
            if (w < n) nio_addu(&G.rec_dropped, n - w);
        }
    }
    if (probing) probe_cb_mark(&P.qcap, SA_MARK_CAP_CB, P.cap_session, frame0, n, t0, 0, 0, &P.busy_cap, &P.cpu_cap);
    nio_inc(&G.cap_callbacks);
    nio_inc(&G.cb_exit);
}

static void playback_cb(void* user, float* out, const nio_block* b) {
    (void)user;
    const int probing = (int)nio_ld(&P.on);
    const uint64_t t0 = probing ? (uint64_t)nio_clock_us() : 0;
    const uint32_t n = (uint32_t)b->frames;
    const int ch = b->channels;
    const int64_t frame0 = b->frame;
    sa_pass* p = (sa_pass*)nio_ldp(&G.pass);
    if (p && ch == 2) {
        const int tap = probing && P.alloc && n <= SA_SCRATCH;
        if (tap) p->tap = P.scratch;
        sa_pass_pull(p, out, n, nio_now_us32(), nio_ldf(&G.gain_bits));
        p->tap = NULL;
        if (tap) tap_write(1, P.scratch, n, frame0);
    } else {
        /* the output alone: its source (sa_set_source), else silence. src_busy is up around every
           look at the source, so sa_set_source knows when no call to the previous one is left */
        nio_inc(&G.src_busy);
        nio_fence();
        sa_source_fn src = (sa_source_fn)nio_ldp(&G.src_fn);
        int32_t got = 0;
        if (src && ch == 2) {
            got = src(nio_ldp(&G.src_user), out, (int32_t)n, b->rate);
            got = got < 0 ? 0 : (got > (int32_t)n ? (int32_t)n : got);
            const float g = nio_ldf(&G.gain_bits);
            for (int32_t i = 0; i < 2 * got; i++) out[i] *= g;
        }
        nio_addu(&G.src_busy, 0xFFFFFFFFu); /* -1 */
        memset(out + (size_t)got * ch, 0, (size_t)(n - (uint32_t)got) * ch * sizeof(float));
    }
    if (nio_ld(&P.guard)) {
        /* digital silence, whatever the passthrough made (measurements on a real output; native-io's
           volume stage after it leaves 0 at 0) */
        const size_t k = (size_t)n * ch;
        uint32_t bad = 0;
        for (size_t i = 0; i < k; i++) {
            if (out[i] != 0.0f) bad++;
            out[i] = 0.0f;
        }
        if (bad) nio_addu(&P.violations, bad);
    }
    /* where the output plays, by its own clock (native-io reads it every callback while probing,
       every 8th otherwise) */
    if (b->dev_us) nio_st(&P.clock_ok, 1);
    if (probing) probe_cb_mark(&P.qplay, SA_MARK_PLAY_CB, P.play_session, frame0, n, t0, b->dev_pos, b->dev_us, &P.busy_play, &P.cpu_play);
    nio_inc(&G.play_callbacks);
}

/* the output as the device gets it: after native-io's volume stage, before the format conversion */
static void playback_post(void* user, const float* out, const nio_block* b) {
    (void)user;
    if (nio_ld(&P.on) && P.alloc && b->channels == 2) tap_write(2, out, (uint32_t)b->frames, b->frame);
}

/* ======================================================================== devices */

static void to_sa_device(const nio_device* d, sa_device* o) {
    memset(o, 0, sizeof(*o));
    copy_name(o->name, d->name);
    copy_name(o->id, d->id);
    o->is_default = d->is_default;
    o->is_striso = G.backend == SA_BACKEND_SYSTEM && d->usb_vid == SA_STRISO_VID && d->usb_pid == SA_STRISO_PID;
    o->native_bits = d->native_bits;
    o->native_rate = d->native_rate;
    o->native_channels = d->native_channels;
    o->transport = d->bus; /* (SA_TRANSPORT_* are native-io's NIO_BUS_*) */
    o->dev_min = d->period_min;
    o->dev_default = d->period_default;
}

static void do_enumerate(void) {
    static sa_device caps[SA_MAXDEV], plays[SA_MAXDEV];
    nio_enumerate();
    int nc = 0, np = 0;
    nio_device d;
    for (int i = 0; i < nio_device_count(1) && nc < SA_MAXDEV; i++)
        if (nio_device_get(1, i, &d) == NIO_OK) to_sa_device(&d, &caps[nc++]);
    for (int i = 0; i < nio_device_count(0) && np < SA_MAXDEV; i++)
        if (nio_device_get(0, i, &d) == NIO_OK) {
            to_sa_device(&d, &plays[np]);
            plays[np++].is_striso = 0;
        }
    mx_lock(&G.lock);
    memcpy(G.caps, caps, sizeof(sa_device) * (size_t)nc);
    memcpy(G.plays, plays, sizeof(sa_device) * (size_t)np);
    G.ncap = nc;
    G.nplay = np;
    mx_unlock(&G.lock);
    nio_inc(&G.devices_gen);
}

/* a device of a fresh enumeration: by exact name; "" an input: the Striso (USB VID/PID, else a name
 * with "Striso"); "" an output: the system default (*d its description, *found 0) */
static int find_device(int capture, const char* name, nio_device* d, int* found) {
    *found = 0;
    nio_enumerate();
    const int n = nio_device_count(capture);
    nio_device x;
    if (name && name[0]) {
        for (int i = 0; i < n; i++)
            if (nio_device_get(capture, i, &x) == NIO_OK && strcmp(x.name, name) == 0) {
                *d = x;
                *found = 1;
                return 1;
            }
        return 0;
    }
    if (capture) {
        for (int i = 0; i < n && !*found; i++)
            if (nio_device_get(1, i, &x) == NIO_OK && G.backend == SA_BACKEND_SYSTEM && x.usb_vid == SA_STRISO_VID && x.usb_pid == SA_STRISO_PID) *d = x, *found = 1;
        for (int i = 0; i < n && !*found; i++)
            if (nio_device_get(1, i, &x) == NIO_OK && contains_ci(x.name, "striso")) *d = x, *found = 1;
        return *found;
    }
    for (int i = 0; i < n; i++)
        if (nio_device_get(0, i, &x) == NIO_OK && x.is_default) *d = x;
    return 1;
}

static int32_t err_of(int32_t nio_err, int capture) {
    if (nio_err == NIO_ERR_NOT_FOUND) return SA_ERR_NOT_FOUND;
    if (nio_err == NIO_ERR_PERMISSION) return SA_ERR_PERMISSION;
    if (nio_err == NIO_ERR_LOST) return SA_ERR_LOST;
    return capture ? SA_ERR_OPEN_CAPTURE : SA_ERR_OPEN_PLAYBACK;
}

/* ------------------------------------------------------------------------ recording */

static void rec_drain_all(void) {
    static float buf[4096 * 2];
    uint32_t n;
    while ((n = nio_ring_read(&G.rec_ring, buf, 4096)) > 0) {
        if (sa_wav_write(&G.wav, buf, n) != SA_OK) {
            /* keep draining so the ring empties; the error is reported once stopped */
            continue;
        }
    }
}

static void rec_stop(int32_t state, int32_t err) {
    if (!G.rec_open) return;
    nio_stp(&G.rec, NULL);
    if (!quiesce_capture()) {
        /* the capture thread is stuck: leave the ring to it rather than free it under it */
        G.rec_open = 0;
        sa_wav_end(&G.wav);
        G.rec_state = SA_REC_STOPPED;
        G.rec_error = SA_ERR_FILE;
        return;
    }
    rec_drain_all();
    int werr = G.wav.error;
    int rc = sa_wav_end(&G.wav);
    nio_ring_free(&G.rec_ring);
    G.rec_open = 0;
    G.rec_state = state;
    G.rec_error = err != SA_OK ? err : (werr ? werr : (rc != SA_OK ? rc : SA_OK));
    if (G.rec_error != SA_OK) G.rec_state = SA_REC_STOPPED;
}

static void rec_start(const char* path) {
    if (G.rec_open) rec_stop(SA_REC_IDLE, SA_OK);
    if (!G.cap_open) {
        G.rec_state = SA_REC_STOPPED;
        G.rec_error = SA_ERR_NOT_RUNNING;
        return;
    }
    FILE* f = sa_fopen_utf8(path, "wb");
    if (!f) {
        G.rec_state = SA_REC_STOPPED;
        G.rec_error = SA_ERR_FILE;
        return;
    }
    int32_t bits = G.rec_bits_choice;
    if (sa_wav_begin(&G.wav, f, (uint32_t)G.cap_rate, 2, bits) != SA_OK || nio_ring_init(&G.rec_ring, (uint32_t)G.cap_rate * 3) != 0) {
        if (G.wav.f) sa_wav_end(&G.wav);
        else fclose(f);
        G.rec_state = SA_REC_STOPPED;
        G.rec_error = SA_ERR_FILE;
        return;
    }
    nio_st(&G.rec_dropped, 0);
    G.rec_bits = bits;
    G.rec_open = 1;
    G.rec_state = SA_REC_ON;
    G.rec_error = SA_OK;
    G.rec_header_us = nio_now_us32();
    nio_stp(&G.rec, &G.rec_ring);
}

static void rec_service(void) {
    if (!G.rec_open) return;
    static float buf[4096 * 2];
    uint32_t n;
    while ((n = nio_ring_read(&G.rec_ring, buf, 4096)) > 0) {
        int rc = sa_wav_write(&G.wav, buf, n);
        if (rc != SA_OK) {
            rec_stop(SA_REC_STOPPED, rc);
            return;
        }
    }
    uint32_t now = nio_now_us32();
    if (now - G.rec_header_us > 1000000u) {
        /* a crash or a pulled plug still leaves a readable file */
        G.rec_header_us = now;
        if (sa_wav_update_header(&G.wav) != SA_OK) rec_stop(SA_REC_STOPPED, SA_ERR_FILE);
    }
}

/* ------------------------------------------------------------------------ open / close */

static void close_playback(int32_t state, int32_t err) {
    if (G.play) {
        nio_stream_close(G.play); /* no playback callback after this */
        drain_nio();
        G.play = NULL;
    }
    G.play_open = 0;
    sa_pass* p = G.pass_owned;
    if (p) {
        nio_stp(&G.pass, NULL);
        if (quiesce_capture()) {
            drain_events();
            G.ev_lost += nio_ld(&p->ev_in.lost) + nio_ld(&p->ev_out.lost);
            G.pass_owned = NULL;
            sa_pass_free(p);
            free(p);
        } /* else leaked on purpose: the capture thread may still hold it */
        G.pass_owned = NULL;
    }
    G.play_state = state;
    G.play_error = err;
    G.play_buffer = G.play_lat = G.play_actual = 0;
}

static void close_capture(int32_t state, int32_t err) {
    rec_stop(G.rec_open ? SA_REC_STOPPED : G.rec_state, state == SA_DEV_LOST ? SA_ERR_LOST : SA_OK);
    close_playback(SA_DEV_CLOSED, SA_OK);
    if (G.cap) {
        nio_stream_close(G.cap);
        drain_nio();
        G.cap = NULL;
    }
    G.cap_open = 0;
    nio_stf(&G.lvl_l, 0);
    nio_stf(&G.lvl_r, 0);
    G.peak_l = G.peak_r = 0;
    G.cap_state = state;
    G.cap_error = err;
    G.cap_buffer = G.cap_lat = 0;
}

static void open_capture(void) {
    nio_device d;
    int found = 0;
    G.cap_result = 0;
    G.cap_excl_result = 0;
    if (!find_device(1, G.cur.input, &d, &found) || !found) {
        G.cap_state = SA_DEV_FAILED;
        G.cap_error = SA_ERR_NOT_FOUND;
        return;
    }
    /* macOS asks the user before an app may use audio input (the null backend needs nobody's leave) */
    int mic = G.backend == SA_BACKEND_SYSTEM ? nio_mic_status() : SA_MIC_NA;
    G.mic = mic;
    G.mic_us = nio_now_us32();
    if (mic == SA_MIC_UNDETERMINED || mic == SA_MIC_DENIED || mic == SA_MIC_RESTRICTED) {
        if (mic == SA_MIC_UNDETERMINED && !G.mic_asked) {
            G.mic_asked = 1;
            nio_mic_request();
        }
        G.cap_state = SA_DEV_FAILED;
        G.cap_error = SA_ERR_PERMISSION;
        return;
    }
    G.cap_dmin = d.period_min;
    G.cap_ddef = d.period_default;
    probe_reset(1); /* no capture callback runs now */
    nio_stream_config c;
    memset(&c, 0, sizeof(c));
    c.capture = 1;
    copy_name(c.device, d.id);
    c.period = G.cur.period;
    c.exclusive = (G.cur.exclusive & SA_EXCLUSIVE_INPUT) && G.backend == SA_BACKEND_SYSTEM; /* the input in its own format, 24-bit first */
    c.channels = 2;
    c.whole_buffers = 1; /* whole device buffers: the passthrough measures bursts */
    nio_callbacks cb = {capture_cb, NULL, cap_packet, NULL};
    nio_stream* s = nio_stream_open(&c, &cb);
    nio_stream_status st;
    memset(&st, 0, sizeof(st));
    if (s) nio_stream_status_get(s, &st);
    G.cap_excl_result = c.exclusive && !st.exclusive ? st.excl_result : 0;
    if (!s || st.state != NIO_STREAM_RUNNING) {
        if (s) nio_stream_close(s);
        G.cap_state = SA_DEV_FAILED;
        G.cap_error = s ? err_of(st.error, 1) : SA_ERR_OPEN_CAPTURE;
        G.cap_result = st.os_result;
        return;
    }
    G.cap = s;
    G.cap_open = 1;
    G.cap_rate = st.rate;
    G.cap_channels = st.channels;
    G.cap_period = st.period;
    G.cap_exclusive = st.exclusive;
    G.cap_bits = st.bits;
    G.cap_buffer = st.period;
    G.cap_lat = st.stream_latency;
    log_now(SA_EV_OPEN, 1, G.cap_buffer, st.exclusive);
    /* the recording format follows the device */
    int32_t src = st.bits > 0 ? st.bits : d.native_bits;
    G.rec_bits_choice = src == 16 ? 16 : (src == 24 || src == 32 ? 24 : -32);
    G.wd_count = nio_ld(&G.cap_callbacks);
    G.wd_us = nio_now_us32();
    G.cap_state = SA_DEV_RUNNING;
    G.cap_error = SA_OK;
}

static void open_playback(void) {
    nio_device d;
    memset(&d, 0, sizeof(d));
    int found = 0;
    G.play_result = 0;
    G.play_excl_result = 0;
    if (!find_device(0, G.cur.output, &d, &found)) {
        G.play_state = SA_DEV_FAILED;
        G.play_error = SA_ERR_NOT_FOUND;
        return;
    }
    G.play_dmin = d.period_min;
    G.play_ddef = d.period_default;
    probe_reset(0); /* no playback callback runs now */
    nio_stream_config c;
    memset(&c, 0, sizeof(c));
    if (found) copy_name(c.device, d.id); /* (else the default, followed when it changes) */
    c.period = G.cur.period;
    /* exclusive bypasses the Windows mixer and its volume: native-io applies the volume, and an
       output whose volume cannot be read plays shared */
    c.exclusive = (G.cur.exclusive & SA_EXCLUSIVE_OUTPUT) && G.backend == SA_BACKEND_SYSTEM;
    c.channels = 2;
    c.whole_buffers = 1;
    c.paused = 1; /* (the passthrough is set up before the first callback: it sees the output's pre-roll) */
    const float tv = nio_ldf(&G.vol_test_bits);
    if (G.backend == SA_BACKEND_NULL && (G.cur.exclusive & SA_EXCLUSIVE_OUTPUT) && tv >= 0) {
        c.test_volume_on = 1;
        c.test_volume = tv;
    }
    nio_callbacks cb = {playback_cb, playback_post, NULL, NULL};
    nio_stream* s = nio_stream_open(&c, &cb);
    nio_stream_status st;
    memset(&st, 0, sizeof(st));
    if (s) nio_stream_status_get(s, &st);
    G.play_excl_result = c.exclusive && !st.exclusive ? st.excl_result : 0; /* MA_BUSY (-17): another program holds it */
    if (!s || st.state != NIO_STREAM_RUNNING) {
        if (s) nio_stream_close(s);
        G.play_state = SA_DEV_FAILED;
        G.play_error = s ? err_of(st.error, 0) : SA_ERR_OPEN_PLAYBACK;
        G.play_result = st.os_result;
        return;
    }
    G.play = s;
    G.play_open = 1;
    G.play_rate = st.rate;
    G.play_period = st.period;
    G.play_periods = st.period > 0 && st.buffer > 0 ? (st.buffer + st.period - 1) / st.period : 1;
    G.play_exclusive = st.exclusive;
    G.play_transport = st.bus;
    G.play_buffer = st.period;
    G.play_actual = st.buffer;
    G.play_lat = st.stream_latency;
    log_now(SA_EV_OPEN, 0, G.play_buffer, st.exclusive);
    P.play_rate = st.rate > 0 ? st.rate : 48000;
    nio_st(&P.clock_ok, 0);
    nio_stream_measure(s, (int32_t)nio_ld(&P.on));
    if (!(G.cur.exclusive & SA_OUTPUT_ONLY)) { /* output only: no passthrough, the callback plays the source or silence */
        sa_pass* p = (sa_pass*)malloc(sizeof(sa_pass));
        uint32_t in_hint = G.cap_buffer > 0 ? (uint32_t)G.cap_buffer : (uint32_t)G.cap_period;
        if (!p || sa_pass_init(p, (double)G.cap_rate, (double)st.rate, in_hint) != 0) {
            free(p);
            close_playback(SA_DEV_FAILED, SA_ERR_OPEN_PLAYBACK);
            return;
        }
        /* how late a playback wake-up may come before the device runs dry: exclusive, one buffer (the
           other one is playing); shared, what the buffer holds beyond one engine period */
        double slack_us = 0;
#if defined(_WIN32)
        if (G.backend == SA_BACKEND_SYSTEM) {
            double rate = st.rate;
            int32_t actual = st.buffer, per = st.period;
            slack_us = st.exclusive ? actual * 1e6 / rate : (actual > per ? (actual - per) * 1e6 / rate : 0);
        }
#endif
        sa_pass_set_output(p, (uint32_t)(G.play_buffer > 0 ? G.play_buffer : 0), slack_us);
        G.pass_owned = p;
        nio_stp(&G.pass, p);
    }
    if (nio_stream_start(s) != NIO_OK) {
        nio_stream_status_get(s, &st);
        close_playback(SA_DEV_FAILED, SA_ERR_OPEN_PLAYBACK);
        G.play_result = st.os_result;
        return;
    }
    G.play_state = SA_DEV_RUNNING;
    G.play_error = SA_OK;
}

static void close_all(void) {
    close_capture(SA_DEV_CLOSED, SA_OK);
    G.play_state = SA_DEV_CLOSED;
    G.play_error = SA_OK;
}

/* the wanted state, from what is open now */
static void apply(const sa_want* w) {
    sa_want old = G.cur;
    G.cur = *w;
    if (!w->run) {
        close_all();
        return;
    }
    if (w->exclusive & SA_OUTPUT_ONLY) {
        int change = !G.play_open || G.cap_open || !(old.exclusive & SA_OUTPUT_ONLY) || strcmp(old.output, w->output) != 0 ||
                     old.period != w->period || (old.exclusive & SA_EXCLUSIVE_OUTPUT) != (w->exclusive & SA_EXCLUSIVE_OUTPUT);
        if (change) {
            close_all();
            open_playback();
        }
        return;
    }
    if (old.exclusive & SA_OUTPUT_ONLY) close_all(); /* back to input + output */
    int cap_change = !G.cap_open || strcmp(old.input, w->input) != 0 || old.period != w->period ||
                     (old.exclusive & SA_EXCLUSIVE_INPUT) != (w->exclusive & SA_EXCLUSIVE_INPUT);
    if (cap_change) {
        close_all();
        open_capture();
        if (!G.cap_open) return;
    }
    int play_change = cap_change || (w->monitor ? 1 : 0) != (G.play_open ? 1 : 0) || strcmp(old.output, w->output) != 0 ||
                      old.period != w->period || (w->monitor && !G.play_open) ||
                      (old.exclusive & SA_EXCLUSIVE_OUTPUT) != (w->exclusive & SA_EXCLUSIVE_OUTPUT);
    if (play_change) {
        close_playback(SA_DEV_CLOSED, SA_OK);
        if (w->monitor) open_playback();
    }
}

static void check_lost(void) {
    nio_stream_status st;
    if (G.cap_open) {
        uint32_t now = nio_now_us32(), cnt = nio_ld(&G.cap_callbacks);
        if (cnt != G.wd_count) {
            G.wd_count = cnt;
            G.wd_us = now;
        }
        uint32_t limit = 1500000u; /* 1.5 s without a capture callback: gone */
        int stalled = (now - G.wd_us) > limit;
        nio_stream_status_get(G.cap, &st);
        if (stalled || st.state != NIO_STREAM_RUNNING) {
            close_capture(SA_DEV_LOST, SA_ERR_LOST);
            return;
        }
    }
    if (G.play_open) {
        nio_stream_status_get(G.play, &st);
        if (st.state != NIO_STREAM_RUNNING) close_playback(SA_DEV_LOST, SA_ERR_LOST);
    }
}

/* The latency breakdown the app shows, as striso_bench measures it (packages/striso_bench):
 *   input   the wait for the input's next wake-up, half its interval on average, + what the system
 *           adds. Windows: about 1 ms in exclusive mode (usbaudio2 completes its transfers per 1 ms
 *           frame; the marker measured 2.5 ms from the bus to the callback at a 3 ms period), none in
 *           shared mode (3.5 ms at its 7 ms). WASAPI's capture "stream latency" is the buffer itself:
 *           adding it (as before) counted the period twice. macOS: Core Audio's reported device +
 *           stream latency + safety offset.
 *   output  measured: from a callback to when its first frame plays, by the output's own clock
 *           (IAudioClock; Core Audio's presentation time), + half the take (the mean frame), + the
 *           latency the device reports for its stream (WASAPI GetStreamLatency, which a Bluetooth
 *           endpoint makes large; Core Audio's device + stream latency); where no clock is there,
 *           the buffer model + that latency. */
static double input_ms(double nominal_ms, double fs, int exclusive) {
#if defined(_WIN32)
    (void)fs;
    return nominal_ms / 2 + (G.backend == SA_BACKEND_SYSTEM && exclusive ? 1.0 : 0.0);
#else
    (void)exclusive;
    return nominal_ms / 2 + G.cap_lat / fs * 1000;
#endif
}

static double output_ms(double model_frames, double take, double rate, float ahead) {
    if (ahead > 0) {
        /* after the clock's position: what the device reports for its stream (Core Audio: device +
           stream latency; WASAPI: IAudioClient::GetStreamLatency, e.g. a Bluetooth endpoint's) */
        return (ahead + take / 2 + G.play_lat) / rate * 1000;
    }
    return (model_frames + G.play_lat) / rate * 1000;
}

static void publish(void) {
    sa_status s;
    memset(&s, 0, sizeof(s));
    s.api_version = SA_API_VERSION;
    s.initialised = 1;
    s.backend = G.backend;
    s.config_gen = G.cur_gen;
    s.devices_gen = nio_ld(&G.devices_gen);
    s.capture_state = G.cap_state;
    s.capture_error = G.cap_error;
    s.capture_result = G.cap_result;
    s.capture_excl_result = G.cap_excl_result;
    s.capture_dev_min = G.cap_dmin;
    s.capture_dev_default = G.cap_ddef;
    nio_stream_status cst, pst;
    memset(&cst, 0, sizeof(cst));
    memset(&pst, 0, sizeof(pst));
    if (G.cap_open) {
        nio_stream_status_get(G.cap, &cst);
        s.capture_rate = G.cap_rate;
        s.capture_channels = G.cap_channels;
        s.capture_period = G.cap_period;
        s.capture_exclusive = G.cap_exclusive;
        s.capture_bits = G.cap_bits;
        s.capture_buffer = G.cap_buffer;
        s.capture_stream_latency = G.cap_lat;
    }
    s.capture_callbacks = nio_ld(&G.cap_callbacks);
    s.playback_state = G.play_state;
    s.playback_error = G.play_error;
    s.playback_result = G.play_result;
    s.playback_excl_result = G.play_excl_result;
    s.playback_dev_min = G.play_dmin;
    s.playback_dev_default = G.play_ddef;
    if (G.play_open) {
        nio_stream_status_get(G.play, &pst);
        s.playback_rate = G.play_rate;
        s.playback_period = G.play_period;
        s.playback_periods = G.play_periods;
        s.playback_exclusive = G.play_exclusive;
        s.playback_buffer = G.play_buffer;
        s.playback_stream_latency = G.play_lat;
        s.playback_transport = G.play_transport;
    }
    s.playback_callbacks = nio_ld(&G.play_callbacks);
    s.gain = nio_ldf(&G.gain_bits);
    sa_pass* p = G.pass_owned;
    if (p && G.cap_open && G.play_open) {
        double fs = p->fs_in;
        float ring = nio_ldf(&p->st_ring);
        s.ring_ms = (float)(ring / fs * 1000);
        s.target_ms = (float)(nio_ldf(&p->st_target) / fs * 1000);
        s.margin_ms = (float)(nio_ldf(&p->st_margin) / fs * 1000);
        s.drift_ppm = nio_ldf(&p->st_ppm);
        s.underruns = nio_ld(&p->underruns);
        s.overruns = nio_ld(&p->overruns);
        s.resyncs = nio_ld(&p->resyncs);
        s.in_late = nio_ld(&p->in_late);
        s.out_late = nio_ld(&p->out_late);
        s.out_glitches = nio_ld(&p->out_glitches);
        s.servo_limits = nio_ld(&p->clamps);
        s.retargets = nio_ld(&p->retargets);
        s.streaming = (int32_t)nio_ld(&p->streaming);
        s.level_out = nio_ldf(&p->st_peak);
        s.cap_nominal_us = nio_ld(&p->tin.st_nominal_us);
        s.cap_max_gap_us = nio_ld(&p->tin.st_max_gap_us);
        s.cap_recent_gap_us = nio_ld(&p->tin.st_recent_gap_us);
        s.cap_burst = nio_ld(&p->tin.st_burst);
        s.cap_burst_max = nio_ld(&p->tin.st_burst_max);
        s.play_nominal_us = nio_ld(&p->tout.st_nominal_us);
        s.play_max_gap_us = nio_ld(&p->tout.st_max_gap_us);
        s.play_recent_gap_us = nio_ld(&p->tout.st_recent_gap_us);
        s.play_burst = nio_ld(&p->tout.st_burst);
        s.play_burst_max = nio_ld(&p->tout.st_burst_max);
        /* the breakdown. input: the wait for the input's next wake-up (half its interval on average)
           + what the system reports for it; ring: the mean delay in the ring and the resampler;
           output: its buffer (exclusive: the one being written waits for the one playing; shared:
           the buffer is kept full, less half an engine period) + what the system reports */
        double nom_in = s.cap_nominal_us > 0 ? s.cap_nominal_us * 1e-3 : (G.cap_buffer > 0 ? G.cap_buffer / fs * 1000 : 0);
        s.in_ms = (float)input_ms(nom_in, fs, s.capture_exclusive);
        double pr = s.playback_rate > 0 ? s.playback_rate : 48000;
        double ob = G.play_buffer > 0 ? G.play_buffer : (double)s.playback_period * (s.playback_periods > 0 ? s.playback_periods : 1);
        double take = s.play_burst > 0 ? s.play_burst : ob;
        double out_frames = s.playback_exclusive ? ob : (ob > take / 2 ? ob - take / 2 : ob);
#if defined(_WIN32)
        if (G.backend == SA_BACKEND_SYSTEM && !s.playback_exclusive) {
            /* shared: miniaudio keeps the whole client buffer filled */
            int32_t actual = G.play_actual;
            if (actual > 0) out_frames = actual - take / 2 > 0 ? actual - take / 2 : actual;
        }
#endif
        s.out_ms = (float)output_ms(out_frames, take, pr, pst.ahead);
        s.latency_ms = s.in_ms + s.ring_ms + s.out_ms;
    } else if (G.play_open) {
        /* the output alone (SA_OUTPUT_ONLY): its part of the breakdown, as above */
        double pr = s.playback_rate > 0 ? s.playback_rate : 48000;
        double ob = G.play_buffer > 0 ? G.play_buffer : (double)s.playback_period * (s.playback_periods > 0 ? s.playback_periods : 1);
        double out_frames = s.playback_exclusive ? ob : ob / 2;
#if defined(_WIN32)
        if (G.backend == SA_BACKEND_SYSTEM && !s.playback_exclusive) {
            int32_t actual = G.play_actual;
            if (actual > 0) out_frames = actual - ob / 2 > 0 ? actual - ob / 2 : actual;
        }
#endif
        s.out_ms = (float)output_ms(out_frames, ob, pr, pst.ahead);
    }
    s.record_state = G.rec_state;
    s.record_error = G.rec_error;
    s.record_bits = G.rec_bits;
    s.record_frames = G.wav.frames;
    s.record_dropped = nio_ld(&G.rec_dropped);
    uint32_t now = nio_now_us32();
    if (G.mic_us == 0 || now - G.mic_us > 1000000u) {
        G.mic = nio_mic_status();
        G.mic_us = now | 1u;
    }
    s.mic_permission = G.mic;
    s.rt_capture = cst.rt;
    s.rt_playback = pst.rt;
    nio_rt_info(&G.rt_control, &G.timer_1ms, &G.power_off);
    s.rt_control = G.rt_control;
    s.timer_1ms = G.timer_1ms;
    s.power_throttling_off = G.power_off;
    s.events_lost = events_lost();
    s.cap_discontinuities = cst.discontinuities;
    s.silence_violations = nio_ld(&P.violations);
    s.probe_lost = nio_ld(&P.lost);
    s.probe_on = (int32_t)nio_ld(&P.on);
    s.cpu_capture_us = nio_ld(&P.cpu_cap);
    s.cpu_playback_us = nio_ld(&P.cpu_play);
    s.busy_capture_us = nio_ld(&P.busy_cap);
    s.busy_playback_us = nio_ld(&P.busy_play);
    s.playback_clock = G.play_open ? (int32_t)nio_ld(&P.clock_ok) : 0;
    s.silence_guard = (int32_t)nio_ld(&P.guard);
    s.playback_volume = G.play_open ? pst.volume : 1.0f;
    mx_lock(&G.lock);
    s.event_seq = G.ev_seq;
    G.st = s;
    mx_unlock(&G.lock);
}

static void control_main(void* arg) {
    (void)arg;
    if (nio_init(G.backend == SA_BACKEND_NULL ? NIO_BACKEND_NULL : NIO_BACKEND_SYSTEM) != NIO_OK) {
        nio_st(&G.ready, 2);
        return;
    }
    nio_event ev[64];
    for (int n; (n = nio_events(G.nio_seq, ev, 64)) > 0;) G.nio_seq = ev[n - 1].seq;
    do_enumerate();
    publish();
    nio_st(&G.ready, 1);
    while (!nio_ld(&G.quit)) {
        sa_want want;
        char path[2048];
        mx_lock(&G.lock);
        want = G.want;
        uint32_t gen = G.want_gen, rgen = G.rec_gen, ereq = G.enum_req;
        int32_t ron = G.rec_on;
        memcpy(path, G.rec_path, sizeof(path));
        mx_unlock(&G.lock);

        if (ereq != G.enum_done) {
            G.enum_done = ereq;
            do_enumerate();
        }
        if (gen != G.cur_gen) {
            apply(&want);
            G.cur_gen = gen;
        }
        check_lost();
        if (rgen != G.cur_rec_gen) {
            G.cur_rec_gen = rgen;
            if (ron) rec_start(path);
            else rec_stop(SA_REC_IDLE, SA_OK);
        }
        rec_service();
        if (G.play) nio_stream_measure(G.play, (int32_t)nio_ld(&P.on));
        if (G.play && G.backend == SA_BACKEND_NULL && (G.cur.exclusive & SA_EXCLUSIVE_OUTPUT)) {
            /* tests: an output asked exclusive plays at sa_test_output_volume's system volume */
            const float tv = nio_ldf(&G.vol_test_bits);
            nio_stream_test_volume(G.play, tv >= 0, tv);
        }
        drain_events();
        publish();
        nio_sleep_ms(G.cap_open ? 10 : 25);
    }
    close_all();
    drain_events();
    publish();
    nio_shutdown();
}

/* ======================================================================== API */

SA_API int32_t sa_api_version(void) { return SA_API_VERSION; }
SA_API const char* sa_miniaudio_version(void) { return nio_miniaudio_version(); }
SA_API int32_t sa_sizeof_status(void) { return (int32_t)sizeof(sa_status); }
SA_API int32_t sa_sizeof_device(void) { return (int32_t)sizeof(sa_device); }
SA_API int32_t sa_sizeof_event(void) { return (int32_t)sizeof(sa_event); }

SA_API int32_t sa_init(int32_t backend) {
    if (G.inited) return SA_OK;
    const uint32_t vol_test = G.vol_test_bits;
    memset(&G, 0, sizeof(G));
    G.vol_test_bits = vol_test;
    if (G.vol_test_bits == 0) nio_stf(&G.vol_test_bits, -1.0f);
    G.backend = backend == SA_BACKEND_NULL ? SA_BACKEND_NULL : SA_BACKEND_SYSTEM;
    G.t0_us = (uint64_t)nio_clock_us();
    nio_stf(&G.gain_bits, 0.5f);
    G.cur.period = 0;
    G.rec_bits = 0;
    mx_init(&G.lock);
    G.thread = sa_thread_start(control_main, NULL);
    if (!G.thread) return SA_ERR_NO_CONTEXT;
    for (int i = 0; i < 10000 && nio_ld(&G.ready) == 0; i++) nio_sleep_ms(1);
    if (nio_ld(&G.ready) != 1) {
        nio_st(&G.quit, 1);
        sa_thread_join(G.thread);
        memset(&G, 0, sizeof(G));
        nio_stf(&G.vol_test_bits, -1.0f);
        return SA_ERR_NO_CONTEXT;
    }
    G.inited = 1;
    return SA_OK;
}

SA_API void sa_shutdown(void) {
    if (!G.inited) return;
    nio_st(&G.quit, 1);
    sa_thread_join(G.thread);
    G.inited = 0;
}

SA_API void sa_enumerate(void) {
    if (!G.inited) return;
    mx_lock(&G.lock);
    G.enum_req++;
    mx_unlock(&G.lock);
}

SA_API int32_t sa_device_count(int32_t capture) {
    if (!G.inited) return 0;
    mx_lock(&G.lock);
    int32_t n = capture ? G.ncap : G.nplay;
    mx_unlock(&G.lock);
    return n;
}

SA_API int32_t sa_device_get(int32_t capture, int32_t i, sa_device* out) {
    if (!G.inited || !out) return SA_ERR_BAD_ARG;
    int32_t rc = SA_ERR_BAD_ARG;
    mx_lock(&G.lock);
    int32_t n = capture ? G.ncap : G.nplay;
    if (i >= 0 && i < n) {
        *out = capture ? G.caps[i] : G.plays[i];
        rc = SA_OK;
    }
    mx_unlock(&G.lock);
    return rc;
}

SA_API uint32_t sa_configure(int32_t run, const char* input, const char* output, int32_t period, int32_t monitor, int32_t exclusive) {
    if (!G.inited) return 0;
    if (period < 16) period = 16;
    if (period > 4096) period = 4096;
    mx_lock(&G.lock);
    G.want.run = run ? 1 : 0;
    copy_name(G.want.input, input);
    copy_name(G.want.output, output);
    G.want.period = period;
    G.want.monitor = monitor ? 1 : 0;
    G.want.exclusive = exclusive & (SA_EXCLUSIVE_INPUT | SA_EXCLUSIVE_OUTPUT | SA_OUTPUT_ONLY);
    uint32_t gen = ++G.want_gen;
    mx_unlock(&G.lock);
    return gen;
}

SA_API void sa_set_gain(float gain) {
    if (!(gain >= 0)) gain = 0;
    if (gain > 4) gain = 4;
    nio_stf(&G.gain_bits, gain);
}

SA_API void sa_record_start(const char* path) {
    if (!G.inited || !path) return;
    size_t n = strlen(path);
    if (n >= sizeof(G.rec_path)) return;
    mx_lock(&G.lock);
    memcpy(G.rec_path, path, n + 1);
    G.rec_on = 1;
    G.rec_gen++;
    mx_unlock(&G.lock);
}

SA_API void sa_record_stop(void) {
    if (!G.inited) return;
    mx_lock(&G.lock);
    G.rec_on = 0;
    G.rec_gen++;
    mx_unlock(&G.lock);
}

SA_API void sa_get_status(sa_status* out) {
    if (!out) return;
    if (!G.inited) {
        memset(out, 0, sizeof(*out));
        out->api_version = SA_API_VERSION;
        out->mic_permission = nio_mic_status();
        return;
    }
    mx_lock(&G.lock);
    *out = G.st;
    mx_unlock(&G.lock);
    out->level_l = nio_ldf(&G.lvl_l);
    out->level_r = nio_ldf(&G.lvl_r);
    out->capture_callbacks = nio_ld(&G.cap_callbacks);
    out->playback_callbacks = nio_ld(&G.play_callbacks);
    out->gain = nio_ldf(&G.gain_bits);
    uint64_t now = (uint64_t)nio_clock_us() - G.t0_us;
    out->now_lo = (uint32_t)now;
    out->now_hi = (uint32_t)(now >> 32);
}

SA_API int32_t sa_get_events(uint32_t after_seq, sa_event* out, int32_t max) {
    if (!G.inited || !out || max <= 0) return 0;
    int32_t n = 0;
    mx_lock(&G.lock);
    uint32_t newest = G.ev_seq;
    uint32_t oldest = newest > SA_EVLOG ? newest - SA_EVLOG + 1 : 1;
    uint32_t from = after_seq + 1 > oldest ? after_seq + 1 : oldest;
    for (uint32_t s = from; s <= newest && n < max; s++) out[n++] = G.evlog[(s - 1) % SA_EVLOG];
    mx_unlock(&G.lock);
    return n;
}

SA_API void sa_test_jitter(int32_t max_late_us, int32_t every_n, int32_t output) { nio_test_jitter(max_late_us, every_n, output); }

SA_API void sa_test_output_volume(float volume) { nio_stf(&G.vol_test_bits, volume); }

SA_API void sa_test_input(float hz, float amplitude) { nio_test_input(hz > 0 ? hz : 0.0f, amplitude); }

SA_API int32_t sa_documents_dir(char* out, int32_t size) {
    if (!out || size <= 0) return 0;
    return sa_documents_dir_impl(out, size);
}

SA_API void sa_request_mic(void) { nio_mic_request(); }

/* ------------------------------------------------------------------------ measurements (API 3) */

SA_API int64_t sa_clock_us(void) { return nio_clock_us(); }
SA_API int32_t sa_sizeof_mark(void) { return (int32_t)sizeof(sa_mark); }

SA_API void sa_probe(int32_t on) {
    if (on && !P.alloc) {
        /* once, before any callback can see it on (they check P.alloc after P.on) */
        P.scratch = (float*)malloc(sizeof(float) * 2 * SA_SCRATCH);
        if (!P.scratch || nio_ring_init(&P.tap[0], SA_TAP_FRAMES) != 0 || nio_ring_init(&P.tap[1], SA_TAP_FRAMES) != 0 ||
            nio_ring_init(&P.tap[2], SA_TAP_FRAMES) != 0) {
            free(P.scratch);
            P.scratch = NULL;
            for (int k = 0; k < 3; k++) nio_ring_free(&P.tap[k]);
            return;
        }
        P.alloc = 1;
    }
    nio_st(&P.on, on && P.alloc ? 1u : 0u);
}

SA_API int32_t sa_probe_audio(int32_t which, float* out, int32_t max_frames, int64_t* first_frame, int32_t* session) {
    if (!G.inited || !P.alloc || which < 0 || which > 2 || !out || max_frames <= 0) return 0;
    mx_lock(&G.lock);
    uint32_t n = nio_ring_read(&P.tap[which], out, (uint32_t)max_frames);
    if (first_frame) *first_frame = P.tap_first[which] + P.tap_read[which];
    if (session) *session = P.tap_session[which];
    P.tap_read[which] += n;
    mx_unlock(&G.lock);
    return (int32_t)n;
}

static int32_t markq_pop(sa_markq* q, sa_mark* out, int32_t max) {
    int32_t n = 0;
    uint32_t r = nio_ld(&q->r), w = nio_ld(&q->w);
    while (r != w && n < max) out[n++] = q->it[r++ % SA_MARKQ];
    nio_st(&q->r, r);
    return n;
}

SA_API int32_t sa_probe_marks(sa_mark* out, int32_t max) {
    if (!G.inited || !out || max <= 0) return 0;
    mx_lock(&G.lock);
    int32_t n = markq_pop(&P.qcap, out, max);
    n += markq_pop(&P.qplay, out + n, max - n);
    mx_unlock(&G.lock);
    return n;
}

SA_API void sa_silence_guard(int32_t on) { nio_st(&P.guard, on ? 1u : 0u); }

SA_API int32_t sa_set_source(sa_source_fn fn, void* user) {
    if (fn && nio_ldp(&G.src_fn) == (void*)fn && nio_ldp(&G.src_user) == user) return SA_OK; /* already attached */
    /* detach first, then wait until the callback is out of the previous source: it either saw
       NULL or is counted in src_busy (both sides fence between their store and their load) */
    nio_stp(&G.src_fn, NULL);
    nio_fence();
    const int64_t t0 = nio_clock_us();
    while (nio_ld(&G.src_busy) != 0) {
        if (nio_clock_us() - t0 > 500000) return SA_ERR_BUSY; /* left detached: silence */
        nio_sleep_ms(1);
    }
    nio_stp(&G.src_user, user);
    nio_stp(&G.src_fn, (void*)fn);
    return SA_OK;
}

SA_API int32_t sa_output_busy(const char* output) {
    if (!G.inited || G.backend != SA_BACKEND_SYSTEM) return -1;
    if (output && output[0]) {
        int found = 0;
        mx_lock(&G.lock);
        for (int i = 0; i < G.nplay; i++)
            if (strcmp(G.plays[i].name, output) == 0) found = 1;
        mx_unlock(&G.lock);
        if (!found) return -1;
    }
    return nio_output_sessions_active(output ? output : "");
}

/* the self-test reaches into the state above (null-backend session) */
int sa_internal_inited(void) { return G.inited; }
