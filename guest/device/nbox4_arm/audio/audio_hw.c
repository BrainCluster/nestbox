/*
 * audio.primary.nbox: Nestbox's audio HAL (card R6, docs/specs/audio.md).
 *
 * Modelled on the emulator's /dev/eac HAL (device/generic/goldfish/audio,
 * Apache 2.0), with one connection per stream instead of one device:
 * every stream opens /dev/nbpcm, which Nestbox's shim connects to the
 * supervisor, when it starts playing or recording, sends a header with its
 * direction and format, and closes it on standby. The supervisor then
 * knows when the guest records, and only then asks the phone's microphone.
 *
 * Output: 48000 Hz stereo, Nestbox's sound path. A small socket send buffer
 * makes write() block about as long as the sound takes to play, which
 * paces AudioFlinger's mixer. Input: 8000 to 48000 Hz, mono or stereo, as
 * the client asks (audio_policy.conf lists the rates), so AudioFlinger
 * needs no resampler; the phone records in that format.
 *
 * The wire format is nb-abi's devipc::pcm; the constants below must match.
 */

#define LOG_TAG "audio_hw_nbox"

#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdint.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#include <cutils/log.h>
#include <cutils/str_parms.h>

#include <hardware/audio.h>
#include <hardware/hardware.h>
#include <system/audio.h>

#define PCM_DEVICE "/dev/nbpcm"

/* Android 4.4's libc has no dprintf. */
static void nb_dprintf(int fd, const char *fmt, ...)
{
    char buf[256];
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(buf, sizeof(buf), fmt, ap);
    va_end(ap);
    if (n > 0) {
        ssize_t w = write(fd, buf, n < (int)sizeof(buf) ? n : (int)sizeof(buf) - 1);
        (void)w;
    }
}
/* devipc::pcm */
#define PCM_MAGIC 0x4350424eu /* "NBPC" */
#define PCM_DIR_OUT 0u
#define PCM_DIR_IN 1u
#define PCM_IN_PACKET_MAX 4096
#define PCM_OUT_SOCKET_BUFFER 8192

#define OUT_RATE 48000
#define OUT_FRAME 4 /* stereo, 16-bit */
/* About 21 ms: the mixer's period. */
#define OUT_BUFFER_SIZE 4096
/*
 * What the sound waits for after write(): the socket (about 43 ms), the
 * supervisor or the phone's AudioTrack (about 100 ms) and the phone's own
 * output. An estimate; AudioFlinger uses it for A/V sync.
 */
#define OUT_LATENCY_MS 160
/*
 * How far out_write may run ahead of real time: four periods (about 85 ms),
 * more than the phone takes at once (its deep-buffer output takes 40 ms).
 */
#define OUT_LEAD_FRAMES (4 * OUT_BUFFER_SIZE / OUT_FRAME)

#define IN_PERIOD_MS 20

struct pcm_open {
    uint32_t magic, dir, rate, channels;
};

struct nbox_audio_device {
    struct audio_hw_device device;
    pthread_mutex_t lock;
    struct nbox_stream_out *output;
    struct nbox_stream_in *input;
    bool mic_mute;
};

struct nbox_stream_out {
    struct audio_stream_out stream;
    struct nbox_audio_device *dev;
    pthread_mutex_t lock;
    audio_devices_t device;
    int fd; /* -1 in standby */
    uint64_t frames_written;
    /* The pacing clock (out_write): when it started, frames since. */
    int64_t clock_start_ns;
    uint64_t clock_frames;
    int clock_running;
};

struct nbox_stream_in {
    struct audio_stream_in stream;
    struct nbox_audio_device *dev;
    pthread_mutex_t lock;
    audio_devices_t device;
    uint32_t rate;
    audio_channel_mask_t mask;
    int fd; /* -1 in standby */
    uint64_t frames_read;
    /* The rest of the last packet: packets are read whole. */
    uint8_t staged[PCM_IN_PACKET_MAX];
    size_t staged_off, staged_len;
};

static const uint32_t in_rates[] = {8000, 11025, 16000, 22050, 24000, 32000, 44100, 48000};

/* Sleeps as long as `bytes` of sound last, when there is nowhere to send them. */
static void pace(size_t bytes, uint32_t rate, size_t frame)
{
    usleep((useconds_t)((uint64_t)(bytes / frame) * 1000000 / rate));
}

/* A connection for one stream, or -1. */
static int open_stream(uint32_t dir, uint32_t rate, uint32_t channels)
{
    struct pcm_open h = {PCM_MAGIC, dir, rate, channels};
    int fd = open(PCM_DEVICE, O_RDWR | O_CLOEXEC);
    if (fd < 0) {
        ALOGE("open %s: %s", PCM_DEVICE, strerror(errno));
        return -1;
    }
    if (dir == PCM_DIR_OUT) {
        int size = PCM_OUT_SOCKET_BUFFER;
        setsockopt(fd, SOL_SOCKET, SO_SNDBUF, &size, sizeof(size));
    }
    if (send(fd, &h, sizeof(h), MSG_NOSIGNAL) != (ssize_t)sizeof(h)) {
        ALOGE("stream header: %s", strerror(errno));
        close(fd);
        return -1;
    }
    return fd;
}

static size_t in_frame(audio_channel_mask_t mask)
{
    return popcount(mask) * 2;
}

static size_t in_period_bytes(uint32_t rate, audio_channel_mask_t mask)
{
    return rate * IN_PERIOD_MS / 1000 * in_frame(mask);
}

/* ---- output ---- */

static uint32_t out_get_sample_rate(const struct audio_stream *stream) { return OUT_RATE; }
static int out_set_sample_rate(struct audio_stream *stream, uint32_t rate) { return -ENOSYS; }
static size_t out_get_buffer_size(const struct audio_stream *stream) { return OUT_BUFFER_SIZE; }
static audio_channel_mask_t out_get_channels(const struct audio_stream *stream)
{
    return AUDIO_CHANNEL_OUT_STEREO;
}
static audio_format_t out_get_format(const struct audio_stream *stream) { return AUDIO_FORMAT_PCM_16_BIT; }
static int out_set_format(struct audio_stream *stream, audio_format_t format) { return -ENOSYS; }

static int out_standby(struct audio_stream *stream)
{
    struct nbox_stream_out *out = (struct nbox_stream_out *)stream;
    pthread_mutex_lock(&out->lock);
    if (out->fd >= 0) {
        close(out->fd);
        out->fd = -1;
    }
    out->clock_running = 0;
    pthread_mutex_unlock(&out->lock);
    return 0;
}

static int out_dump(const struct audio_stream *stream, int fd)
{
    struct nbox_stream_out *out = (struct nbox_stream_out *)stream;
    nb_dprintf(fd, "\tnbox output: device %08x, %s, %llu frames written\n", out->device,
            out->fd >= 0 ? "active" : "standby", (unsigned long long)out->frames_written);
    return 0;
}

static int set_routing(audio_devices_t *device, const char *kvpairs)
{
    struct str_parms *parms = str_parms_create_str(kvpairs);
    char value[32];
    int ret = str_parms_get_str(parms, AUDIO_PARAMETER_STREAM_ROUTING, value, sizeof(value));
    if (ret >= 0) {
        char *end;
        long val;
        errno = 0;
        val = strtol(value, &end, 10);
        if (errno == 0 && *end == '\0' && (int)val == val)
            *device = (int)val;
        else
            ret = -EINVAL;
    }
    str_parms_destroy(parms);
    return ret >= 0 ? 0 : ret;
}

static char *get_routing(audio_devices_t device, const char *keys)
{
    struct str_parms *query = str_parms_create_str(keys);
    struct str_parms *reply = str_parms_create();
    char value[256];
    char *str;
    if (str_parms_get_str(query, AUDIO_PARAMETER_STREAM_ROUTING, value, sizeof(value)) >= 0) {
        str_parms_add_int(reply, AUDIO_PARAMETER_STREAM_ROUTING, device);
        str = strdup(str_parms_to_str(reply));
    } else {
        str = strdup("");
    }
    str_parms_destroy(query);
    str_parms_destroy(reply);
    return str;
}

static int out_set_parameters(struct audio_stream *stream, const char *kvpairs)
{
    return set_routing(&((struct nbox_stream_out *)stream)->device, kvpairs);
}

static char *out_get_parameters(const struct audio_stream *stream, const char *keys)
{
    return get_routing(((const struct nbox_stream_out *)stream)->device, keys);
}

static uint32_t out_get_latency(const struct audio_stream_out *stream) { return OUT_LATENCY_MS; }

static int out_set_volume(struct audio_stream_out *stream, float left, float right) { return -ENOSYS; }

static int64_t now_ns(void)
{
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

/*
 * Returns from write() at the pace the sound plays, one period at a time,
 * as a sound card does. The phone's player takes the sound in bursts (40 ms
 * at a time on a deep-buffer output); passing its back-pressure on made the
 * guest's mixer run two periods back to back, and an app that refills its
 * track when half of it is free (Android 4.4's AudioTrack) then had too
 * little ready for the second: FMOD's music stuttered (Where's My Water).
 * Up to OUT_LEAD_FRAMES ahead of real time; a write that blocked or came
 * late moves the clock instead of being caught up with periods back to
 * back. With no supervisor it keeps the mixer's time the same way.
 */
static void out_keep_time(struct nbox_stream_out *out, size_t frames)
{
    int64_t now = now_ns();
    if (!out->clock_running) {
        out->clock_running = 1;
        out->clock_start_ns = now;
        out->clock_frames = 0;
    }
    out->clock_frames += frames;
    /* Whole minutes into the start time: the products below stay small. */
    while (out->clock_frames >= (uint64_t)OUT_RATE * 60 + OUT_LEAD_FRAMES) {
        out->clock_frames -= (uint64_t)OUT_RATE * 60;
        out->clock_start_ns += (int64_t)60 * 1000000000;
    }
    int64_t ahead = out->clock_frames > OUT_LEAD_FRAMES ? out->clock_frames - OUT_LEAD_FRAMES : 0;
    int64_t due = out->clock_start_ns + ahead * 1000000000 / OUT_RATE;
    int64_t period_ns = (int64_t)(OUT_BUFFER_SIZE / OUT_FRAME) * 1000000000 / OUT_RATE;
    if (now > due + period_ns) {
        /* Behind: start the clock again from here. */
        out->clock_start_ns = now - ahead * 1000000000 / OUT_RATE;
    } else if (now < due) {
        struct timespec t = {(time_t)((due - now) / 1000000000), (long)((due - now) % 1000000000)};
        nanosleep(&t, NULL);
    }
}

static ssize_t out_write(struct audio_stream_out *stream, const void *buffer, size_t bytes)
{
    struct nbox_stream_out *out = (struct nbox_stream_out *)stream;
    pthread_mutex_lock(&out->lock);
    if (out->fd < 0)
        out->fd = open_stream(PCM_DIR_OUT, OUT_RATE, 2);
    if (out->fd >= 0 && send(out->fd, buffer, bytes, MSG_NOSIGNAL) != (ssize_t)bytes) {
        ALOGW("output stream: %s", strerror(errno));
        close(out->fd);
        out->fd = -1;
    }
    out->frames_written += bytes / OUT_FRAME;
    pthread_mutex_unlock(&out->lock);
    out_keep_time(out, bytes / OUT_FRAME);
    return bytes;
}

/* Frames played: written minus what is still on its way. */
static uint64_t out_presented(const struct nbox_stream_out *out)
{
    uint64_t pending = (uint64_t)OUT_RATE * OUT_LATENCY_MS / 1000;
    return out->frames_written > pending ? out->frames_written - pending : 0;
}

static int out_get_render_position(const struct audio_stream_out *stream, uint32_t *dsp_frames)
{
    struct nbox_stream_out *out = (struct nbox_stream_out *)stream;
    pthread_mutex_lock(&out->lock);
    *dsp_frames = (uint32_t)out_presented(out);
    pthread_mutex_unlock(&out->lock);
    return 0;
}

/* No get_presentation_position: Android 4.4's HAL interface does not have it. */

static int out_add_audio_effect(const struct audio_stream *stream, effect_handle_t effect) { return 0; }
static int out_remove_audio_effect(const struct audio_stream *stream, effect_handle_t effect) { return 0; }

static int out_get_next_write_timestamp(const struct audio_stream_out *stream, int64_t *timestamp)
{
    return -ENOSYS;
}

/* ---- input ---- */

static uint32_t in_get_sample_rate(const struct audio_stream *stream)
{
    return ((const struct nbox_stream_in *)stream)->rate;
}
static int in_set_sample_rate(struct audio_stream *stream, uint32_t rate) { return -ENOSYS; }
static size_t in_get_buffer_size(const struct audio_stream *stream)
{
    const struct nbox_stream_in *in = (const struct nbox_stream_in *)stream;
    return in_period_bytes(in->rate, in->mask);
}
static audio_channel_mask_t in_get_channels(const struct audio_stream *stream)
{
    return ((const struct nbox_stream_in *)stream)->mask;
}
static audio_format_t in_get_format(const struct audio_stream *stream) { return AUDIO_FORMAT_PCM_16_BIT; }
static int in_set_format(struct audio_stream *stream, audio_format_t format) { return -ENOSYS; }

static int in_standby(struct audio_stream *stream)
{
    struct nbox_stream_in *in = (struct nbox_stream_in *)stream;
    pthread_mutex_lock(&in->lock);
    if (in->fd >= 0) {
        close(in->fd);
        in->fd = -1;
    }
    in->staged_off = in->staged_len = 0;
    pthread_mutex_unlock(&in->lock);
    return 0;
}

static int in_dump(const struct audio_stream *stream, int fd)
{
    struct nbox_stream_in *in = (struct nbox_stream_in *)stream;
    nb_dprintf(fd, "\tnbox input: %u Hz, %u channels, device %08x, %s, %llu frames read\n", in->rate,
            popcount(in->mask), in->device,
            in->fd >= 0 ? "active" : "standby", (unsigned long long)in->frames_read);
    return 0;
}

static int in_set_parameters(struct audio_stream *stream, const char *kvpairs)
{
    return set_routing(&((struct nbox_stream_in *)stream)->device, kvpairs);
}

static char *in_get_parameters(const struct audio_stream *stream, const char *keys)
{
    return get_routing(((const struct nbox_stream_in *)stream)->device, keys);
}

static int in_set_gain(struct audio_stream_in *stream, float gain) { return 0; }

static ssize_t in_read(struct audio_stream_in *stream, void *buffer, size_t bytes)
{
    struct nbox_stream_in *in = (struct nbox_stream_in *)stream;
    uint8_t *dst = buffer;
    size_t done = 0;
    size_t frame = in_frame(in->mask);
    pthread_mutex_lock(&in->lock);
    if (in->fd < 0)
        in->fd = open_stream(PCM_DIR_IN, in->rate, popcount(in->mask));
    while (done < bytes && in->fd >= 0) {
        if (in->staged_off == in->staged_len) {
            ssize_t n = recv(in->fd, in->staged, sizeof(in->staged), 0);
            if (n < 0 && errno == EINTR)
                continue;
            if (n <= 0) {
                ALOGW("input stream: %s", n < 0 ? strerror(errno) : "closed");
                close(in->fd);
                in->fd = -1;
                break;
            }
            in->staged_off = 0;
            in->staged_len = (size_t)n;
        }
        size_t k = in->staged_len - in->staged_off;
        if (k > bytes - done)
            k = bytes - done;
        memcpy(dst + done, in->staged + in->staged_off, k);
        in->staged_off += k;
        done += k;
    }
    in->frames_read += bytes / frame;
    pthread_mutex_unlock(&in->lock);
    if (done < bytes) {
        /* No supervisor: silence, in real time. */
        memset(dst + done, 0, bytes - done);
        pace(bytes - done, in->rate, frame);
    }
    pthread_mutex_lock(&in->dev->lock);
    bool mute = in->dev->mic_mute;
    pthread_mutex_unlock(&in->dev->lock);
    if (mute)
        memset(buffer, 0, bytes);
    return bytes;
}

static uint32_t in_get_input_frames_lost(struct audio_stream_in *stream) { return 0; }

/* No get_capture_position: Android 4.4's and 5's HAL interface does not have it. */

static int in_add_audio_effect(const struct audio_stream *stream, effect_handle_t effect) { return 0; }
static int in_remove_audio_effect(const struct audio_stream *stream, effect_handle_t effect) { return 0; }

/* ---- device ---- */

static int adev_open_output_stream(struct audio_hw_device *dev, audio_io_handle_t handle,
                                   audio_devices_t devices, audio_output_flags_t flags,
                                   struct audio_config *config, struct audio_stream_out **stream_out)
{
    struct nbox_audio_device *adev = (struct nbox_audio_device *)dev;
    struct nbox_stream_out *out;
    int ret = 0;

    pthread_mutex_lock(&adev->lock);
    if (adev->output != NULL) {
        ret = -ENOSYS;
        goto done;
    }
    /* Android 4.4 does not ask again with the format a HAL proposes: its
     * policy asks for 44100 Hz (its default, the configuration file's rate
     * is not passed on), and the stream is opened with Nestbox's format
     * instead, which AudioFlinger reads back from the stream. */
    if (config->format != AUDIO_FORMAT_PCM_16_BIT || config->channel_mask != AUDIO_CHANNEL_OUT_STEREO ||
        config->sample_rate != OUT_RATE) {
        ALOGI("output stream format %d, channel mask %04x, rate %u: opened as 16-bit stereo %u Hz",
              config->format, config->channel_mask, config->sample_rate, OUT_RATE);
        config->format = AUDIO_FORMAT_PCM_16_BIT;
        config->channel_mask = AUDIO_CHANNEL_OUT_STEREO;
        config->sample_rate = OUT_RATE;
    }
    out = calloc(1, sizeof(*out));
    if (out == NULL) {
        ret = -ENOMEM;
        goto done;
    }
    out->stream.common.get_sample_rate = out_get_sample_rate;
    out->stream.common.set_sample_rate = out_set_sample_rate;
    out->stream.common.get_buffer_size = out_get_buffer_size;
    out->stream.common.get_channels = out_get_channels;
    out->stream.common.get_format = out_get_format;
    out->stream.common.set_format = out_set_format;
    out->stream.common.standby = out_standby;
    out->stream.common.dump = out_dump;
    out->stream.common.set_parameters = out_set_parameters;
    out->stream.common.get_parameters = out_get_parameters;
    out->stream.common.add_audio_effect = out_add_audio_effect;
    out->stream.common.remove_audio_effect = out_remove_audio_effect;
    out->stream.get_latency = out_get_latency;
    out->stream.set_volume = out_set_volume;
    out->stream.write = out_write;
    out->stream.get_render_position = out_get_render_position;
    out->stream.get_next_write_timestamp = out_get_next_write_timestamp;
    pthread_mutex_init(&out->lock, NULL);
    out->dev = adev;
    out->device = devices;
    out->fd = -1;
    adev->output = out;
    *stream_out = &out->stream;
done:
    pthread_mutex_unlock(&adev->lock);
    return ret;
}

static void adev_close_output_stream(struct audio_hw_device *dev, struct audio_stream_out *stream)
{
    struct nbox_audio_device *adev = (struct nbox_audio_device *)dev;
    pthread_mutex_lock(&adev->lock);
    if (adev->output != NULL && stream == &adev->output->stream) {
        out_standby(&stream->common);
        pthread_mutex_destroy(&adev->output->lock);
        free(adev->output);
        adev->output = NULL;
    }
    pthread_mutex_unlock(&adev->lock);
}

static bool in_rate_supported(uint32_t rate)
{
    for (size_t i = 0; i < sizeof(in_rates) / sizeof(in_rates[0]); i++)
        if (in_rates[i] == rate)
            return true;
    return false;
}

/* The supported input format nearest to `config`, written into it. */
static void in_nearest(struct audio_config *config)
{
    uint32_t best = in_rates[0];
    for (size_t i = 0; i < sizeof(in_rates) / sizeof(in_rates[0]); i++)
        if (in_rates[i] <= config->sample_rate)
            best = in_rates[i];
    config->sample_rate = best;
    config->format = AUDIO_FORMAT_PCM_16_BIT;
    if (config->channel_mask != AUDIO_CHANNEL_IN_STEREO)
        config->channel_mask = AUDIO_CHANNEL_IN_MONO;
}

static bool in_supported(const struct audio_config *config)
{
    return config->format == AUDIO_FORMAT_PCM_16_BIT && in_rate_supported(config->sample_rate) &&
           (config->channel_mask == AUDIO_CHANNEL_IN_MONO || config->channel_mask == AUDIO_CHANNEL_IN_STEREO);
}

static size_t adev_get_input_buffer_size(const struct audio_hw_device *dev, const struct audio_config *config)
{
    if (!in_supported(config))
        return 0;
    return in_period_bytes(config->sample_rate, config->channel_mask);
}

static int adev_open_input_stream(struct audio_hw_device *dev, audio_io_handle_t handle,
                                  audio_devices_t devices, struct audio_config *config,
                                  struct audio_stream_in **stream_in)
{
    struct nbox_audio_device *adev = (struct nbox_audio_device *)dev;
    struct nbox_stream_in *in;
    int ret = 0;

    pthread_mutex_lock(&adev->lock);
    if (adev->input != NULL) {
        ret = -ENOSYS;
        goto done;
    }
    if (!in_supported(config)) {
        ALOGW("input stream format %d, channel mask %04x, rate %u: not supported", config->format,
              config->channel_mask, config->sample_rate);
        in_nearest(config);
        ret = -EINVAL;
        goto done;
    }
    in = calloc(1, sizeof(*in));
    if (in == NULL) {
        ret = -ENOMEM;
        goto done;
    }
    in->stream.common.get_sample_rate = in_get_sample_rate;
    in->stream.common.set_sample_rate = in_set_sample_rate;
    in->stream.common.get_buffer_size = in_get_buffer_size;
    in->stream.common.get_channels = in_get_channels;
    in->stream.common.get_format = in_get_format;
    in->stream.common.set_format = in_set_format;
    in->stream.common.standby = in_standby;
    in->stream.common.dump = in_dump;
    in->stream.common.set_parameters = in_set_parameters;
    in->stream.common.get_parameters = in_get_parameters;
    in->stream.common.add_audio_effect = in_add_audio_effect;
    in->stream.common.remove_audio_effect = in_remove_audio_effect;
    in->stream.set_gain = in_set_gain;
    in->stream.read = in_read;
    in->stream.get_input_frames_lost = in_get_input_frames_lost;
    pthread_mutex_init(&in->lock, NULL);
    in->dev = adev;
    in->device = devices;
    in->rate = config->sample_rate;
    in->mask = config->channel_mask;
    in->fd = -1;
    adev->input = in;
    *stream_in = &in->stream;
done:
    pthread_mutex_unlock(&adev->lock);
    return ret;
}

static void adev_close_input_stream(struct audio_hw_device *dev, struct audio_stream_in *stream)
{
    struct nbox_audio_device *adev = (struct nbox_audio_device *)dev;
    pthread_mutex_lock(&adev->lock);
    if (adev->input != NULL && stream == &adev->input->stream) {
        in_standby(&stream->common);
        pthread_mutex_destroy(&adev->input->lock);
        free(adev->input);
        adev->input = NULL;
    }
    pthread_mutex_unlock(&adev->lock);
}

static int adev_set_parameters(struct audio_hw_device *dev, const char *kvpairs) { return 0; }
static char *adev_get_parameters(const struct audio_hw_device *dev, const char *keys) { return strdup(""); }
static int adev_init_check(const struct audio_hw_device *dev) { return 0; }
static int adev_set_voice_volume(struct audio_hw_device *dev, float volume) { return 0; }
static int adev_set_master_volume(struct audio_hw_device *dev, float volume) { return -ENOSYS; }
static int adev_get_master_volume(struct audio_hw_device *dev, float *volume) { return -ENOSYS; }
static int adev_set_master_mute(struct audio_hw_device *dev, bool muted) { return -ENOSYS; }
static int adev_get_master_mute(struct audio_hw_device *dev, bool *muted) { return -ENOSYS; }
static int adev_set_mode(struct audio_hw_device *dev, audio_mode_t mode) { return 0; }

static int adev_set_mic_mute(struct audio_hw_device *dev, bool state)
{
    struct nbox_audio_device *adev = (struct nbox_audio_device *)dev;
    pthread_mutex_lock(&adev->lock);
    adev->mic_mute = state;
    pthread_mutex_unlock(&adev->lock);
    return 0;
}

static int adev_get_mic_mute(const struct audio_hw_device *dev, bool *state)
{
    struct nbox_audio_device *adev = (struct nbox_audio_device *)dev;
    pthread_mutex_lock(&adev->lock);
    *state = adev->mic_mute;
    pthread_mutex_unlock(&adev->lock);
    return 0;
}

static int adev_dump(const audio_hw_device_t *dev, int fd)
{
    struct nbox_audio_device *adev = (struct nbox_audio_device *)dev;
    nb_dprintf(fd, "\nnbox audio: mic %s\n", adev->mic_mute ? "muted" : "on");
    if (adev->output != NULL)
        out_dump(&adev->output->stream.common, fd);
    if (adev->input != NULL)
        in_dump(&adev->input->stream.common, fd);
    return 0;
}

static int adev_close(hw_device_t *dev)
{
    struct nbox_audio_device *adev = (struct nbox_audio_device *)dev;
    if (adev->output != NULL)
        adev_close_output_stream(&adev->device, &adev->output->stream);
    if (adev->input != NULL)
        adev_close_input_stream(&adev->device, &adev->input->stream);
    pthread_mutex_destroy(&adev->lock);
    free(dev);
    return 0;
}

static int adev_open(const hw_module_t *module, const char *name, hw_device_t **device)
{
    struct nbox_audio_device *adev;

    if (strcmp(name, AUDIO_HARDWARE_INTERFACE) != 0)
        return -EINVAL;
    adev = calloc(1, sizeof(*adev));
    if (adev == NULL)
        return -ENOMEM;
    pthread_mutex_init(&adev->lock, NULL);
    adev->device.common.tag = HARDWARE_DEVICE_TAG;
    adev->device.common.version = AUDIO_DEVICE_API_VERSION_2_0;
    adev->device.common.module = (struct hw_module_t *)module;
    adev->device.common.close = adev_close;
    adev->device.init_check = adev_init_check;
    adev->device.set_voice_volume = adev_set_voice_volume;
    adev->device.set_master_volume = adev_set_master_volume;
    adev->device.get_master_volume = adev_get_master_volume;
    adev->device.set_master_mute = adev_set_master_mute;
    adev->device.get_master_mute = adev_get_master_mute;
    adev->device.set_mode = adev_set_mode;
    adev->device.set_mic_mute = adev_set_mic_mute;
    adev->device.get_mic_mute = adev_get_mic_mute;
    adev->device.set_parameters = adev_set_parameters;
    adev->device.get_parameters = adev_get_parameters;
    adev->device.get_input_buffer_size = adev_get_input_buffer_size;
    adev->device.open_output_stream = adev_open_output_stream;
    adev->device.close_output_stream = adev_close_output_stream;
    adev->device.open_input_stream = adev_open_input_stream;
    adev->device.close_input_stream = adev_close_input_stream;
    adev->device.dump = adev_dump;
    *device = &adev->device.common;
    return 0;
}

static struct hw_module_methods_t hal_module_methods = {
    .open = adev_open,
};

struct audio_module HAL_MODULE_INFO_SYM = {
    .common =
        {
            .tag = HARDWARE_MODULE_TAG,
            .module_api_version = AUDIO_MODULE_API_VERSION_0_1,
            .hal_api_version = HARDWARE_HAL_API_VERSION,
            .id = AUDIO_HARDWARE_MODULE_ID,
            .name = "Nestbox audio HAL",
            .author = "Nestbox",
            .methods = &hal_module_methods,
        },
};
