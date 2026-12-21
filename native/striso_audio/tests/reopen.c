/* A switch of the default output between control ticks. Use the real callbacks,
   resampler and status publisher, with a synthetic device and a 10 ms clock. */
#include "ioquay.h"
#include "ioquay_util.h"
#include <stdio.h>
#include <stdlib.h>

#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "line %d: %s\n", __LINE__, #expr); exit(1); } } while (0)

static ioq_stream_status play, cap;
static ioq_callbacks cb;
static uint32_t now_us;

static ioq_stream* mock_open(const ioq_stream_config* config, const ioq_callbacks* callbacks) {
    CHECK(!config->capture && !config->device[0] && config->rate == 0);
    cb = *callbacks;
    return (ioq_stream*)&play;
}

static int mock_status(ioq_stream* stream, ioq_stream_status* status) {
    *status = stream == (ioq_stream*)&play ? play : cap;
    return IOQ_OK;
}

static int mock_start(ioq_stream* stream) {
    CHECK(stream == (ioq_stream*)&play);
    play.state = IOQ_STREAM_RUNNING;
    return IOQ_OK;
}

#define ioq_stream_open mock_open
#define ioq_stream_start mock_start
#define ioq_stream_status_get mock_status
#define ioq_stream_close(s) ((void)(s))
#define ioq_stream_number(s) ((s) == (ioq_stream*)&play ? 1 : 2)
#define ioq_stream_measure(s, v) ((void)0)
#define ioq_now_us32() now_us
#include "striso_audio.c"

static void device(int rate, int session) {
    play.session = session;
    play.rate = rate;
    play.channels = 2;
    play.period = rate / 100;
    play.buffer = 2 * play.period;
    play.period_min = session * 32;
    play.stream_latency = 10 * session;
    play.state = IOQ_STREAM_OPENED;
}

static void test_switch(int initial, int next, int observe_open) {
    G.cap_open = 1;
    G.cap = (ioq_stream*)&cap;
    G.cap_rate = cap.rate = 48000;
    G.cap_buffer = cap.period = 480;
    G.cap_state = SA_DEV_RUNNING;
    cap.state = IOQ_STREAM_RUNNING;
    G.cur.period = 480;
    G.cur.monitor = G.cur.run = 1;
    sa_set_gain(1.0f);
    device(initial, 1);
    open_playback();
    CHECK(G.play_open && G.pass_owned);
    int crossings = 0;
    float prev = 0;
    int64_t sample = 0;
    for (int k = 0; k < 320; k++, now_us += 10000) {
        if (k == 100) {
            device(next, 2);
            if (observe_open) check_lost();
            CHECK(G.play_open);
            play.state = IOQ_STREAM_RUNNING;
        }
        ioq_block in = {0}, out = {0};
        in.frames = 480;
        in.rate = 48000;
        in.channels = out.channels = 2;
        in.frame = k * 480;
        out.frames = play.period;
        out.rate = play.rate;
        out.frame = (k < 100 ? k : k - 100) * play.period;
        out.session = play.session;
        float x[960], y[960];
        for (int i = 0; i < 480; i++)
            x[2*i] = x[2*i+1] = (float)(0.4 * sin(6.283185307179586 * 440 * sample++ / 48000));
        capture_cb(NULL, x, &in);
        cb.fn(cb.user, y, &out);
        if (k == 100) {
            for (int i = 0; i < 2 * out.frames; i++) CHECK(y[i] == 0); /* no stale playback */
        }
        check_lost();
        publish();
        for (int i = 0; i < out.frames; i++) {
            if (k >= 120 && prev <= 0 && y[2*i] > 0) crossings++;
            prev = y[2*i];
        }
    }
    printf("%d -> %d Hz: published %d, tone %.1f Hz\n", initial, next, G.st.playback_rate, crossings / 2.0);
    CHECK(G.st.playback_rate == next && G.pass_owned->fs_out == next);
    CHECK(G.st.playback_period == play.period && G.st.playback_dev_min == play.period_min);
    CHECK(G.st.playback_stream_latency == play.stream_latency);
    CHECK(G.st.resyncs == 0 && G.st.underruns == 0);
    CHECK(crossings >= 879 && crossings <= 881); /* two seconds of 440 Hz, including a possible partial cycle */
    close_playback(SA_DEV_CLOSED, SA_OK);
}

int main(void) {
    mx_init(&G.lock);
    now_us = 100000;
    test_switch(48000, 44100, 0);
    test_switch(44100, 48000, 1);
    test_switch(48000, 48000, 0);
    return 0;
}
