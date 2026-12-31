/* Checks OpenGL ES 3.0 in a guest (Android 9 and later) against known pixels.
 * Prints TAP; exits 0 if everything is right, 77 without ES 3.
 * Run: nb.py guest cprog es3 [--arm32], on a guest that was started with the GPU.
 * nb: dynamic -lEGL -lGLESv3
 */
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl3.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { W = 64, H = 64 };
static int tests, failed;

static void ok(int good, const char *what) {
    printf("%sok %d %s\n", good ? "" : "not ", ++tests, what);
    failed += !good;
    GLenum e;
    int n = 0;
    while ((e = glGetError()) && n++ < 8) printf("# GL error %#x at \"%s\"\n", e, what);
}

static GLuint shader(GLenum type, const char *src) {
    GLuint s = glCreateShader(type);
    glShaderSource(s, 1, &src, NULL);
    glCompileShader(s);
    GLint good = 0;
    glGetShaderiv(s, GL_COMPILE_STATUS, &good);
    if (!good) {
        char log[512] = "";
        glGetShaderInfoLog(s, sizeof log, NULL, log);
        printf("# shader: %s\n", log);
    }
    return s;
}

static GLuint program(const char *vs, const char *fs, const char *feedback) {
    GLuint p = glCreateProgram();
    glAttachShader(p, shader(GL_VERTEX_SHADER, vs));
    glAttachShader(p, shader(GL_FRAGMENT_SHADER, fs));
    if (feedback) glTransformFeedbackVaryings(p, 1, &feedback, GL_INTERLEAVED_ATTRIBS);
    glLinkProgram(p);
    GLint good = 0;
    glGetProgramiv(p, GL_LINK_STATUS, &good);
    if (!good) {
        char log[512] = "";
        glGetProgramInfoLog(p, sizeof log, NULL, log);
        printf("# program: %s\n", log);
    }
    return p;
}

/* The pixel at (x, y) is this color, one off allowed. */
static int is(int x, int y, int r, int g, int b, int a) {
    unsigned char p[4] = {1, 2, 3, 4};
    glReadPixels(x, y, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, p);
    int good = abs(p[0] - r) < 2 && abs(p[1] - g) < 2 && abs(p[2] - b) < 2 && abs(p[3] - a) < 2;
    if (!good) printf("# (%d,%d) is %d %d %d %d, not %d %d %d %d\n", x, y, p[0], p[1], p[2], p[3], r, g, b, a);
    return good;
}

static GLuint texture(GLenum format, int w, int h) {
    GLuint t;
    glGenTextures(1, &t);
    glBindTexture(GL_TEXTURE_2D, t);
    glTexStorage2D(GL_TEXTURE_2D, 1, format, w, h);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    return t;
}

static void clear(void) {
    glClearColor(0, 0, 0, 1);
    glClear(GL_COLOR_BUFFER_BIT);
}

static const char *kVs = "#version 300 es\nlayout(location=0) in vec2 p; void main(){ gl_Position=vec4(p,0,1); }";
static const float kQuad[] = {-1, -1, 1, -1, -1, 1, 1, 1};

int main(int argc, char **argv) {
    setbuf(stdout, NULL);
    EGLDisplay d = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    eglInitialize(d, NULL, NULL);
    const EGLint want[] = {EGL_RENDERABLE_TYPE, 0x40, EGL_SURFACE_TYPE, EGL_PBUFFER_BIT,
                           EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8, EGL_NONE};
    EGLConfig c;
    EGLint n = 0;
    if (!eglChooseConfig(d, want, &c, 1, &n) || !n) {
        puts("1..0 # skip no ES 3 configuration");
        return 77;
    }
    const EGLint pb[] = {EGL_WIDTH, W, EGL_HEIGHT, H, EGL_NONE};
    const EGLint v3[] = {EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE};
    EGLSurface s = eglCreatePbufferSurface(d, c, pb);
    EGLContext ctx = eglCreateContext(d, c, EGL_NO_CONTEXT, v3);
    ok(ctx != EGL_NO_CONTEXT && eglMakeCurrent(d, s, s, ctx), "ES 3 context");
    const char *version = (const char *)glGetString(GL_VERSION);
    const char *glsl = (const char *)glGetString(GL_SHADING_LANGUAGE_VERSION);
    printf("# %s | %s | %s\n", version, glsl, glGetString(GL_RENDERER));
    GLint major = 0, count = 0;
    glGetIntegerv(GL_MAJOR_VERSION, &major);
    ok(major == 3 && version && !strncmp(version, "OpenGL ES 3", 11) && glsl && strstr(glsl, "GLSL ES 3"), "version strings");
    glGetIntegerv(GL_NUM_EXTENSIONS, &count);
    ok(count > 0 && glGetStringi(GL_EXTENSIONS, 0) && glGetStringi(GL_EXTENSIONS, count - 1), "extensions one by one");
    glViewport(0, 0, W, H);

    /* Vertex array object, buffer, uniform block. */
    GLuint vao, vbo;
    glGenVertexArrays(1, &vao);
    glBindVertexArray(vao);
    glGenBuffers(1, &vbo);
    glBindBuffer(GL_ARRAY_BUFFER, vbo);
    glBufferData(GL_ARRAY_BUFFER, sizeof kQuad, kQuad, GL_STATIC_DRAW);
    glEnableVertexAttribArray(0);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, 0);
    GLuint p = program(kVs,
                       "#version 300 es\nprecision mediump float; layout(std140) uniform Pad { vec4 unused; };"
                       "layout(std140) uniform Colors { vec4 a; vec4 b; }; out vec4 o; void main(){ o = a + b + unused; }",
                       NULL);
    GLuint block = glGetUniformBlockIndex(p, "Colors");
    ok(block != GL_INVALID_INDEX && glGetUniformBlockIndex(p, "Nothing") == GL_INVALID_INDEX, "glGetUniformBlockIndex");
    glUniformBlockBinding(p, block, 3);
    glUniformBlockBinding(p, glGetUniformBlockIndex(p, "Pad"), 4);
    GLint align = 256, size = 0;
    glGetIntegerv(GL_UNIFORM_BUFFER_OFFSET_ALIGNMENT, &align);
    printf("# uniform buffer alignment %d\n", align);
    while (align < 16) align *= 2; /* the two blocks must not overlap */
    glGetActiveUniformBlockiv(p, block, GL_UNIFORM_BLOCK_DATA_SIZE, &size);
    ok(size == 32, "size of a uniform block");
    const char *names[] = {"a", "b"};
    GLuint index[2] = {99, 99};
    GLint offset[2] = {-1, -1};
    glGetUniformIndices(p, 2, names, index);
    glGetActiveUniformsiv(p, 2, index, GL_UNIFORM_OFFSET, offset);
    ok(offset[0] == 0 && offset[1] == 16, "glGetUniformIndices, glGetActiveUniformsiv");
    GLuint ubo;
    glGenBuffers(1, &ubo);
    glBindBuffer(GL_UNIFORM_BUFFER, ubo);
    glBufferData(GL_UNIFORM_BUFFER, align + 32, NULL, GL_DYNAMIC_DRAW);
    float *m = glMapBufferRange(GL_UNIFORM_BUFFER, 0, align + 32, GL_MAP_WRITE_BIT | GL_MAP_INVALIDATE_BUFFER_BIT);
    ok(m != NULL, "glMapBufferRange for writing");
    if (m) {
        memset(m, 0, align + 32);
        m[align / 4] = 1;     /* a.r */
        m[align / 4 + 7] = 1; /* b.a */
    }
    ok(glUnmapBuffer(GL_UNIFORM_BUFFER), "glUnmapBuffer");
    glBindBufferRange(GL_UNIFORM_BUFFER, 3, ubo, align, 32);
    glBindBufferRange(GL_UNIFORM_BUFFER, 4, ubo, 0, 16);
    glUseProgram(p);
    clear();
    glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
    ok(is(1, 1, 255, 0, 0, 255) && is(W - 2, H - 2, 255, 0, 0, 255), "uniform blocks and a vertex array object");

    /* Instances, with a divisor and an integer attribute. */
    GLuint pi = program("#version 300 es\nlayout(location=0) in vec2 p; layout(location=1) in float x; layout(location=2) in ivec2 c;"
                        "flat out ivec2 f; void main(){ f=c; gl_Position=vec4(p.x*0.25+x, p.y+float(gl_InstanceID)*0.0,0,1); }",
                        "#version 300 es\nprecision mediump float; flat in ivec2 f; out vec4 o; void main(){ o=vec4(f.x==7?1.0:0.0, f.y==-3?1.0:0.0, 0, 1); }",
                        NULL);
    const float xs[] = {-0.75f, -0.25f, 0.25f};
    const int cs[] = {7, 0, 0, -3, 7, -3};
    GLuint inst, vao2;
    glGenVertexArrays(1, &vao2);
    glBindVertexArray(vao2);
    glEnableVertexAttribArray(0);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, 0);
    glGenBuffers(1, &inst);
    glBindBuffer(GL_ARRAY_BUFFER, inst);
    glBufferData(GL_ARRAY_BUFFER, sizeof xs + sizeof cs, NULL, GL_STATIC_DRAW);
    glBufferSubData(GL_ARRAY_BUFFER, 0, sizeof xs, xs);
    glBufferSubData(GL_ARRAY_BUFFER, sizeof xs, sizeof cs, cs);
    glEnableVertexAttribArray(1);
    glVertexAttribPointer(1, 1, GL_FLOAT, GL_FALSE, 0, 0);
    glVertexAttribDivisor(1, 1);
    glEnableVertexAttribArray(2);
    glVertexAttribIPointer(2, 2, GL_INT, 0, (void *)sizeof xs);
    glVertexAttribDivisor(2, 1);
    glUseProgram(pi);
    clear();
    glDrawArraysInstanced(GL_TRIANGLE_STRIP, 0, 4, 3);
    ok(is(8, 32, 255, 0, 0, 255) && is(24, 32, 0, 255, 0, 255) && is(40, 32, 255, 255, 0, 255) && is(56, 32, 0, 0, 0, 255),
       "glDrawArraysInstanced");
    const unsigned short strip[] = {0, 1, 2, 3};
    clear();
    glDrawElementsInstanced(GL_TRIANGLE_STRIP, 4, GL_UNSIGNED_SHORT, strip, 2);
    ok(is(8, 32, 255, 0, 0, 255) && is(24, 32, 0, 255, 0, 255) && is(40, 32, 0, 0, 0, 255), "glDrawElementsInstanced, indices of the program");
    GLuint ibo;
    glGenBuffers(1, &ibo);
    glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, ibo);
    glBufferData(GL_ELEMENT_ARRAY_BUFFER, 4 + sizeof strip, NULL, GL_STATIC_DRAW);
    glBufferSubData(GL_ELEMENT_ARRAY_BUFFER, 4, sizeof strip, strip);
    clear();
    glDrawElementsInstanced(GL_TRIANGLE_STRIP, 4, GL_UNSIGNED_SHORT, (void *)4, 3);
    ok(is(40, 32, 255, 255, 0, 255), "glDrawElementsInstanced, indices in a buffer");
    clear();
    glDrawRangeElements(GL_TRIANGLE_STRIP, 0, 3, 4, GL_UNSIGNED_SHORT, (void *)4);
    ok(is(8, 32, 255, 0, 0, 255) && is(24, 32, 0, 0, 0, 255), "glDrawRangeElements");

    /* Transform feedback, read back by mapping. */
    glBindVertexArray(vao);
    GLuint pt = program("#version 300 es\nlayout(location=0) in vec2 p; out vec2 r; void main(){ r=p*2.0+1.0; gl_Position=vec4(p,0,1); }",
                        "#version 300 es\nprecision mediump float; out vec4 o; void main(){ o=vec4(1); }", "r");
    GLuint tfb, q;
    glGenBuffers(1, &tfb);
    glBindBufferBase(GL_TRANSFORM_FEEDBACK_BUFFER, 0, tfb);
    glBufferData(GL_TRANSFORM_FEEDBACK_BUFFER, 32, NULL, GL_STREAM_READ);
    glUseProgram(pt);
    glEnable(GL_RASTERIZER_DISCARD);
    glGenQueries(1, &q);
    glBeginQuery(GL_TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN, q);
    glBeginTransformFeedback(GL_POINTS);
    glDrawArrays(GL_POINTS, 0, 4);
    glEndTransformFeedback();
    glEndQuery(GL_TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN);
    glDisable(GL_RASTERIZER_DISCARD);
    GLuint written = 0;
    glGetQueryObjectuiv(q, GL_QUERY_RESULT, &written);
    ok(written == 4, "query of written primitives");
    const float *r = glMapBufferRange(GL_TRANSFORM_FEEDBACK_BUFFER, 0, 32, GL_MAP_READ_BIT);
    int good = r != NULL;
    for (int i = 0; r && i < 8; i++) good &= r[i] == kQuad[i] * 2 + 1;
    ok(good, "transform feedback, glMapBufferRange for reading");
    glUnmapBuffer(GL_TRANSFORM_FEEDBACK_BUFFER);
    glBindBufferBase(GL_TRANSFORM_FEEDBACK_BUFFER, 0, 0);

    /* Pixel buffers: upload and read back. */
    GLuint pbo[2];
    unsigned char *px;
    glGenBuffers(2, pbo);
    glBindBuffer(GL_PIXEL_UNPACK_BUFFER, pbo[0]);
    glBufferData(GL_PIXEL_UNPACK_BUFFER, 16 + 4 * 4 * 4, NULL, GL_STREAM_DRAW);
    px = glMapBufferRange(GL_PIXEL_UNPACK_BUFFER, 16, 64, GL_MAP_WRITE_BIT | GL_MAP_FLUSH_EXPLICIT_BIT);
    for (int i = 0; px && i < 64; i++) px[i] = i * 3;
    glFlushMappedBufferRange(GL_PIXEL_UNPACK_BUFFER, 0, 64);
    glUnmapBuffer(GL_PIXEL_UNPACK_BUFFER);
    GLuint up = texture(GL_RGBA8, 4, 4), fbo;
    glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, 4, 4, GL_RGBA, GL_UNSIGNED_BYTE, (void *)16);
    glBindBuffer(GL_PIXEL_UNPACK_BUFFER, 0);
    glGenFramebuffers(1, &fbo);
    glBindFramebuffer(GL_FRAMEBUFFER, fbo);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, up, 0);
    ok(is(0, 0, 0, 3, 6, 9) && is(3, 3, 180, 183, 186, 189), "texture from a pixel buffer, explicit flush");
    glBindBuffer(GL_PIXEL_PACK_BUFFER, pbo[1]);
    glBufferData(GL_PIXEL_PACK_BUFFER, 64, NULL, GL_STREAM_READ);
    glReadPixels(0, 0, 4, 4, GL_RGBA, GL_UNSIGNED_BYTE, 0);
    GLsync sync = glFenceSync(GL_SYNC_GPU_COMMANDS_COMPLETE, 0);
    GLenum waited = glClientWaitSync(sync, GL_SYNC_FLUSH_COMMANDS_BIT, 1000000000ull);
    ok(glIsSync(sync) && (waited == GL_CONDITION_SATISFIED || waited == GL_ALREADY_SIGNALED), "fence and glClientWaitSync");
    glWaitSync(sync, 0, GL_TIMEOUT_IGNORED);
    glDeleteSync(sync);
    px = glMapBufferRange(GL_PIXEL_PACK_BUFFER, 0, 64, GL_MAP_READ_BIT);
    good = px != NULL;
    for (int i = 0; px && i < 64; i++) good &= px[i] == i * 3;
    ok(good, "glReadPixels into a pixel buffer");
    glUnmapBuffer(GL_PIXEL_PACK_BUFFER);
    glBindBuffer(GL_PIXEL_PACK_BUFFER, 0);

    /* Two targets, glReadBuffer, glClearBuffer. */
    GLuint t0 = texture(GL_RGBA8, W, H), t1 = texture(GL_RGBA8, W, H), two;
    glGenFramebuffers(1, &two);
    glBindFramebuffer(GL_FRAMEBUFFER, two);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, t0, 0);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT1, GL_TEXTURE_2D, t1, 0);
    const GLenum both[] = {GL_COLOR_ATTACHMENT0, GL_COLOR_ATTACHMENT1};
    glDrawBuffers(2, both);
    ok(glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE, "framebuffer of two textures");
    GLuint pm = program(kVs, "#version 300 es\nprecision mediump float; layout(location=0) out vec4 a; layout(location=1) out vec4 b;"
                             "void main(){ a=vec4(1,0,0,1); b=vec4(0,0,1,1); }", NULL);
    glUseProgram(pm);
    glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
    good = is(5, 5, 255, 0, 0, 255);
    glReadBuffer(GL_COLOR_ATTACHMENT1);
    ok(good && is(5, 5, 0, 0, 255, 255), "two targets, glReadBuffer");
    const float green[] = {0, 1, 0, 1};
    glClearBufferfv(GL_COLOR, 1, green);
    good = is(5, 5, 0, 255, 0, 255);
    glReadBuffer(GL_COLOR_ATTACHMENT0);
    ok(good && is(5, 5, 255, 0, 0, 255), "glClearBufferfv");

    /* Multisampling and glBlitFramebuffer. */
    GLuint rb, ms;
    glGenRenderbuffers(1, &rb);
    glBindRenderbuffer(GL_RENDERBUFFER, rb);
    glRenderbufferStorageMultisample(GL_RENDERBUFFER, 4, GL_RGBA8, W, H);
    glGenFramebuffers(1, &ms);
    glBindFramebuffer(GL_FRAMEBUFFER, ms);
    glFramebufferRenderbuffer(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_RENDERBUFFER, rb);
    glClearColor(0, 1, 1, 1);
    glClear(GL_COLOR_BUFFER_BIT);
    glBindFramebuffer(GL_DRAW_FRAMEBUFFER, 0);
    glBlitFramebuffer(0, 0, W, H, 0, 0, W, H, GL_COLOR_BUFFER_BIT, GL_NEAREST);
    glBindFramebuffer(GL_READ_FRAMEBUFFER, 0);
    ok(is(9, 9, 0, 255, 255, 255), "multisampled renderbuffer, glBlitFramebuffer");

    /* Array and 3D textures, a sampler object. */
    GLuint ta, t3, smp;
    unsigned char layers[2 * 2 * 3 * 4];
    for (int i = 0; i < 3; i++)
        for (int k = 0; k < 4; k++) {
            unsigned char *l = layers + (i * 4 + k) * 4;
            l[0] = i == 0 ? 255 : 0, l[1] = i == 1 ? 255 : 0, l[2] = i == 2 ? 255 : 0, l[3] = 255;
        }
    glActiveTexture(GL_TEXTURE0);
    glGenTextures(1, &ta);
    glBindTexture(GL_TEXTURE_2D_ARRAY, ta);
    glTexStorage3D(GL_TEXTURE_2D_ARRAY, 1, GL_RGBA8, 2, 2, 3);
    glTexSubImage3D(GL_TEXTURE_2D_ARRAY, 0, 0, 0, 0, 2, 2, 3, GL_RGBA, GL_UNSIGNED_BYTE, layers);
    glActiveTexture(GL_TEXTURE1);
    glGenTextures(1, &t3);
    glBindTexture(GL_TEXTURE_3D, t3);
    glTexImage3D(GL_TEXTURE_3D, 0, GL_RGBA8, 2, 2, 3, 0, GL_RGBA, GL_UNSIGNED_BYTE, layers);
    glGenSamplers(1, &smp);
    glSamplerParameteri(smp, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glSamplerParameteri(smp, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glBindSampler(0, smp);
    glBindSampler(1, smp);
    GLuint ps = program(kVs, "#version 300 es\nprecision mediump float; uniform mediump sampler2DArray a; uniform mediump sampler3D b;"
                             "uniform uint layer; out vec4 o; void main(){ o = gl_FragCoord.x < 32.0 ? texture(a, vec3(0.5,0.5,float(layer)))"
                             " : texture(b, vec3(0.5,0.5,(float(layer)+0.5)/3.0)); }", NULL);
    glUseProgram(ps);
    glUniform1i(glGetUniformLocation(ps, "a"), 0);
    glUniform1i(glGetUniformLocation(ps, "b"), 1);
    glUniform1ui(glGetUniformLocation(ps, "layer"), 1);
    glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
    good = is(5, 5, 0, 255, 0, 255) && is(60, 5, 0, 255, 0, 255);
    glUniform1ui(glGetUniformLocation(ps, "layer"), 2);
    glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
    ok(good && is(5, 5, 0, 0, 255, 255) && is(60, 5, 0, 0, 255, 255), "array texture, 3D texture, sampler object");
    glBindSampler(0, 0);
    glBindSampler(1, 0);
    glActiveTexture(GL_TEXTURE0);

    /* An occlusion query. */
    glBeginQuery(GL_ANY_SAMPLES_PASSED, q = (glGenQueries(1, &q), q));
    glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
    glEndQuery(GL_ANY_SAMPLES_PASSED);
    GLuint passed = 0;
    glGetQueryObjectuiv(q, GL_QUERY_RESULT, &passed);
    ok(passed != 0, "occlusion query");

    GLint samples = 0, formats = -1;
    glGetInternalformativ(GL_RENDERBUFFER, GL_RGBA8, GL_SAMPLES, 1, &samples);
    ok(samples >= 4, "glGetInternalformativ");
    glGetIntegerv(GL_NUM_PROGRAM_BINARY_FORMATS, &formats);
    ok(formats == 0, "no program binaries are offered");

    /* Copies between buffers. */
    glBindBuffer(GL_COPY_READ_BUFFER, vbo);
    glBindBuffer(GL_COPY_WRITE_BUFFER, pbo[1]);
    glCopyBufferSubData(GL_COPY_READ_BUFFER, GL_COPY_WRITE_BUFFER, 0, 16, sizeof kQuad);
    r = glMapBufferRange(GL_COPY_WRITE_BUFFER, 16, sizeof kQuad, GL_MAP_READ_BIT);
    good = r && !memcmp(r, kQuad, sizeof kQuad);
    for (int i = 0; !good && r && i < 8; i++) printf("# %d: %g, not %g\n", i, r[i], kQuad[i]);
    ok(good, "glCopyBufferSubData");
    glUnmapBuffer(GL_COPY_WRITE_BUFFER);

    /* What the GPU wrote, read in two parts. */
    glBindBuffer(GL_PIXEL_PACK_BUFFER, pbo[1]);
    good = 1;
    for (int round = 0; round < 2; round++) {
        glClearColor(round, !round, 0, 1);
        glClear(GL_COLOR_BUFFER_BIT);
        glReadPixels(0, 0, 4, 4, GL_RGBA, GL_UNSIGNED_BYTE, 0);
        for (int part = 0; part < 2; part++) {
            px = glMapBufferRange(GL_PIXEL_PACK_BUFFER, part * 32, 32, GL_MAP_READ_BIT);
            if (!px || px[0] != round * 255 || px[1] != !round * 255) {
                good = 0;
                if (px) printf("# round %d, part %d: %d %d\n", round, part, px[0], px[1]);
            }
            glUnmapBuffer(GL_PIXEL_PACK_BUFFER);
        }
    }
    ok(good, "a buffer read in two parts");
    glBindBuffer(GL_PIXEL_PACK_BUFFER, 0);

    /* A program's mistake must not take the renderer down: an array that is
     * switched on and has no buffer, drawn with instances. */
    GLuint vao3;
    glGenVertexArrays(1, &vao3);
    glBindVertexArray(vao3);
    glEnableVertexAttribArray(0);
    glEnableVertexAttribArray(1);
    glVertexAttribDivisor(1, 1);
    glUseProgram(pi);
    glDrawArraysInstanced(GL_TRIANGLE_STRIP, 0, 4, 100);
    /* Nor one in the program's memory, which ES 3 refuses with a vertex array
     * object: Android 11's library sends it all the same. */
    glBindBuffer(GL_ARRAY_BUFFER, 0);
    glVertexAttribPointer(0, 2, GL_FLOAT, GL_FALSE, 0, kQuad);
    glVertexAttribIPointer(2, 2, GL_INT, 0, cs);
    glEnableVertexAttribArray(2);
    glDisableVertexAttribArray(1);
    glDrawArrays(GL_TRIANGLE_STRIP, 0, 3);
    while (glGetError()) {}
    glBindVertexArray(vao);
    glUseProgram(p);
    clear();
    glDrawArrays(GL_TRIANGLE_STRIP, 0, 4);
    ok(is(1, 1, 255, 0, 0, 255), "drawing goes on after arrays without buffers");

    printf("1..%d\n# %d failed\n", tests, failed);
    return failed != 0;
}
