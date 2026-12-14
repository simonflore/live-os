// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
// A small C interface to Signalsmith Stretch (cpp/signalsmith-stretch, MIT): stereo, planar.

#include <signalsmith-stretch.h>
#include <stddef.h>

struct live_stretch {
    signalsmith::stretch::SignalsmithStretch<float> s;
};

extern "C" {

live_stretch *live_stretch_new(float sample_rate, int cheaper) {
    auto h = new live_stretch;
    if (cheaper) {
        h->s.presetCheaper(2, sample_rate);
    } else {
        h->s.presetDefault(2, sample_rate);
    }
    return h;
}

void live_stretch_free(live_stretch *h) { delete h; }

void live_stretch_reset(live_stretch *h) { h->s.reset(); }

int live_stretch_input_latency(live_stretch *h) { return h->s.inputLatency(); }

int live_stretch_output_latency(live_stretch *h) { return h->s.outputLatency(); }

void live_stretch_seek(live_stretch *h, const float *l, const float *r, int n, double rate) {
    const float *in[2] = {l, r};
    h->s.seek(in, n, rate);
}

void live_stretch_process(live_stretch *h, const float *l, const float *r, int n_in, float *ol, float *or_, int n_out) {
    const float *in[2] = {l, r};
    float *out[2] = {ol, or_};
    h->s.process(in, n_in, out, n_out);
}

}
