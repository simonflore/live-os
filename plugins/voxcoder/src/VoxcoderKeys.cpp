// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 bokontep (Voxcoder engine, parameter table, programs)
// Copyright (C) 2026 Gigmeister (this shell: keys-played carrier for MPC Live OS)
//
// Voxcoder Keys: Voxcoder's vocoder engine as an instrument with an audio input.
// The audio input (the mic, routed by Live OS from the line in) is the modulator.
// The carrier is a small polyphonic synth played by MIDI notes (the keybed), fed
// into the engine's sidechain-carrier path. With Play = Voice it behaves like the
// stock Voxcoder effect: the internal carrier follows the voice's pitch.
//
// The stock MPC app gives instruments no audio input; this build is for Live OS.

#include "mpc_plugin.h"

#include <cmath>
#include <string>
#include <vector>

#include "VocoderDsp.h"
#include "VocoderPrograms.h"

namespace keys
{

constexpr int kVoices = 8;
constexpr int kMaxUnison = 3;
constexpr float kAttackS = 0.004f;
constexpr float kReleaseS = 0.15f;
constexpr float kBendSemis = 2.0f;

// One played note: up to three detuned PolyBLEP oscillators per side, a sub and
// a linear attack/release so notes start and stop without clicks.
struct Voice
{
    voxcoder::PolyBlepOsc oscL[kMaxUnison], oscR[kMaxUnison];
    voxcoder::TriangleOsc subL, subR;
    int note = -1;          // -1: free
    bool held = false;      // key down
    bool sustained = false; // key up while the pedal is down
    float level = 0.0f;     // envelope, 0..1
    unsigned age = 0;       // for stealing the oldest

    bool sounding() const { return note >= 0; }
};

// The keys-played carrier. Notes go in through noteOn/noteOff; render() writes
// one block of stereo carrier.
class Carrier
{
public:
    void prepare(double sampleRate)
    {
        sr_ = (float)sampleRate;
        for (auto& v : voices_)
        {
            for (int u = 0; u < kMaxUnison; ++u)
            {
                v.oscL[u].setSampleRate(sr_);
                v.oscR[u].setSampleRate(sr_);
            }
            v.subL.setSampleRate(sr_);
            v.subR.setSampleRate(sr_);
        }
        attackStep_ = 1.0f / (kAttackS * sr_);
        releaseStep_ = 1.0f / (kReleaseS * sr_);
        reset();
    }

    void reset()
    {
        for (auto& v : voices_)
        {
            v.note = -1;
            v.held = v.sustained = false;
            v.level = 0.0f;
        }
        pedal_ = false;
        bend_ = 0.0f;
        gain_ = 1.0f;
    }

    void noteOn(int note)
    {
        Voice* pick = nullptr;
        for (auto& v : voices_) // the same key again: retrigger its voice
            if (v.note == note) { pick = &v; break; }
        if (pick == nullptr)
            for (auto& v : voices_)
                if (!v.sounding()) { pick = &v; break; }
        if (pick == nullptr) // steal: the oldest released voice, else the oldest
        {
            for (auto& v : voices_)
                if (!v.held && !v.sustained && (pick == nullptr || v.age < pick->age)) pick = &v;
            if (pick == nullptr)
                for (auto& v : voices_)
                    if (pick == nullptr || v.age < pick->age) pick = &v;
        }
        if (pick->note != note)
        {
            // Spread the unison phases so detuned voices don't start in step.
            for (int u = 0; u < kMaxUnison; ++u)
            {
                pick->oscL[u].reset(0.13f * (float)u);
                pick->oscR[u].reset(0.29f * (float)u + 0.5f);
            }
            pick->level = 0.0f;
        }
        pick->note = note;
        pick->held = true;
        pick->sustained = false;
        pick->age = ++clock_;
    }

    void noteOff(int note)
    {
        for (auto& v : voices_)
            if (v.note == note && v.held)
            {
                v.held = false;
                v.sustained = pedal_;
            }
    }

    void pedal(bool down)
    {
        pedal_ = down;
        if (!down)
            for (auto& v : voices_) v.sustained = false;
    }

    void allOff()
    {
        for (auto& v : voices_) v.held = v.sustained = false;
        pedal_ = false;
    }

    void bend(int value14) { bend_ = (float)(value14 - 8192) / 8192.0f * kBendSemis; }

    int active() const
    {
        int n = 0;
        for (const auto& v : voices_) n += v.sounding() ? 1 : 0;
        return n;
    }

    // wave 0..3 (saw, square, pulse, noise), octave -2..2, detune cents, unison 1..3,
    // sub and noise 0..1.
    void render(float* outL, float* outR, int from, int to, int wave, int octave, float detuneCents,
                int unison, float sub, float noise)
    {
        if (from >= to || outL == nullptr || outR == nullptr)
            return;
        unison = unison < 1 ? 1 : (unison > kMaxUnison ? kMaxUnison : unison);
        float spreadL[kMaxUnison], spreadR[kMaxUnison];
        for (int u = 0; u < unison; ++u)
        {
            const float pos = (unison == 1) ? 0.0f : ((float)u / (float)(unison - 1)) * 2.0f - 1.0f;
            spreadL[u] = std::exp2(pos * detuneCents / 1200.0f);
            spreadR[u] = std::exp2(-pos * detuneCents / 1200.0f);
        }
        const float invUnison = 1.0f / std::sqrt((float)unison);
        // Louder chords stay near one voice's level: 1/sqrt(voices), smoothed.
        const int n = active();
        const float target = 1.0f / std::sqrt((float)(n > 0 ? n : 1));
        const float smooth = 1.0f - std::exp(-1.0f / (0.02f * sr_));

        for (int i = from; i < to; ++i)
        {
            outL[i] = 0.0f;
            outR[i] = 0.0f;
        }
        for (auto& v : voices_)
        {
            if (!v.sounding()) continue;
            const float hz = 440.0f * std::exp2(((float)v.note - 69.0f + bend_) / 12.0f + (float)octave);
            for (int u = 0; u < unison; ++u)
            {
                v.oscL[u].setFrequency(hz * spreadL[u]);
                v.oscR[u].setFrequency(hz * spreadR[u]);
            }
            v.subL.setFrequency(hz * 0.5f);
            v.subR.setFrequency(hz * 0.5f);
            const bool on = v.held || v.sustained;
            for (int i = from; i < to; ++i)
            {
                if (on)
                    v.level = (v.level + attackStep_ < 1.0f) ? v.level + attackStep_ : 1.0f;
                else
                    v.level -= releaseStep_;
                if (v.level <= 0.0f)
                {
                    v.level = 0.0f;
                    v.note = -1;
                    break;
                }
                float l = 0.0f, r = 0.0f;
                if (wave == 3)
                {
                    l = noise_.next();
                    r = noise_.next();
                }
                else
                {
                    for (int u = 0; u < unison; ++u)
                    {
                        l += v.oscL[u].process(wave, 0.25f);
                        r += v.oscR[u].process(wave, 0.25f);
                    }
                    l *= invUnison;
                    r *= invUnison;
                }
                if (sub > 0.001f)
                {
                    l += v.subL.process() * sub;
                    r += v.subR.process() * sub;
                }
                outL[i] += l * v.level;
                outR[i] += r * v.level;
            }
        }
        for (int i = from; i < to; ++i)
        {
            gain_ += smooth * (target - gain_);
            float l = outL[i] * gain_, r = outR[i] * gain_;
            if (noise > 0.001f && n > 0)
            {
                l += noise_.next() * noise * gain_;
                r += noise_.next() * noise * gain_;
            }
            outL[i] = l;
            outR[i] = r;
        }
    }

private:
    Voice voices_[kVoices];
    voxcoder::Noise noise_;
    float sr_ = 44100.0f;
    float attackStep_ = 0.0f, releaseStep_ = 0.0f;
    float bend_ = 0.0f;
    float gain_ = 1.0f;
    bool pedal_ = false;
    unsigned clock_ = 0;
};

} // namespace keys

class VoxcoderKeys : public mpc::Plugin
{
public:
    // Our parameters after Voxcoder's own table, so its programs keep their meaning.
    enum { kPlay = voxcoder::kNumParams, kTotalParams };

    static mpc::PluginInfo makeInfo()
    {
        mpc::PluginInfo info;
        info.name = "Voxcoder Keys";
        info.vendor = "bokontep / Live OS";
        info.uniqueId = MPC_FOURCC('L', 'v', 'V', 'k'); // must match plugin.json "uid"
        info.version = 100;
        info.isInstrument = true;  // takes MIDI: the keybed plays the carrier
        info.numInputs = 2;        // and audio: the mic, the modulator
        info.numOutputs = 2;
        info.tailSamples = 0;
        return info;
    }

    VoxcoderKeys() : mpc::Plugin(makeInfo())
    {
        for (int i = 0; i < voxcoder::kNumParams; ++i)
            addParam(makeParam(voxcoder::kParams[i]));
        addParam(mpc::choiceParam("play", "Play", { "Keys", "Voice" }, 0));

        for (int program = 0; program < voxcoder::kNumPrograms; ++program)
        {
            std::vector<float> values((size_t)kTotalParams);
            voxcoder::makeProgram(program, values.data());
            values[kPlay] = 0.0f; // every program is played from the keys here
            addProgram(voxcoder::kProgramNames[program], std::move(values));
        }
        setProgram(0);
    }

    void prepare(double sampleRate, int maxBlockSize) override
    {
        engine_.prepare(sampleRate, maxBlockSize);
        carrier_.prepare(sampleRate);
        sideL_.assign((size_t)(maxBlockSize > 0 ? maxBlockSize : 512), 0.0f);
        sideR_.assign(sideL_.size(), 0.0f);
        pushParams();
        engine_.reset();
    }

    void reset() override
    {
        engine_.reset();
        carrier_.reset();
    }

    void process(mpc::ProcessContext& ctx) override
    {
        const bool keysMode = pushParams();
        const int frames = ctx.numFrames;
        if (frames <= 0)
            return;
        if ((int)sideL_.size() < frames)
        {
            // Not expected (prepare gives the largest block); never allocate in the
            // audio thread, so play this block silent.
            if (ctx.outputs != nullptr)
            {
                for (int c = 0; c < ctx.numOutputs; ++c)
                {
                    if (ctx.outputs[c] != nullptr)
                        for (int i = 0; i < frames; ++i) ctx.outputs[c][i] = 0.0f;
                }
            }
            return;
        }

        const float* inL = (ctx.inputs != nullptr && ctx.numInputs > 0) ? ctx.inputs[0] : nullptr;
        const float* inR = (ctx.inputs != nullptr && ctx.numInputs > 1) ? ctx.inputs[1] : inL;
        float* outL = (ctx.outputs != nullptr && ctx.numOutputs > 0) ? ctx.outputs[0] : nullptr;
        float* outR = (ctx.outputs != nullptr && ctx.numOutputs > 1) ? ctx.outputs[1] : nullptr;

        if (keysMode)
        {
            // Render the carrier event by event, so notes start on their own frame.
            const int wave = (int)std::lround(get(voxcoder::kWave));
            const int octave = (int)std::lround(get(voxcoder::kOctave)) - 2;
            const float detune = get(voxcoder::kDetune);
            const int unison = 1 + (int)std::lround(get(voxcoder::kUnison));
            const float sub = get(voxcoder::kSub) * 0.01f;
            const float noise = get(voxcoder::kNoise) * 0.01f;
            int pos = 0;
            if (ctx.midi != nullptr)
            {
                for (int e = 0; e < ctx.numMidiEvents; ++e)
                {
                    const mpc::MidiEvent& ev = ctx.midi[e];
                    int at = ev.sampleOffset;
                    at = at < pos ? pos : (at > frames ? frames : at);
                    carrier_.render(sideL_.data(), sideR_.data(), pos, at, wave, octave, detune, unison, sub, noise);
                    pos = at;
                    handle(ev);
                }
            }
            carrier_.render(sideL_.data(), sideR_.data(), pos, frames, wave, octave, detune, unison, sub, noise);
            engine_.process(inL, inR, sideL_.data(), sideR_.data(), outL, outR, frames);
        }
        else
        {
            // Keep MIDI note/pedal state coherent without wasting CPU rendering the unused carrier.
            if (ctx.midi != nullptr)
            {
                for (int e = 0; e < ctx.numMidiEvents; ++e)
                    handle(ctx.midi[e]);
            }
            engine_.process(inL, inR, nullptr, nullptr, outL, outR, frames);
        }
    }

    bool formatValue(int index, float plainValue, std::string& out) override
    {
        if (index < 0 || index >= voxcoder::kNumParams)
            return false;
        out = voxcoder::formatPlainValue(index, plainValue);
        return true;
    }

private:
    // Hands the parameters to the engine. In Keys mode the engine takes the carrier
    // from its sidechain (ours) and doesn't track pitch. Returns whether Keys mode is on.
    bool pushParams()
    {
        for (int i = 0; i < voxcoder::kNumParams; ++i)
            values_[i] = get(i);
        const bool keysMode = get(kPlay) < 0.5f;
        if (keysMode)
        {
            values_[voxcoder::kCarrier] = 1.0f;
            values_[voxcoder::kFollow] = 0.0f;
            values_[voxcoder::kSub] = 0.0f;   // the carrier already has them
            values_[voxcoder::kNoise] = 0.0f;
        }
        else
        {
            values_[voxcoder::kCarrier] = 0.0f;
        }
        engine_.setParameters(values_);
        return keysMode;
    }

    void handle(const mpc::MidiEvent& ev)
    {
        const int status = ev.data[0] & 0xF0;
        const int d1 = ev.data[1] & 0x7F, d2 = ev.data[2] & 0x7F;
        if (status == 0x90 && d2 > 0) carrier_.noteOn(d1);
        else if (status == 0x80 || (status == 0x90 && d2 == 0)) carrier_.noteOff(d1);
        else if (status == 0xB0 && d1 == 64) carrier_.pedal(d2 >= 64);
        else if (status == 0xB0 && (d1 == 120 || d1 == 123)) carrier_.allOff();
        else if (status == 0xE0) carrier_.bend(d1 | (d2 << 7));
    }

    static mpc::Param makeParam(const voxcoder::ParamSpec& spec)
    {
        switch (spec.kind)
        {
            case voxcoder::ParamKind::Choice:
            {
                std::vector<std::string> choices;
                for (int i = 0; i < spec.numChoices; ++i) choices.emplace_back(spec.choices[i]);
                return mpc::choiceParam(spec.id, spec.name, std::move(choices), (int)std::lround(spec.def));
            }
            case voxcoder::ParamKind::Bool:
                return mpc::boolParam(spec.id, spec.name, spec.def >= 0.5f);
            case voxcoder::ParamKind::Float:
            default:
                if (spec.logarithmic)
                    return mpc::logParam(spec.id, spec.name, spec.min, spec.max, spec.def, spec.unit, spec.decimals);
                return mpc::floatParam(spec.id, spec.name, spec.min, spec.max, spec.def, spec.unit, spec.decimals,
                                       spec.skew);
        }
    }

    voxcoder::Engine engine_;
    keys::Carrier carrier_;
    std::vector<float> sideL_, sideR_;
    float values_[voxcoder::kNumParams] = {};
};

MPC_PLUGIN_ENTRY(VoxcoderKeys)
