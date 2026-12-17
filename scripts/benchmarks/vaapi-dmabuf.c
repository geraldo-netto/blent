/* T2522. One isolated Linux process owns one GPU frame. No desktop capture.
 * Each failure is terminal: no return to a pool or reuse after unknown work. */
#define _GNU_SOURCE
#define EGL_EGLEXT_PROTOTYPES 1
#define GL_GLEXT_PROTOTYPES 1
#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl3.h>
#include <GLES2/gl2ext.h>
#include <drm_fourcc.h>
#include <xf86drm.h>
#include <gbm.h>
#include <libavcodec/avcodec.h>
#include <libavutil/hwcontext_vaapi.h>
#include <va/va_drmcommon.h>
#include <va/va_drm.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

struct gpu
{
    int fd;
    struct gbm_device *gbm;
    EGLDisplay display;
    EGLContext context;
    PFNGLEGLIMAGETARGETTEXTURE2DOESPROC bind_image;
};

struct plane
{
    int w, h, fd;
    uint32_t format, pitch, offset;
    uint64_t modifier;
};

struct texture
{
    EGLImageKHR image;
    GLuint name;
};

static void require(int ok, const char *what)
{
    if (!ok)
    {
        fprintf(stderr, "Failed: %s\n", what);
        _Exit(EXIT_FAILURE);
    }
}

static void check_av(int result, const char *what)
{
    if (result < 0)
    {
        fprintf(stderr, "%s: %s\n", what, av_err2str(result));
        _Exit(EXIT_FAILURE);
    }
}

static void check_gl(const char *what)
{
    GLenum error = glGetError();
    if (error != GL_NO_ERROR)
        fprintf(stderr, "GL error %#x\n", error);
    require(error == GL_NO_ERROR, what);
}

static struct gpu open_gpu(const char *node)
{
    struct gpu g = {0};
    g.fd = open(node, O_RDWR | O_CLOEXEC);
    require(g.fd >= 0 && drmGetNodeTypeFromFd(g.fd) == DRM_NODE_RENDER, "render node");
    g.gbm = gbm_create_device(g.fd);
    require(g.gbm != NULL, "GBM");
    g.display = eglGetPlatformDisplay(EGL_PLATFORM_GBM_KHR, g.gbm, NULL);
    require(eglInitialize(g.display, NULL, NULL), "initialize GBM display");
    require(eglBindAPI(EGL_OPENGL_ES_API), "GLES");
    const EGLint attr[] = {EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE};
    g.context = eglCreateContext(g.display, EGL_NO_CONFIG_KHR, EGL_NO_CONTEXT, attr);
    require(g.context != EGL_NO_CONTEXT, "configless GLES3");
    require(eglMakeCurrent(g.display, EGL_NO_SURFACE, EGL_NO_SURFACE, g.context), "surfaceless rendering");
    g.bind_image = (PFNGLEGLIMAGETARGETTEXTURE2DOESPROC)eglGetProcAddress("glEGLImageTargetTexture2DOES");
    require(g.bind_image != NULL, "EGLImage textures");
    const char *renderer = (const char *)glGetString(GL_RENDERER);
    require(renderer && !strstr(renderer, "llvmpipe") && !strstr(renderer, "softpipe"), "hardware renderer");
    printf("%s %s\n", node, renderer);
    glDisable(GL_DITHER);
    return g;
}

static void close_gpu(struct gpu *g)
{
    require(eglMakeCurrent(g->display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT), "unbind");
    require(eglDestroyContext(g->display, g->context), "destroy context");
    require(eglTerminate(g->display), "terminate EGL");
    gbm_device_destroy(g->gbm);
    require(eglReleaseThread(), "release EGL thread");
    require(close(g->fd) == 0, "close render node");
}

static struct texture import_plane(const struct gpu *g, struct plane p)
{
    const EGLAttrib attrs[] = {EGL_WIDTH,
                               p.w,
                               EGL_HEIGHT,
                               p.h,
                               EGL_LINUX_DRM_FOURCC_EXT,
                               p.format,
                               EGL_DMA_BUF_PLANE0_FD_EXT,
                               p.fd,
                               EGL_DMA_BUF_PLANE0_OFFSET_EXT,
                               p.offset,
                               EGL_DMA_BUF_PLANE0_PITCH_EXT,
                               p.pitch,
                               EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT,
                               (EGLint)p.modifier,
                               EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT,
                               (EGLint)(p.modifier >> 32),
                               EGL_NONE};
    printf("  %.4s %dx%d pitch %u offset %u modifier %016lx\n", (char *)&p.format, p.w, p.h, p.pitch,
           p.offset, (unsigned long)p.modifier);
    struct texture t = {0};
    t.image = eglCreateImage(g->display, EGL_NO_CONTEXT, EGL_LINUX_DMA_BUF_EXT, NULL, attrs);
    require(t.image != EGL_NO_IMAGE_KHR, "DMA-BUF texture");
    glGenTextures(1, &t.name);
    glBindTexture(GL_TEXTURE_2D, t.name);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    g->bind_image(GL_TEXTURE_2D, t.image);
    check_gl("bind image");
    return t;
}

static void drop_texture(const struct gpu *g, struct texture t)
{
    glDeleteTextures(1, &t.name);
    require(eglDestroyImage(g->display, t.image), "release image");
}

static GLuint shader(GLenum kind, const char *body)
{
    GLuint name = glCreateShader(kind);
    const char *text[] = {"#version 300 es\nprecision highp float; precision highp int;\n", body};
    glShaderSource(name, 2, text, NULL);
    glCompileShader(name);
    GLint ok;
    glGetShaderiv(name, GL_COMPILE_STATUS, &ok);
    if (!ok)
    {
        char log[1024];
        glGetShaderInfoLog(name, sizeof(log), NULL, log);
        fprintf(stderr, "%s\n", log);
        _Exit(EXIT_FAILURE);
    }
    return name;
}

static GLuint program(const char *fragment)
{
    GLuint id = glCreateProgram();
    GLuint vs = shader(GL_VERTEX_SHADER, "void main(){ vec2 p=vec2((gl_VertexID<<1)&2,gl_VertexID&2);"
                                         "gl_Position=vec4(p*2.0-1.0,0.0,1.0); }");
    GLuint fs = shader(GL_FRAGMENT_SHADER, fragment);
    glAttachShader(id, vs);
    glAttachShader(id, fs);
    glLinkProgram(id);
    GLint ok;
    glGetProgramiv(id, GL_LINK_STATUS, &ok);
    require(ok, "shader link");
    glDeleteShader(fs);
    glDeleteShader(vs);
    return id;
}

static void draw(GLuint id, GLuint target, int w, int h)
{
    GLuint fb;
    glGenFramebuffers(1, &fb);
    glBindFramebuffer(GL_FRAMEBUFFER, fb);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, target, 0);
    require(glCheckFramebufferStatus(GL_FRAMEBUFFER) == GL_FRAMEBUFFER_COMPLETE, "renderable plane");
    glViewport(0, 0, w, h);
    glUseProgram(id);
    glDrawArrays(GL_TRIANGLES, 0, 3);
    check_gl("draw");
    glUseProgram(0);
    glDeleteFramebuffers(1, &fb);
}

/* Draw a larger source to exercise the visible crop at (2,4). */
static const char blocks[] = "out vec4 color; void main(){ ivec2 ij=(ivec2(gl_FragCoord.xy)-ivec2(2,4))/2;"
                             "ivec3 v=ivec3(19*ij.x,27*ij.y,7*(ij.x+ij.y)) & 255;"
                             "color=vec4(vec3(v)/255.0,1.0); }";

static const char pattern[] = "out vec4 color; void main(){ ivec2 p=ivec2(gl_FragCoord.xy);"
                              "ivec3 v=(p.x*ivec3(13,17,89)+p.y*ivec3(37,71,5)+ivec3(5,19,255)) & 255;"
                              "color=vec4(vec3(v)/255.0,1.0); }";

static const char convert[] =
    "uniform highp sampler2D rgb; uniform int chroma; out vec4 color;"
    "ivec3 pixel(ivec2 p){return ivec3(round(255.0*texelFetch(rgb,p+ivec2(2,4),0).rgb));}"
    "void main(){ ivec2 p=ivec2(gl_FragCoord.xy);"
    "if(chroma==0){ ivec3 c=pixel(p);"
    "int y=((47*c.r+157*c.g+16*c.b+128)>>8)+16;"
    "color=vec4(float(y)/255.0,0,0,1); } else {"
    "p*=2; ivec3 c=(pixel(p)+pixel(p+ivec2(1,0))+pixel(p+ivec2(0,1))+pixel(p+ivec2(1,1)))/4;"
    "int u=((-26*c.r-86*c.g+112*c.b+128)>>8)+128;"
    "int v=((112*c.r-102*c.g-10*c.b+128)>>8)+128;"
    "color=vec4(vec2(u,v)/255.0,0,1); }}";

static struct plane layer(const VADRMPRIMESurfaceDescriptor *d, int i, int w, int h)
{
    require(d->layers[i].num_planes == 1, "single plane");
    unsigned object = d->layers[i].object_index[0];
    require(object < d->num_objects, "plane object");
    uint32_t format = d->layers[i].drm_format;
    require(format == (i ? DRM_FORMAT_GR88 : DRM_FORMAT_R8), "NV12 plane format");
    uint32_t offset = d->layers[i].offset[0], pitch = d->layers[i].pitch[0];
    require(offset < d->objects[object].size && pitch >= (unsigned)w, "plane bounds");
    return (struct plane){w >> i, h >> i, d->objects[object].fd, format, pitch, offset,
                          d->objects[object].drm_format_modifier};
}

static void finish_draw(void)
{
    glFinish();
    check_gl("complete rendering");
    require(eglGetCurrentContext() != EGL_NO_CONTEXT, "current renderer");
}

static void draw_planes(const struct gpu *g, const VADRMPRIMESurfaceDescriptor *d, const AVFrame *frame,
                        GLuint source)
{
    GLuint id = program(convert);
    struct texture output[2];
    for (int i = 0; i < 2; i++)
    {
        struct plane p = layer(d, i, frame->width, frame->height);
        output[i] = import_plane(g, p);
        glBindTexture(GL_TEXTURE_2D, source);
        glUseProgram(id);
        glUniform1i(glGetUniformLocation(id, "chroma"), i);
        draw(id, output[i].name, p.w, p.h);
    }
    finish_draw();
    glBindTexture(GL_TEXTURE_2D, 0);
    for (int i = 0; i < 2; i++)
        drop_texture(g, output[i]);
    glDeleteProgram(id);
}

static void validate_layout(const VADRMPRIMESurfaceDescriptor *d, const AVFrame *frame)
{
    require(d->num_objects > 0 && d->num_objects <= 4, "VA object count");
    require(d->num_layers == 2 && d->fourcc == VA_FOURCC_NV12, "VA layout");
    require(d->width == (unsigned)frame->width && d->height == (unsigned)frame->height, "VA extent");
}

static void convert_into_surface(const struct gpu *g, VADisplay va, AVFrame *frame, GLuint source)
{
    VASurfaceID surface = (VASurfaceID)(uintptr_t)frame->data[3];
    VADRMPRIMESurfaceDescriptor d = {0};
    require(vaSyncSurface(va, surface) == VA_STATUS_SUCCESS, "VA acquire");
    require(vaExportSurfaceHandle(va, surface, VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2,
                                  VA_EXPORT_SURFACE_WRITE_ONLY | VA_EXPORT_SURFACE_SEPARATE_LAYERS,
                                  &d) == VA_STATUS_SUCCESS,
            "VA export");
    validate_layout(&d, frame);
    draw_planes(g, &d, frame, source);
    for (unsigned i = 0; i < d.num_objects; ++i)
        require(close(d.objects[i].fd) == 0, "destination fd");
}

static void transform(const struct gpu *g, VADisplay va, AVFrame *frame, uint32_t format)
{
    int w = frame->width + 8, h = frame->height + 8;
    const uint64_t modifier = DRM_FORMAT_MOD_LINEAR;
    struct gbm_bo *bo =
        gbm_bo_create_with_modifiers2(g->gbm, w, h, format, &modifier, 1, GBM_BO_USE_RENDERING);
    require(bo && gbm_bo_get_plane_count(bo) == 1, "RGB source");
    struct plane p = {w,
                      h,
                      gbm_bo_get_fd(bo),
                      format,
                      gbm_bo_get_stride(bo),
                      gbm_bo_get_offset(bo, 0),
                      gbm_bo_get_modifier(bo)};
    require(p.fd >= 0 && p.modifier == modifier, "source export");
    struct texture input = import_plane(g, p);
    GLuint id = program(frame->height == 66 ? blocks : pattern);
    draw(id, input.name, w, h);
    finish_draw();
    glDeleteProgram(id);

    convert_into_surface(g, va, frame, input.name);
    drop_texture(g, input);
    require(close(p.fd) == 0, "source fd");
    gbm_bo_destroy(bo);
}

static AVBufferRef *frame_pool(AVBufferRef *device, int w, int h)
{
    AVBufferRef *pool = av_hwframe_ctx_alloc(device);
    require(pool != NULL, "VA pool");
    AVHWFramesContext *ctx = (AVHWFramesContext *)pool->data;
    ctx->format = AV_PIX_FMT_VAAPI;
    ctx->sw_format = AV_PIX_FMT_NV12;
    ctx->width = w;
    ctx->height = h;
    ctx->initial_pool_size = 1;
    check_av(av_hwframe_ctx_init(pool), "pool init");
    return pool;
}

static void encode(AVBufferRef *pool, AVFrame *frame)
{
    const AVCodec *codec = avcodec_find_encoder_by_name("h264_vaapi");
    require(codec != NULL, "VAAPI encoder");
    AVCodecContext *ctx = avcodec_alloc_context3(codec);
    require(ctx != NULL, "codec context");
    ctx->width = frame->width;
    ctx->height = frame->height;
    ctx->pix_fmt = AV_PIX_FMT_VAAPI;
    ctx->time_base = (AVRational){1, 60};
    ctx->hw_frames_ctx = av_buffer_ref(pool);
    require(ctx->hw_frames_ctx != NULL, "codec pool");
    ctx->max_b_frames = 0;
    ctx->gop_size = 1;
    check_av(avcodec_open2(ctx, codec, NULL), "encoder open");
    frame->pts = 0;
    check_av(avcodec_send_frame(ctx, frame), "submit");
    check_av(avcodec_send_frame(ctx, NULL), "drain");
    AVPacket *pkt = av_packet_alloc();
    require(pkt != NULL, "packet");
    check_av(avcodec_receive_packet(ctx, pkt), "receive");
    require(pkt->size > 0 && pkt->pts == 0, "encoded packet");
    printf("encoded %d bytes\n", pkt->size);
    require(avcodec_receive_packet(ctx, pkt) == AVERROR_EOF, "encoder EOF");
    av_packet_free(&pkt);
    avcodec_free_context(&ctx);
}

static int floor256(int value)
{
    return value < 0 ? -((-value + 255) / 256) : value / 256;
}

static int compare_block(const AVFrame *f, int x, int y)
{
    int sr = 0, sg = 0, sb = 0, errors = 0;
    for (int i = 0; i < 4; ++i)
    {
        int col = x + i % 2, row = y + i / 2;
        int r = (13 * (col + 2) + 37 * (row + 4) + 5) % 256;
        int g = (17 * (col + 2) + 71 * (row + 4) + 19) % 256;
        int b = (89 * (col + 2) + 5 * (row + 4) + 255) % 256;
        if (f->height == 66)
        {
            r = 19 * (x / 2) % 256;
            g = 27 * (y / 2) % 256;
            b = 7 * ((x + y) / 2) % 256;
        }
        sr += r;
        sg += g;
        sb += b;
        int luma = (47 * r + 157 * g + 16 * b + 128) / 256 + 16;
        errors += f->data[0][row * f->linesize[0] + col] != luma;
    }
    int r = sr / 4, g = sg / 4, b = sb / 4;
    const unsigned char *uv = f->data[1] + y / 2 * f->linesize[1] + x;
    errors += uv[0] != 128 + floor256(112 * b - 26 * r - 86 * g + 128);
    errors += uv[1] != 128 + floor256(112 * r - 102 * g - 10 * b + 128);
    return errors;
}

static void verify(AVFrame *frame)
{
    AVFrame *out = av_frame_alloc();
    require(out != NULL, "verification frame");
    out->format = AV_PIX_FMT_NV12;
    check_av(av_hwframe_transfer_data(out, frame, 0), "verification readback");
    require(out->width == frame->width && out->height == frame->height, "readback extent");
    int errors = 0;
    for (int y = 0; y < frame->height; y += 2)
        for (int x = 0; x < frame->width; x += 2)
            errors += compare_block(out, x, y);
    av_frame_free(&out);
    printf("%d mismatches / %d visible bytes\n", errors, frame->width * frame->height * 3 / 2);
    require(errors == 0, "visible bytes");
}

static void trial(const struct gpu *g, AVBufferRef *device, int w, int h, uint32_t format)
{
    AVHWDeviceContext *ctx = (AVHWDeviceContext *)device->data;
    VADisplay va = ((AVVAAPIDeviceContext *)ctx->hwctx)->display;
    AVBufferRef *pool = frame_pool(device, w, h);
    AVFrame *frame = av_frame_alloc();
    require(frame != NULL, "hardware frame");
    check_av(av_hwframe_get_buffer(pool, frame, 0), "acquire VA frame");
    transform(g, va, frame, format);
    if (h >= 128)
        encode(pool, frame);
    VASurfaceID surface = (VASurfaceID)(uintptr_t)frame->data[3];
    require(vaSyncSurface(va, surface) == VA_STATUS_SUCCESS, "encoder completion");
    verify(frame);
    av_frame_free(&frame);
    av_buffer_unref(&pool);
}

int main(int argc, char **argv)
{
    require(argc == 2, "supply one DRM render node");
    setbuf(stdout, NULL);
    struct gpu g = open_gpu(argv[1]);
    VADisplay va = vaGetDisplayDRM(g.fd);
    int major, minor;
    require(va && vaInitialize(va, &major, &minor) == VA_STATUS_SUCCESS, "VAAPI display");
    AVBufferRef *device = av_hwdevice_ctx_alloc(AV_HWDEVICE_TYPE_VAAPI);
    require(device != NULL, "VAAPI device");
    AVHWDeviceContext *ctx = (AVHWDeviceContext *)device->data;
    ((AVVAAPIDeviceContext *)ctx->hwctx)->display = va;
    check_av(av_hwdevice_ctx_init(device), "VAAPI init");
    trial(&g, device, 130, 66, DRM_FORMAT_ARGB8888);
    trial(&g, device, 130, 130, DRM_FORMAT_ARGB8888);
    trial(&g, device, 1280, 800, DRM_FORMAT_ARGB8888);
    trial(&g, device, 1280, 800, DRM_FORMAT_XRGB8888);
    av_buffer_unref(&device);
    require(vaTerminate(va) == VA_STATUS_SUCCESS, "terminate VA");
    close_gpu(&g);
    return 0;
}
