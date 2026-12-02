// Card Y8: the native half of the 32-bit test app. Built for armeabi-v7a
// only (Thumb-2, VFP/NEON), so it runs translated under nb-a32 on phones
// without AArch32.
#include <GLES2/gl2.h>
#include <jni.h>
#include <stdio.h>
#include <time.h>

// What the test checks: the guest's screen is this colour at the edges and
// white in the middle (the triangle).
#define BG_R 0.1f
#define BG_G 0.6f
#define BG_B 0.3f

static GLuint program;

static GLuint shader(GLenum type, const char* src) {
    GLuint s = glCreateShader(type);
    glShaderSource(s, 1, &src, NULL);
    glCompileShader(s);
    return s;
}

JNIEXPORT jstring JNICALL Java_org_nestbox_test_hello32_Hello32Activity_nativeInfo(JNIEnv* env, jclass cls) {
    (void)cls;
    // Some floating point work, so that VFP code runs too.
    volatile double x = 0;
    for (int i = 1; i <= 1000; i++) x += 1.0 / ((double)i * i);
    char buf[128];
    snprintf(buf, sizeof buf, "abi=%s pointer=%zu basel=%.6f",
#if defined(__arm__)
             "armeabi-v7a",
#else
             "other",
#endif
             sizeof(void*), (double)x);
    return (*env)->NewStringUTF(env, buf);
}

JNIEXPORT void JNICALL Java_org_nestbox_test_hello32_Hello32Activity_nativeInit(JNIEnv* env, jclass cls) {
    (void)env;
    (void)cls;
    program = glCreateProgram();
    glAttachShader(program, shader(GL_VERTEX_SHADER,
                                   "attribute vec2 p;\n"
                                   "void main() { gl_Position = vec4(p, 0.0, 1.0); }\n"));
    glAttachShader(program, shader(GL_FRAGMENT_SHADER,
                                   "precision mediump float;\n"
                                   "void main() { gl_FragColor = vec4(1.0, 1.0, 1.0, 1.0); }\n"));
    glBindAttribLocation(program, 0, "p");
    glLinkProgram(program);
}

JNIEXPORT void JNICALL Java_org_nestbox_test_hello32_Hello32Activity_nativeResize(JNIEnv* env, jclass cls,
                                                                                  jint width, jint height) {
    (void)env;
    (void)cls;
    glViewport(0, 0, width, height);
}

// A game's per-frame work, the same every frame: a particle update in
// floating point (card Y9 times it). Returns a checksum so it is not
// optimised away.
#define PARTICLES 20000
static float px[PARTICLES], py[PARTICLES], vx[PARTICLES], vy[PARTICLES];

static float update(void) {
    float sum = 0;
    for (int i = 0; i < PARTICLES; i++) {
        vy[i] -= 0.001f;
        px[i] += vx[i];
        py[i] += vy[i];
        if (py[i] < -1.0f) {
            py[i] = -1.0f;
            vy[i] = -vy[i] * 0.8f;
        }
        if (px[i] < -1.0f || px[i] > 1.0f) vx[i] = -vx[i];
        sum += px[i] * py[i];
    }
    return sum;
}

static double now_ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1e3 + t.tv_nsec / 1e6;
}

static double work_ms;

JNIEXPORT jdouble JNICALL Java_org_nestbox_test_hello32_Hello32Activity_nativeWorkMs(JNIEnv* env, jclass cls) {
    (void)env;
    (void)cls;
    return work_ms;
}

JNIEXPORT void JNICALL Java_org_nestbox_test_hello32_Hello32Activity_nativeDraw(JNIEnv* env, jclass cls,
                                                                                jint frame) {
    (void)env;
    (void)cls;
    if (frame == 0)
        for (int i = 0; i < PARTICLES; i++) {
            px[i] = (i % 200) / 100.0f - 1.0f;
            py[i] = (i / 200) / 50.0f - 1.0f;
            vx[i] = ((i * 7) % 13 - 6) * 0.0005f;
            vy[i] = 0;
        }
    // Frames 60 to 179: the work's time, summed (Hello32Activity logs it).
    double t0 = now_ms();
    for (int k = 0; k < 10; k++) (void)update();
    if (frame >= 60 && frame < 180) work_ms += now_ms() - t0;
    static const GLfloat tri[] = {-0.5f, -0.4f, 0.5f, -0.4f, 0.0f, 0.5f};
    glClearColor(BG_R, BG_G, BG_B, 1.0f);
    glClear(GL_COLOR_BUFFER_BIT);
    glUseProgram(program);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, tri);
    glEnableVertexAttribArray(0);
    glDrawArrays(GL_TRIANGLES, 0, 3);
}
