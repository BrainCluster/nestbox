/*
 * Nestbox's sensors HAL (card D5, docs/specs/sensors.md): the phone's
 * accelerometer, gyroscope and magnetometer, which the supervisor serves on
 * the emulator's `qemud:sensors` pipe service, in the emulator's text
 * protocol.
 *
 * The emulator's HAL up to Android 7.1 has no gyroscope and claims ranges
 * of the emulator's virtual sensors (an accelerometer of 2.8 m/s^2), which
 * games that scale by the range get wrong. This one numbers its sensors as
 * Android 9's emulator HAL does (acceleration 0, gyroscope 1, magnetic
 * field 2: the bits of the mask it asks for with `list-sensors:gyro`),
 * takes each reading's time from `guest-sync:<ns>` (the phone's
 * CLOCK_BOOTTIME, which the guest shares), and is a version 1.1
 * (Android 4.4) or 1.3 HAL with batch and flush.
 *
 * One pipe connection carries the commands and the readings. Readings come
 * as `<name>:<x>:<y>:<z>`, then `guest-sync:<ns>`, then `sync:<us>`, which
 * ends the reading.
 */
#define LOG_TAG "NestboxSensors"

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include <cutils/log.h>
#include <hardware/qemud.h>
#include <hardware/sensors.h>

#define SERVICE "sensors"

#define ID_ACCEL 0
#define ID_GYRO 1
#define ID_MAG 2
#define NUM_SENSORS 3

#ifdef SENSORS_DEVICE_API_VERSION_1_3
#define HAL_VERSION SENSORS_DEVICE_API_VERSION_1_3
#else
#define HAL_VERSION SENSORS_DEVICE_API_VERSION_1_1
#endif

/* 200 Hz: the most the phone gives an app without
 * HIGH_SAMPLING_RATE_SENSORS (Android 12 and later). */
#define MIN_DELAY_US 5000
#define MAX_DELAY_US 500000

/* Names in `set:` commands and in readings. */
static const char* const kSetName[NUM_SENSORS] = {"acceleration", "gyroscope", "magnetic-field"};
static const char* const kEventName[NUM_SENSORS] = {"acceleration", "gyroscope", "magnetic"};
static const int kType[NUM_SENSORS] = {
    SENSOR_TYPE_ACCELEROMETER, SENSOR_TYPE_GYROSCOPE, SENSOR_TYPE_MAGNETIC_FIELD,
};

/* Ranges of a common phone's parts: 16 g, 2000 degrees/s, the AK09918's
 * 4912 uT. Apps read them from Sensor.getMaximumRange(). */
static const struct sensor_t kSensors[NUM_SENSORS] = {
    {
        .name = "Nestbox 3-axis Accelerometer",
        .vendor = "Nestbox",
        .version = 1,
        .handle = ID_ACCEL,
        .type = SENSOR_TYPE_ACCELEROMETER,
        .maxRange = 156.9064f,
        .resolution = 0.0047884f,
        .power = 0.2f,
        .minDelay = MIN_DELAY_US,
#ifdef SENSOR_STRING_TYPE_ACCELEROMETER
        .stringType = SENSOR_STRING_TYPE_ACCELEROMETER,
        .maxDelay = MAX_DELAY_US,
        .flags = SENSOR_FLAG_CONTINUOUS_MODE,
#endif
    },
    {
        .name = "Nestbox 3-axis Gyroscope",
        .vendor = "Nestbox",
        .version = 1,
        .handle = ID_GYRO,
        .type = SENSOR_TYPE_GYROSCOPE,
        .maxRange = 34.906586f,
        .resolution = 0.0010652f,
        .power = 0.5f,
        .minDelay = MIN_DELAY_US,
#ifdef SENSOR_STRING_TYPE_GYROSCOPE
        .stringType = SENSOR_STRING_TYPE_GYROSCOPE,
        .maxDelay = MAX_DELAY_US,
        .flags = SENSOR_FLAG_CONTINUOUS_MODE,
#endif
    },
    {
        .name = "Nestbox 3-axis Magnetic field sensor",
        .vendor = "Nestbox",
        .version = 1,
        .handle = ID_MAG,
        .type = SENSOR_TYPE_MAGNETIC_FIELD,
        .maxRange = 4912.0f,
        .resolution = 0.15f,
        .power = 0.6f,
        .minDelay = 10000,
#ifdef SENSOR_STRING_TYPE_MAGNETIC_FIELD
        .stringType = SENSOR_STRING_TYPE_MAGNETIC_FIELD,
        .maxDelay = MAX_DELAY_US,
        .flags = SENSOR_FLAG_CONTINUOUS_MODE,
#endif
    },
};

typedef struct {
    sensors_poll_device_1_t device; /* first: the framework casts */
    pthread_mutex_t lock;
    int fd;          /* the pipe connection */
    int wake[2];     /* poll() wakes up for flush events */
    uint32_t active; /* bits of enabled sensors */
    int64_t period_ns[NUM_SENSORS];
    int delay_ms;    /* the last set-delay sent */
    uint32_t flushes[NUM_SENSORS]; /* flush-complete events owed */
    /* The reading being received. */
    int kind;
    float v[3];
    int64_t time_ns;
} Device;

static struct sensor_t sList[NUM_SENSORS];
static int sCount = -1;

static int64_t clock_ns(clockid_t c) {
    struct timespec ts;
    clock_gettime(c, &ts);
    return (int64_t)ts.tv_sec * 1000000000LL + ts.tv_nsec;
}

/* A reading's timestamp is on the clock of SystemClock.elapsedRealtimeNanos,
 * which apps compare it with. Android 5.0 and later (HAL 1.3): CLOCK_BOOTTIME,
 * the clock of guest-sync. Android 4.4's libutils reads /dev/alarm and
 * otherwise CLOCK_MONOTONIC (its CLOCK_BOOTTIME read is disabled,
 * b/7100774), and Nestbox has no /dev/alarm: there the time is moved back
 * by what the two clocks differ, the phone's time asleep. */
#ifdef SENSORS_DEVICE_API_VERSION_1_3
#define ELAPSED_CLOCK CLOCK_BOOTTIME
#else
#define ELAPSED_CLOCK CLOCK_MONOTONIC
#endif

static int64_t now_ns(void) {
    return clock_ns(ELAPSED_CLOCK);
}

/* guest-sync's time (CLOCK_BOOTTIME) on ELAPSED_CLOCK. */
static int64_t from_boottime(int64_t t) {
    if (ELAPSED_CLOCK == CLOCK_BOOTTIME) return t;
    int64_t mono = clock_ns(CLOCK_MONOTONIC);
    int64_t boot = clock_ns(CLOCK_BOOTTIME);
    return t - (boot - mono);
}

/* With the lock held. */
static int send_command(Device* d, const char* cmd) {
    if (d->fd < 0) return -EIO;
    if (qemud_channel_send(d->fd, cmd, -1) < 0) {
        ALOGE("sending '%s': %s", cmd, strerror(errno));
        return -EIO;
    }
    return 0;
}

/* The fastest rate any enabled sensor wants; with the lock held. */
static int update_delay(Device* d) {
    int64_t ns = 0;
    for (int i = 0; i < NUM_SENSORS; i++) {
        if ((d->active & (1u << i)) && (ns == 0 || d->period_ns[i] < ns)) ns = d->period_ns[i];
    }
    if (ns == 0) return 0;
    int ms = (int)(ns / 1000000);
    if (ms < MIN_DELAY_US / 1000) ms = MIN_DELAY_US / 1000;
    if (ms > MAX_DELAY_US / 1000) ms = MAX_DELAY_US / 1000;
    if (ms == d->delay_ms) return 0;
    char cmd[32];
    snprintf(cmd, sizeof cmd, "set-delay:%d", ms);
    d->delay_ms = ms;
    return send_command(d, cmd);
}

static int dev_activate(struct sensors_poll_device_t* dev, int handle, int enabled) {
    Device* d = (Device*)dev;
    if (handle < 0 || handle >= NUM_SENSORS) return -EINVAL;
    pthread_mutex_lock(&d->lock);
    uint32_t bit = 1u << handle;
    int r = 0;
    if (!!(d->active & bit) != !!enabled) {
        char cmd[48];
        snprintf(cmd, sizeof cmd, "set:%s:%d", kSetName[handle], enabled ? 1 : 0);
        r = send_command(d, cmd);
        if (r == 0) {
            d->active = enabled ? d->active | bit : d->active & ~bit;
            r = update_delay(d);
        }
    }
    pthread_mutex_unlock(&d->lock);
    return r;
}

static int dev_set_delay(struct sensors_poll_device_t* dev, int handle, int64_t ns) {
    Device* d = (Device*)dev;
    if (handle < 0 || handle >= NUM_SENSORS) return -EINVAL;
    pthread_mutex_lock(&d->lock);
    d->period_ns[handle] = ns;
    int r = update_delay(d);
    pthread_mutex_unlock(&d->lock);
    return r;
}

static int dev_batch(struct sensors_poll_device_1* dev, int handle, int flags, int64_t period_ns,
                     int64_t timeout) {
    (void)flags;
    (void)timeout; /* no FIFO: every reading is reported at once */
    return dev_set_delay((struct sensors_poll_device_t*)dev, handle, period_ns);
}

static int dev_flush(struct sensors_poll_device_1* dev, int handle) {
    Device* d = (Device*)dev;
    if (handle < 0 || handle >= NUM_SENSORS) return -EINVAL;
    pthread_mutex_lock(&d->lock);
    d->flushes[handle]++;
    pthread_mutex_unlock(&d->lock);
    char b = 1;
    if (write(d->wake[1], &b, 1) < 0) { /* full: a wake-up is pending anyway */ }
    return 0;
}

/* Flush-complete events owed, into data; with the lock held. */
static int take_flushes(Device* d, sensors_event_t* data, int count) {
    int n = 0;
    for (int i = 0; i < NUM_SENSORS && n < count; i++) {
        while (d->flushes[i] > 0 && n < count) {
            d->flushes[i]--;
            sensors_event_t* e = &data[n++];
            memset(e, 0, sizeof *e);
            e->version = META_DATA_VERSION;
            e->type = SENSOR_TYPE_META_DATA;
            e->sensor = 0;
            e->timestamp = 0;
            e->meta_data.what = META_DATA_FLUSH_COMPLETE;
            e->meta_data.sensor = i;
        }
    }
    return n;
}

/* One message from the pipe; true when it completed a reading of an
 * enabled sensor, which is then in *e. */
static int handle_message(Device* d, const char* m, sensors_event_t* e) {
    float x, y, z;
    long long t;
    for (int i = 0; i < NUM_SENSORS; i++) {
        size_t len = strlen(kEventName[i]);
        if (strncmp(m, kEventName[i], len) == 0 && m[len] == ':' &&
            sscanf(m + len + 1, "%g:%g:%g", &x, &y, &z) == 3) {
            d->kind = i;
            d->v[0] = x;
            d->v[1] = y;
            d->v[2] = z;
            d->time_ns = 0;
            return 0;
        }
    }
    if (sscanf(m, "guest-sync:%lld", &t) == 1) {
        d->time_ns = from_boottime(t);
        return 0;
    }
    if (strncmp(m, "sync:", 5) != 0 || d->kind < 0) return 0;
    int kind = d->kind;
    d->kind = -1;
    if (!(d->active & (1u << kind))) return 0;
    memset(e, 0, sizeof *e);
    e->version = sizeof *e;
    e->sensor = kind;
    e->type = kType[kind];
    /* Never from the future: the framework drops such readings. */
    int64_t now = now_ns();
    e->timestamp = d->time_ns > 0 && d->time_ns <= now ? d->time_ns : now;
    e->acceleration.x = d->v[0];
    e->acceleration.y = d->v[1];
    e->acceleration.z = d->v[2];
    e->acceleration.status = SENSOR_STATUS_ACCURACY_HIGH;
    return 1;
}

static int dev_poll(struct sensors_poll_device_t* dev, sensors_event_t* data, int count) {
    Device* d = (Device*)dev;
    if (count <= 0) return -EINVAL;
    for (;;) {
        pthread_mutex_lock(&d->lock);
        int n = take_flushes(d, data, count);
        pthread_mutex_unlock(&d->lock);
        if (n > 0) return n;
        struct pollfd p[2] = {{d->fd, POLLIN, 0}, {d->wake[0], POLLIN, 0}};
        if (poll(p, 2, -1) < 0) {
            if (errno == EINTR) continue;
            return -errno;
        }
        if (p[1].revents & POLLIN) {
            char b[16];
            while (read(d->wake[0], b, sizeof b) > 0) {}
        }
        if (p[0].revents & (POLLHUP | POLLERR)) {
            ALOGE("the sensors service closed");
            /* Nothing more will come; keep the framework's thread from
             * spinning. */
            sleep(1);
            continue;
        }
        if (!(p[0].revents & POLLIN)) continue;
        /* Everything that has arrived, as long as there is room. */
        n = 0;
        while (n < count) {
            char m[256];
            int len = qemud_channel_recv(d->fd, m, sizeof m - 1);
            if (len < 0) {
                ALOGE("reading: %s", strerror(errno));
                sleep(1);
                break;
            }
            m[len] = 0;
            pthread_mutex_lock(&d->lock);
            n += handle_message(d, m, &data[n]);
            pthread_mutex_unlock(&d->lock);
            struct pollfd more = {d->fd, POLLIN, 0};
            if (poll(&more, 1, 0) <= 0) break;
        }
        if (n > 0) return n;
    }
}

static int dev_close(struct hw_device_t* dev) {
    Device* d = (Device*)dev;
    if (d->fd >= 0) close(d->fd);
    close(d->wake[0]);
    close(d->wake[1]);
    pthread_mutex_destroy(&d->lock);
    free(d);
    return 0;
}

/* The sensors the supervisor has: its mask in this HAL's numbering, which
 * `list-sensors:gyro` asks for (a plain `list-sensors` is answered in the
 * numbering of the emulator HAL of the ROM's Android version). */
static int get_sensors_list(struct sensors_module_t* module, struct sensor_t const** list) {
    (void)module;
    if (sCount < 0) {
        int mask = 0;
        int fd = qemud_channel_open(SERVICE);
        if (fd >= 0) {
            char b[16];
            int len = -1;
            if (qemud_channel_send(fd, "list-sensors:gyro", -1) >= 0) len = qemud_channel_recv(fd, b, sizeof b - 1);
            if (len > 0) {
                b[len] = 0;
                mask = atoi(b);
            }
            close(fd);
        } else {
            ALOGE("no sensors service");
        }
        sCount = 0;
        for (int i = 0; i < NUM_SENSORS; i++) {
            if (mask & (1 << i)) sList[sCount++] = kSensors[i];
        }
        ALOGI("%d sensors (mask %d)", sCount, mask);
    }
    *list = sList;
    return sCount;
}

static int open_sensors(const struct hw_module_t* module, const char* name, struct hw_device_t** device) {
    if (strcmp(name, SENSORS_HARDWARE_POLL) != 0) return -EINVAL;
    Device* d = calloc(1, sizeof *d);
    if (d == NULL) return -ENOMEM;
    d->fd = qemud_channel_open(SERVICE);
    if (d->fd < 0) {
        ALOGE("no sensors service");
        free(d);
        return -EIO;
    }
    if (pipe(d->wake) != 0) {
        close(d->fd);
        free(d);
        return -errno;
    }
    fcntl(d->wake[0], F_SETFL, O_NONBLOCK);
    fcntl(d->wake[1], F_SETFL, O_NONBLOCK);
    pthread_mutex_init(&d->lock, NULL);
    d->kind = -1;
    for (int i = 0; i < NUM_SENSORS; i++) d->period_ns[i] = 200000000LL;
    d->device.common.tag = HARDWARE_DEVICE_TAG;
    d->device.common.version = HAL_VERSION;
    d->device.common.module = (struct hw_module_t*)module;
    d->device.common.close = dev_close;
    d->device.activate = dev_activate;
    d->device.setDelay = dev_set_delay;
    d->device.poll = dev_poll;
    d->device.batch = dev_batch;
    d->device.flush = dev_flush;
    *device = &d->device.common;
    return 0;
}

static struct hw_module_methods_t sMethods = {
    .open = open_sensors,
};

struct sensors_module_t HAL_MODULE_INFO_SYM = {
    .common = {
        .tag = HARDWARE_MODULE_TAG,
        .version_major = 1,
        .version_minor = 0,
        .id = SENSORS_HARDWARE_MODULE_ID,
        .name = "Nestbox sensors",
        .author = "Nestbox",
        .methods = &sMethods,
    },
    .get_sensors_list = get_sensors_list,
};
