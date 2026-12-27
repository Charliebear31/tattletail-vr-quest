// Tattletail for Meta Quest 2: NativeActivity + OpenXR + GLES 3.2 + AAudio, no Java code. The game loop is
// vr/vr_app.c (shared with the PC simulator); this file gives it the headset, the controllers and the speakers.
//
// The APK holds no game files. The first start asks the player to confirm they own the game, then makes the folder
// for the files and says where it is: /sdcard/Tattletail (needs Android's "all files access"), else
// /sdcard/Android/data/<package>/files (needs no permission).
#include <EGL/egl.h>
#include <GLES3/gl32.h>
#include <GLES2/gl2ext.h>
#include <aaudio/AAudio.h>
#include <android/log.h>
#include <android_native_app_glue.h>
#include <jni.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>
#define XR_USE_PLATFORM_ANDROID
#define XR_USE_GRAPHICS_API_OPENGL_ES
#include <openxr/openxr.h>
#include <openxr/openxr_platform.h>
#include "../jg_core.h"
#include "../vr/vr_app.h"

#define TAG "tatquest"
static FILE* g_log;

static void say(int prio, const char* fmt, ...) {
    char s[1024];
    va_list a;
    va_start(a, fmt);
    vsnprintf(s, sizeof(s), fmt, a);
    va_end(a);
    __android_log_write(prio, TAG, s);
    if (g_log) { fprintf(g_log, "%s\n", s); fflush(g_log); }
}
#define INFO(...) say(ANDROID_LOG_INFO, __VA_ARGS__)
#define FAIL(...) say(ANDROID_LOG_ERROR, __VA_ARGS__)

void plat_log(int level, const char* msg) { say(level == 0 ? ANDROID_LOG_ERROR : level == 1 ? ANDROID_LOG_WARN : ANDROID_LOG_INFO, "%s", msg); }
uint64_t plat_time_ns(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint64_t)t.tv_sec * 1000000000ull + (uint64_t)t.tv_nsec;
}
uint64_t plat_time_ns_real(void) { return plat_time_ns(); }
void plat_random(uint8_t* out, uint32_t n) { arc4random_buf(out, n); }

static struct android_app* g_app;
static atomic_int g_quit;        // the activity is going away
static atomic_int g_paused;
static atomic_int g_game_done;   // the game thread returned

// ------------------------------------------------------------------ audio: a ring the game loop fills

#define RING 8192 // frames, a power of two (170 ms)
static int16_t g_ring[RING * 2];
static atomic_uint g_ring_w, g_ring_r;
static AAudioStream* g_stream;
static atomic_int g_audio_lost;

static aaudio_data_callback_result_t audio_cb(AAudioStream* s, void* user, void* data, int32_t frames) {
    (void)s; (void)user;
    int16_t* out = data;
    unsigned r = atomic_load_explicit(&g_ring_r, memory_order_relaxed);
    unsigned have = atomic_load_explicit(&g_ring_w, memory_order_acquire) - r;
    int32_t n = have < (unsigned)frames ? (int32_t)have : frames;
    for (int32_t i = 0; i < n; i++) memcpy(out + i * 2, g_ring + ((r + i) & (RING - 1)) * 2, 4);
    memset(out + n * 2, 0, (size_t)(frames - n) * 4);
    atomic_store_explicit(&g_ring_r, r + n, memory_order_release);
    return AAUDIO_CALLBACK_RESULT_CONTINUE;
}
static void audio_err(AAudioStream* s, void* user, aaudio_result_t e) { (void)s; (void)user; (void)e; atomic_store(&g_audio_lost, 1); }

static void audio_open(void) {
    AAudioStreamBuilder* b;
    if (AAudio_createStreamBuilder(&b) != AAUDIO_OK) return;
    AAudioStreamBuilder_setFormat(b, AAUDIO_FORMAT_PCM_I16);
    AAudioStreamBuilder_setChannelCount(b, 2);
    AAudioStreamBuilder_setSampleRate(b, 48000);
    AAudioStreamBuilder_setPerformanceMode(b, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
    AAudioStreamBuilder_setUsage(b, AAUDIO_USAGE_GAME);
    AAudioStreamBuilder_setDataCallback(b, audio_cb, NULL);
    AAudioStreamBuilder_setErrorCallback(b, audio_err, NULL);
    aaudio_result_t r = AAudioStreamBuilder_openStream(b, &g_stream);
    AAudioStreamBuilder_delete(b);
    if (r != AAUDIO_OK) { FAIL("AAudio: %s", AAudio_convertResultToText(r)); g_stream = NULL; return; }
    AAudioStream_requestStart(g_stream);
}

// Keeps about 45 ms ahead: three game frames at 72 Hz.
static void audio_fill(void) {
    if (atomic_exchange(&g_audio_lost, 0)) {
        if (g_stream) AAudioStream_close(g_stream);
        g_stream = NULL;
        audio_open();
    }
    unsigned w = atomic_load_explicit(&g_ring_w, memory_order_relaxed);
    unsigned have = w - atomic_load_explicit(&g_ring_r, memory_order_acquire);
    static int16_t mix[1024 * 2];
    while (g_stream && have < 2160) {
        unsigned n = 2160 - have;
        if (n > 1024) n = 1024;
        jg_core_audio(mix, n);
        for (unsigned i = 0; i < n; i++) memcpy(g_ring + ((w + i) & (RING - 1)) * 2, mix + i * 2, 4);
        w += n;
        have += n;
        atomic_store_explicit(&g_ring_w, w, memory_order_release);
    }
}

// ------------------------------------------------------------------ game files

static char g_data[512];  // the folder that holds data/tat.pak
static char g_own[512];   // this app's own folder on shared storage

static int has_data(const char* dir) {
    char p[600];
    struct stat st;
    snprintf(p, sizeof(p), "%s/data/tat.pak", dir);
    return stat(p, &st) == 0 && st.st_size > 0 && access(p, R_OK) == 0;
}
static int find_data(void) {
    const char* dirs[] = { "/sdcard/Tattletail", g_own };
    for (int i = 0; i < 2; i++)
        if (has_data(dirs[i])) { snprintf(g_data, sizeof(g_data), "%s", dirs[i]); return 1; }
    return 0;
}

// ------------------------------------------------------------------ first start

static int owned(void) {
    char p[600];
    snprintf(p, sizeof(p), "%s/owned.txt", g_app->activity->internalDataPath);
    return access(p, F_OK) == 0;
}
static void set_owned(void) {
    char p[600];
    snprintf(p, sizeof(p), "%s/owned.txt", g_app->activity->internalDataPath);
    FILE* f = fopen(p, "w");
    if (f) { fputs("the player confirmed they own Tattletail\n", f); fclose(f); }
}

static int make_tree(const char* dir) {
    char p[640];
    mkdir(dir, 0775);
    snprintf(p, sizeof(p), "%s/data", dir);
    mkdir(p, 0775);
    snprintf(p, sizeof(p), "%s/data/fonts", dir);
    mkdir(p, 0775);
    struct stat st;
    if (stat(p, &st) != 0 || !S_ISDIR(st.st_mode)) return 0;
    snprintf(p, sizeof(p), "%s/PUT GAME FILES HERE.txt", dir);
    FILE* f = fopen(p, "w");
    if (!f) return 0;
    fputs("Copy the data folder made from your own copy of Tattletail into this folder, so that it holds:\n"
          "  data/tat.pak\n  data/fonts/\n", f);
    fclose(f);
    return 1;
}
// The shared folder if the app may write there, its own folder otherwise.
static const char* make_folder(void) {
    return make_tree("/sdcard/Tattletail") ? "/sdcard/Tattletail" : (make_tree(g_own), g_own);
}

// Environment.isExternalStorageManager(); if not, opens the system page where the player allows it (once a start).
static void ask_file_access(void) {
    JNIEnv* e;
    if ((*g_app->activity->vm)->AttachCurrentThread(g_app->activity->vm, &e, NULL) != 0) return;
    jclass env = (*e)->FindClass(e, "android/os/Environment");
    jmethodID is = env ? (*e)->GetStaticMethodID(e, env, "isExternalStorageManager", "()Z") : NULL;
    int ok = is && (*e)->CallStaticBooleanMethod(e, env, is);
    if (is && !ok) {
        jobject act = g_app->activity->clazz;
        jclass ac = (*e)->GetObjectClass(e, act);
        jstring pkg = (*e)->CallObjectMethod(e, act, (*e)->GetMethodID(e, ac, "getPackageName", "()Ljava/lang/String;"));
        const char* pn = (*e)->GetStringUTFChars(e, pkg, NULL);
        char u[256];
        snprintf(u, sizeof(u), "package:%s", pn);
        (*e)->ReleaseStringUTFChars(e, pkg, pn);
        jclass uri = (*e)->FindClass(e, "android/net/Uri");
        jobject uo = (*e)->CallStaticObjectMethod(e, uri, (*e)->GetStaticMethodID(e, uri, "parse", "(Ljava/lang/String;)Landroid/net/Uri;"), (*e)->NewStringUTF(e, u));
        jclass ic = (*e)->FindClass(e, "android/content/Intent");
        jobject in = (*e)->NewObject(e, ic, (*e)->GetMethodID(e, ic, "<init>", "(Ljava/lang/String;Landroid/net/Uri;)V"),
                                     (*e)->NewStringUTF(e, "android.settings.MANAGE_APP_ALL_FILES_ACCESS_PERMISSION"), uo);
        (*e)->CallVoidMethod(e, act, (*e)->GetMethodID(e, ac, "startActivity", "(Landroid/content/Intent;)V"), in);
        INFO("asked for all files access");
    }
    if ((*e)->ExceptionCheck(e)) { (*e)->ExceptionDescribe(e); (*e)->ExceptionClear(e); }
    (*g_app->activity->vm)->DetachCurrentThread(g_app->activity->vm);
}

// ------------------------------------------------------------------ EGL (no window: everything goes to OpenXR)

static EGLDisplay g_dpy;
static EGLContext g_ctx;
static EGLConfig g_cfg;
static EGLSurface g_pb;

static int egl_init(void) {
    g_dpy = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    eglInitialize(g_dpy, NULL, NULL);
    const EGLint want[] = { EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT, EGL_SURFACE_TYPE, EGL_PBUFFER_BIT,
                            EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8, EGL_NONE };
    EGLint n = 0;
    if (!eglChooseConfig(g_dpy, want, &g_cfg, 1, &n) || n < 1) { FAIL("no EGL config"); return 0; }
    const EGLint ca[] = { EGL_CONTEXT_MAJOR_VERSION, 3, EGL_CONTEXT_MINOR_VERSION, 2, EGL_NONE };
    g_ctx = eglCreateContext(g_dpy, g_cfg, EGL_NO_CONTEXT, ca);
    const EGLint pa[] = { EGL_WIDTH, 16, EGL_HEIGHT, 16, EGL_NONE };
    g_pb = eglCreatePbufferSurface(g_dpy, g_cfg, pa);
    if (g_ctx == EGL_NO_CONTEXT || !eglMakeCurrent(g_dpy, g_pb, g_pb, g_ctx)) { FAIL("EGL context: %x", eglGetError()); return 0; }
    INFO("GL: %s / %s", glGetString(GL_RENDERER), glGetString(GL_VERSION));
    return 1;
}

// ------------------------------------------------------------------ OpenXR

static XrInstance g_inst;
static XrSystemId g_sys;
static XrSession g_ses;
static XrSpace g_local, g_view;
static XrSwapchain g_chain;
static XrSwapchainImageOpenGLESKHR g_images[8];
static uint32_t g_nimages;
static int g_ew, g_eh;
static int g_running, g_focused;
static int g_sharpen; // the headset's compositor can sharpen the picture
static XrActionSet g_set;
static XrAction g_a_grip, g_a_aim, g_a_trigger, g_a_squeeze, g_a_stick, g_a_click, g_a_primary, g_a_secondary, g_a_menu, g_a_buzz;
static XrPath g_side[2];
static XrSpace g_grip_space[2], g_aim_space[2];
static PFN_xrGetOpenGLESGraphicsRequirementsKHR p_requirements;
static PFN_xrRequestDisplayRefreshRateFB p_rate;
static PFN_xrPerfSettingsSetPerformanceLevelEXT p_perf;

static int ck(XrResult r, const char* what) {
    if (XR_SUCCEEDED(r)) return 1;
    char s[XR_MAX_RESULT_STRING_SIZE] = "?";
    if (g_inst) xrResultToString(g_inst, r, s);
    FAIL("OpenXR %s: %s (%d)", what, s, r);
    return 0;
}

static XrPath path(const char* s) { XrPath p = XR_NULL_PATH; xrStringToPath(g_inst, s, &p); return p; }

static XrAction action(XrActionType t, const char* name) {
    XrActionCreateInfo c = { XR_TYPE_ACTION_CREATE_INFO };
    c.actionType = t;
    snprintf(c.actionName, sizeof(c.actionName), "%s", name);
    snprintf(c.localizedActionName, sizeof(c.localizedActionName), "%s", name);
    c.countSubactionPaths = 2;
    c.subactionPaths = g_side;
    XrAction a = XR_NULL_HANDLE;
    ck(xrCreateAction(g_set, &c, &a), name);
    return a;
}

static int xr_init(void) {
    PFN_xrInitializeLoaderKHR init = NULL;
    xrGetInstanceProcAddr(XR_NULL_HANDLE, "xrInitializeLoaderKHR", (PFN_xrVoidFunction*)&init);
    if (init) {
        XrLoaderInitInfoAndroidKHR li = { XR_TYPE_LOADER_INIT_INFO_ANDROID_KHR };
        li.applicationVM = g_app->activity->vm;
        li.applicationContext = g_app->activity->clazz;
        init((const XrLoaderInitInfoBaseHeaderKHR*)&li);
    }
    static XrExtensionProperties ep[256];
    uint32_t n = 0;
    xrEnumerateInstanceExtensionProperties(NULL, 0, &n, NULL);
    if (n > 256) n = 256;
    for (uint32_t i = 0; i < n; i++) ep[i].type = XR_TYPE_EXTENSION_PROPERTIES;
    xrEnumerateInstanceExtensionProperties(NULL, n, &n, ep);
    const char* use[8];
    uint32_t nuse = 0;
    use[nuse++] = XR_KHR_OPENGL_ES_ENABLE_EXTENSION_NAME;
    use[nuse++] = XR_KHR_ANDROID_CREATE_INSTANCE_EXTENSION_NAME;
    int rate = 0, perf = 0;
    for (uint32_t i = 0; i < n; i++) {
        if (!strcmp(ep[i].extensionName, XR_FB_COMPOSITION_LAYER_SETTINGS_EXTENSION_NAME)) { use[nuse++] = XR_FB_COMPOSITION_LAYER_SETTINGS_EXTENSION_NAME; g_sharpen = 1; }
        if (!strcmp(ep[i].extensionName, XR_FB_DISPLAY_REFRESH_RATE_EXTENSION_NAME)) { use[nuse++] = XR_FB_DISPLAY_REFRESH_RATE_EXTENSION_NAME; rate = 1; }
        if (!strcmp(ep[i].extensionName, XR_EXT_PERFORMANCE_SETTINGS_EXTENSION_NAME)) { use[nuse++] = XR_EXT_PERFORMANCE_SETTINGS_EXTENSION_NAME; perf = 1; }
    }
    XrInstanceCreateInfoAndroidKHR ai = { XR_TYPE_INSTANCE_CREATE_INFO_ANDROID_KHR };
    ai.applicationVM = g_app->activity->vm;
    ai.applicationActivity = g_app->activity->clazz;
    XrInstanceCreateInfo ci = { XR_TYPE_INSTANCE_CREATE_INFO, &ai };
    snprintf(ci.applicationInfo.applicationName, XR_MAX_APPLICATION_NAME_SIZE, "Tattletail VR");
    ci.applicationInfo.applicationVersion = 1;
    ci.applicationInfo.apiVersion = XR_MAKE_VERSION(1, 0, 34);
    ci.enabledExtensionCount = nuse;
    ci.enabledExtensionNames = use;
    if (!ck(xrCreateInstance(&ci, &g_inst), "create instance")) return 0;
    xrGetInstanceProcAddr(g_inst, "xrGetOpenGLESGraphicsRequirementsKHR", (PFN_xrVoidFunction*)&p_requirements);
    if (rate) xrGetInstanceProcAddr(g_inst, "xrRequestDisplayRefreshRateFB", (PFN_xrVoidFunction*)&p_rate);
    if (perf) xrGetInstanceProcAddr(g_inst, "xrPerfSettingsSetPerformanceLevelEXT", (PFN_xrVoidFunction*)&p_perf);

    XrSystemGetInfo si = { XR_TYPE_SYSTEM_GET_INFO };
    si.formFactor = XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY;
    if (!ck(xrGetSystem(g_inst, &si, &g_sys), "get system")) return 0;
    XrSystemProperties sp = { XR_TYPE_SYSTEM_PROPERTIES };
    xrGetSystemProperties(g_inst, g_sys, &sp);
    INFO("headset: %s", sp.systemName);
    XrGraphicsRequirementsOpenGLESKHR gr = { XR_TYPE_GRAPHICS_REQUIREMENTS_OPENGL_ES_KHR };
    p_requirements(g_inst, g_sys, &gr);
    XrGraphicsBindingOpenGLESAndroidKHR gb = { XR_TYPE_GRAPHICS_BINDING_OPENGL_ES_ANDROID_KHR };
    gb.display = g_dpy;
    gb.config = g_cfg;
    gb.context = g_ctx;
    XrSessionCreateInfo sc = { XR_TYPE_SESSION_CREATE_INFO, &gb };
    sc.systemId = g_sys;
    if (!ck(xrCreateSession(g_inst, &sc, &g_ses), "create session")) return 0;
    XrReferenceSpaceCreateInfo rs = { XR_TYPE_REFERENCE_SPACE_CREATE_INFO };
    rs.poseInReferenceSpace.orientation.w = 1;
    rs.referenceSpaceType = XR_REFERENCE_SPACE_TYPE_LOCAL;
    if (!ck(xrCreateReferenceSpace(g_ses, &rs, &g_local), "local space")) return 0;
    rs.referenceSpaceType = XR_REFERENCE_SPACE_TYPE_VIEW;
    if (!ck(xrCreateReferenceSpace(g_ses, &rs, &g_view), "view space")) return 0;

    XrViewConfigurationView vc[2] = { { XR_TYPE_VIEW_CONFIGURATION_VIEW }, { XR_TYPE_VIEW_CONFIGURATION_VIEW } };
    uint32_t nv = 0;
    if (!ck(xrEnumerateViewConfigurationViews(g_inst, g_sys, XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO, 2, &nv, vc), "views")) return 0;
    // The eye size of the Picture option (vr_app.c), of the recommended size.
    float part;
    int samples;
    vr_app_picture(g_app->activity->internalDataPath, &part, &samples);
    float chosen = part;
    char gp[600];
    snprintf(gp, sizeof(gp), "%s/test_gfx", g_own);
    FILE* sf = fopen(gp, "r");
    if (sf) { if (fscanf(sf, "%f", &part) != 1 || part < 0.3f || part > 1.2f) part = chosen; fclose(sf); }
    g_ew = (int)(vc[0].recommendedImageRectWidth * part) & ~7;
    g_eh = (int)(vc[0].recommendedImageRectHeight * part) & ~7;
    XrSwapchainCreateInfo wc = { XR_TYPE_SWAPCHAIN_CREATE_INFO };
    wc.usageFlags = XR_SWAPCHAIN_USAGE_COLOR_ATTACHMENT_BIT | XR_SWAPCHAIN_USAGE_SAMPLED_BIT;
    wc.format = GL_SRGB8_ALPHA8;
    wc.sampleCount = 1;
    wc.width = g_ew;
    wc.height = g_eh;
    wc.faceCount = 1;
    wc.arraySize = 2;
    wc.mipCount = 1;
    if (!ck(xrCreateSwapchain(g_ses, &wc, &g_chain), "swapchain")) return 0;
    for (int i = 0; i < 8; i++) g_images[i].type = XR_TYPE_SWAPCHAIN_IMAGE_OPENGL_ES_KHR;
    if (!ck(xrEnumerateSwapchainImages(g_chain, 8, &g_nimages, (XrSwapchainImageBaseHeader*)g_images), "swapchain images")) return 0;
    INFO("eyes %dx%d (recommended %ux%u), %u images", g_ew, g_eh, vc[0].recommendedImageRectWidth, vc[0].recommendedImageRectHeight, g_nimages);

    XrActionSetCreateInfo as = { XR_TYPE_ACTION_SET_CREATE_INFO };
    strcpy(as.actionSetName, "game");
    strcpy(as.localizedActionSetName, "Game");
    if (!ck(xrCreateActionSet(g_inst, &as, &g_set), "action set")) return 0;
    g_side[0] = path("/user/hand/left");
    g_side[1] = path("/user/hand/right");
    g_a_grip = action(XR_ACTION_TYPE_POSE_INPUT, "grip_pose");
    g_a_aim = action(XR_ACTION_TYPE_POSE_INPUT, "aim_pose");
    g_a_trigger = action(XR_ACTION_TYPE_FLOAT_INPUT, "trigger");
    g_a_squeeze = action(XR_ACTION_TYPE_FLOAT_INPUT, "squeeze");
    g_a_stick = action(XR_ACTION_TYPE_VECTOR2F_INPUT, "stick");
    g_a_click = action(XR_ACTION_TYPE_BOOLEAN_INPUT, "stick_click");
    g_a_primary = action(XR_ACTION_TYPE_BOOLEAN_INPUT, "primary");
    g_a_secondary = action(XR_ACTION_TYPE_BOOLEAN_INPUT, "secondary");
    g_a_menu = action(XR_ACTION_TYPE_BOOLEAN_INPUT, "menu");
    g_a_buzz = action(XR_ACTION_TYPE_VIBRATION_OUTPUT, "buzz");
#define L "/user/hand/left"
#define R "/user/hand/right"
    XrActionSuggestedBinding b[] = {
        { g_a_grip, path(L "/input/grip/pose") }, { g_a_grip, path(R "/input/grip/pose") },
        { g_a_aim, path(L "/input/aim/pose") }, { g_a_aim, path(R "/input/aim/pose") },
        { g_a_trigger, path(L "/input/trigger/value") }, { g_a_trigger, path(R "/input/trigger/value") },
        { g_a_squeeze, path(L "/input/squeeze/value") }, { g_a_squeeze, path(R "/input/squeeze/value") },
        { g_a_stick, path(L "/input/thumbstick") }, { g_a_stick, path(R "/input/thumbstick") },
        { g_a_click, path(L "/input/thumbstick/click") }, { g_a_click, path(R "/input/thumbstick/click") },
        { g_a_primary, path(L "/input/x/click") }, { g_a_primary, path(R "/input/a/click") },
        { g_a_secondary, path(L "/input/y/click") }, { g_a_secondary, path(R "/input/b/click") },
        { g_a_menu, path(L "/input/menu/click") },
        { g_a_buzz, path(L "/output/haptic") }, { g_a_buzz, path(R "/output/haptic") },
    };
#undef L
#undef R
    XrInteractionProfileSuggestedBinding sb = { XR_TYPE_INTERACTION_PROFILE_SUGGESTED_BINDING };
    sb.interactionProfile = path("/interaction_profiles/oculus/touch_controller");
    sb.suggestedBindings = b;
    sb.countSuggestedBindings = sizeof(b) / sizeof(b[0]);
    if (!ck(xrSuggestInteractionProfileBindings(g_inst, &sb), "bindings")) return 0;
    XrSessionActionSetsAttachInfo at = { XR_TYPE_SESSION_ACTION_SETS_ATTACH_INFO };
    at.countActionSets = 1;
    at.actionSets = &g_set;
    if (!ck(xrAttachSessionActionSets(g_ses, &at), "attach actions")) return 0;
    for (int i = 0; i < 2; i++) {
        XrActionSpaceCreateInfo s = { XR_TYPE_ACTION_SPACE_CREATE_INFO };
        s.subactionPath = g_side[i];
        s.poseInActionSpace.orientation.w = 1;
        s.action = g_a_grip;
        xrCreateActionSpace(g_ses, &s, &g_grip_space[i]);
        s.action = g_a_aim;
        xrCreateActionSpace(g_ses, &s, &g_aim_space[i]);
    }
    return 1;
}

// Returns 0 when the session is over.
static int xr_events(void) {
    XrEventDataBuffer ev = { XR_TYPE_EVENT_DATA_BUFFER };
    while (xrPollEvent(g_inst, &ev) == XR_SUCCESS) {
        if (ev.type == XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED) {
            XrSessionState st = ((XrEventDataSessionStateChanged*)&ev)->state;
            INFO("session state %d", st);
            int was = g_focused;
            g_focused = st == XR_SESSION_STATE_FOCUSED;
            if (was != g_focused && g_data[0]) jg_core_app_focus(g_focused);
            if (st == XR_SESSION_STATE_READY) {
                XrSessionBeginInfo bi = { XR_TYPE_SESSION_BEGIN_INFO };
                bi.primaryViewConfigurationType = XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO;
                if (ck(xrBeginSession(g_ses, &bi), "begin")) g_running = 1;
                if (p_rate) ck(p_rate(g_ses, 72.0f), "72 Hz");
                if (p_perf) {
                    p_perf(g_ses, XR_PERF_SETTINGS_DOMAIN_CPU_EXT, XR_PERF_SETTINGS_LEVEL_SUSTAINED_HIGH_EXT);
                    p_perf(g_ses, XR_PERF_SETTINGS_DOMAIN_GPU_EXT, XR_PERF_SETTINGS_LEVEL_SUSTAINED_HIGH_EXT);
                }
            } else if (st == XR_SESSION_STATE_STOPPING) {
                g_running = 0;
                xrEndSession(g_ses);
            } else if (st == XR_SESSION_STATE_EXITING || st == XR_SESSION_STATE_LOSS_PENDING) return 0;
        } else if (ev.type == XR_TYPE_EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING) {
            vr_app_recentre(); // the player held the Oculus button
        } else if (ev.type == XR_TYPE_EVENT_DATA_INSTANCE_LOSS_PENDING) return 0;
        ev = (XrEventDataBuffer){ XR_TYPE_EVENT_DATA_BUFFER };
    }
    return 1;
}

// OpenXR (right-handed, -z forward) -> the engine's space.
static V3 to_v(XrVector3f p) { return v3(p.x, p.y, -p.z); }
static Q4 to_q(XrQuaternionf q) { return q4(-q.x, -q.y, q.z, q.w); }

static float get_f(XrAction a, int i) {
    XrActionStateGetInfo gi = { XR_TYPE_ACTION_STATE_GET_INFO, NULL, a, g_side[i] };
    XrActionStateFloat s = { XR_TYPE_ACTION_STATE_FLOAT };
    return xrGetActionStateFloat(g_ses, &gi, &s) == XR_SUCCESS && s.isActive ? s.currentState : 0;
}
static int get_b(XrAction a, int i) {
    XrActionStateGetInfo gi = { XR_TYPE_ACTION_STATE_GET_INFO, NULL, a, g_side[i] };
    XrActionStateBoolean s = { XR_TYPE_ACTION_STATE_BOOLEAN };
    return xrGetActionStateBoolean(g_ses, &gi, &s) == XR_SUCCESS && s.isActive && s.currentState;
}

#define POSE_OK (XR_SPACE_LOCATION_POSITION_VALID_BIT | XR_SPACE_LOCATION_ORIENTATION_VALID_BIT)

static void read_hands(VrFrame* in, XrTime t) {
    XrActiveActionSet aa = { g_set, XR_NULL_PATH };
    XrActionsSyncInfo si = { XR_TYPE_ACTIONS_SYNC_INFO };
    si.countActiveActionSets = 1;
    si.activeActionSets = &aa;
    xrSyncActions(g_ses, &si);
    for (int i = 0; i < 2; i++) {
        VrHandState* h = &in->hand[i];
        memset(h, 0, sizeof(*h));
        h->grip_q = h->aim_q = qid();
        XrSpaceLocation g = { XR_TYPE_SPACE_LOCATION }, a = { XR_TYPE_SPACE_LOCATION };
        xrLocateSpace(g_grip_space[i], g_local, t, &g);
        xrLocateSpace(g_aim_space[i], g_local, t, &a);
        if ((g.locationFlags & POSE_OK) == POSE_OK && (a.locationFlags & POSE_OK) == POSE_OK) {
            h->valid = 1;
            h->grip_p = to_v(g.pose.position);
            h->grip_q = to_q(g.pose.orientation);
            h->aim_p = to_v(a.pose.position);
            h->aim_q = to_q(a.pose.orientation);
        }
        h->trigger = get_f(g_a_trigger, i);
        h->grip = get_f(g_a_squeeze, i);
        XrActionStateGetInfo gi = { XR_TYPE_ACTION_STATE_GET_INFO, NULL, g_a_stick, g_side[i] };
        XrActionStateVector2f s = { XR_TYPE_ACTION_STATE_VECTOR2F };
        if (xrGetActionStateVector2f(g_ses, &gi, &s) == XR_SUCCESS && s.isActive) { h->sx = s.currentState.x; h->sy = s.currentState.y; }
        h->buttons = (get_b(g_a_primary, i) ? HB_PRIMARY : 0) | (get_b(g_a_secondary, i) ? HB_SECONDARY : 0)
                   | (get_b(g_a_click, i) ? HB_STICK : 0) | (i == 0 && get_b(g_a_menu, i) ? HB_MENU : 0);
    }
}

// ------------------------------------------------------------------ the game thread

static int g_started; // the core runs
static int g_failed;

static void start_core(void) {
    INFO("game files: %s", g_data);
    jg_core_set_save_root(g_app->activity->internalDataPath);
    // Testing over adb: a file test_boot in the app's folder holds a boot line (as the simulator's -boot).
    char bp[600], kv[300] = "JG_BOOT=";
    snprintf(bp, sizeof(bp), "%s/test_boot", g_own);
    FILE* bf = fopen(bp, "r");
    if (bf) {
        if (fgets(kv + 8, sizeof(kv) - 8, bf)) { kv[strcspn(kv, "\r\n")] = 0; jg_core_set_env(kv); INFO("test boot: %s", kv + 8); }
        fclose(bf);
    }
    // The brightness chosen on the PC copy (brightness.txt, written by tools/make-data.ps1).
    char br[600], bv[64] = "JG_BRIGHTNESS=";
    snprintf(br, sizeof(br), "%s/data/brightness.txt", g_data);
    FILE* brf = fopen(br, "r");
    if (brf) {
        if (fgets(bv + 14, sizeof(bv) - 14, brf)) { bv[strcspn(bv, "\r\n")] = 0; jg_core_set_env(bv); INFO("PC brightness: %s", bv + 14); }
        fclose(brf);
    }
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    if (jg_core_init(g_data) != 0 || jg_core_start(1280, 720) == 0) { FAIL("the game failed to start"); g_failed = 1; return; }
    g_started = 1;
    audio_open();
}

static void* game_thread(void* arg) {
    (void)arg;
    if (!egl_init() || !xr_init()) goto done;
    vr_app_init(g_app->activity->internalDataPath);
    // Testing over adb: a file test_gfx in the app's folder holds "scale msaa switches" (scale of the recommended size).
    float scale = 0;
    int msaa;
    float unused;
    vr_app_picture(g_app->activity->internalDataPath, &unused, &msaa);
    char tp[600];
    snprintf(tp, sizeof(tp), "%s/test_gfx", g_own);
    FILE* tf = fopen(tp, "r");
    if (tf) {
        extern char gfx_vr_test[128];
        if (fscanf(tf, "%f %d %127[^\n]", &scale, &msaa, gfx_vr_test) < 2) scale = 0;
        fclose(tf);
        INFO("test gfx: scale %.2f msaa %d %s", scale, msaa, gfx_vr_test);
    }
    if (!gfx_vr_init(1280, 720, g_ew, g_eh, msaa)) { FAIL("renderer failed"); goto done; }
    XrTime last = 0;
    // A file test_skip_setup in the app's folder (put there over adb) passes the first page, for testing without hands.
    char skip[600];
    snprintf(skip, sizeof(skip), "%s/test_skip_setup", g_own);
    // With the game's files in place there is nothing to ask: it goes straight into the game.
    int asked = 0, confirmed = owned() || access(skip, F_OK) == 0 || find_data();
    const char* folder = g_own;
    uint64_t next_look = 0, t_stat = plat_time_ns(), work = 0, worst = 0;
    int frames = 0;
    while (!atomic_load(&g_quit)) {
        if (!xr_events()) break;
        if (!g_running) { usleep(20000); last = 0; continue; }
        XrFrameWaitInfo wi = { XR_TYPE_FRAME_WAIT_INFO };
        XrFrameState fs = { XR_TYPE_FRAME_STATE };
        if (!ck(xrWaitFrame(g_ses, &wi, &fs), "wait frame")) break;
        XrFrameBeginInfo bi = { XR_TYPE_FRAME_BEGIN_INFO };
        xrBeginFrame(g_ses, &bi);
        uint64_t t0 = plat_time_ns();

        XrView views[2] = { { XR_TYPE_VIEW }, { XR_TYPE_VIEW } };
        XrViewState vs = { XR_TYPE_VIEW_STATE };
        XrViewLocateInfo vl = { XR_TYPE_VIEW_LOCATE_INFO };
        vl.viewConfigurationType = XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO;
        vl.displayTime = fs.predictedDisplayTime;
        vl.space = g_local;
        uint32_t nv = 0;
        xrLocateViews(g_ses, &vl, &vs, 2, &nv, views);
        int tracked = nv == 2 && (vs.viewStateFlags & XR_VIEW_STATE_ORIENTATION_VALID_BIT);

        XrCompositionLayerProjectionView pv[2];
        XrCompositionLayerProjection layer = { XR_TYPE_COMPOSITION_LAYER_PROJECTION };
        const XrCompositionLayerBaseHeader* layers[1] = { (const XrCompositionLayerBaseHeader*)&layer };
        int drew = 0;
        if (tracked && fs.shouldRender) {
            VrFrame in;
            memset(&in, 0, sizeof(in));
            in.dt = last ? (float)((double)(fs.predictedDisplayTime - last) * 1e-9) : 1.0f / 72.0f;
            last = fs.predictedDisplayTime;
            in.head_valid = 1;
            // The head: midway between the eyes.
            V3 p0 = to_v(views[0].pose.position), p1 = to_v(views[1].pose.position);
            in.head_p = v3mul(v3add(p0, p1), 0.5f);
            XrSpaceLocation hl = { XR_TYPE_SPACE_LOCATION };
            xrLocateSpace(g_view, g_local, fs.predictedDisplayTime, &hl);
            in.head_q = (hl.locationFlags & XR_SPACE_LOCATION_ORIENTATION_VALID_BIT) ? to_q(hl.pose.orientation) : to_q(views[0].pose.orientation);
            Q4 inv = qconj(in.head_q);
            for (int e = 0; e < 2; e++) {
                in.eye[e].pos = qrot(inv, v3sub(e ? p1 : p0, in.head_p));
                in.eye[e].rot = qmul(inv, to_q(views[e].pose.orientation));
                in.eye[e].tl = tanf(views[e].fov.angleLeft);
                in.eye[e].tr = tanf(views[e].fov.angleRight);
                in.eye[e].tu = tanf(views[e].fov.angleUp);
                in.eye[e].td = tanf(views[e].fov.angleDown);
            }
            read_hands(&in, fs.predictedDisplayTime);

            if (confirmed && !g_started && !g_failed && t0 >= next_look) {
                next_look = t0 + 1000000000ull;
                if (find_data()) start_core();
                else {
                    folder = make_folder();
                    if (!asked && strcmp(folder, g_own) == 0) { asked = 1; ask_file_access(); }
                }
            }
            VrHaptics hap;
            memset(&hap, 0, sizeof(hap));
            if (g_started) {
                if (!vr_app_frame(&in, &hap)) atomic_store(&g_quit, 1);
                if (jg_core_dead()) { FAIL("the game stopped"); g_started = 0; g_failed = 1; }
            }
            if (!g_started) {
                static const char* const broken[] = { "THE GAME STOPPED", "", "RESTART THE APP.", "IF IT HAPPENS AGAIN, COPY THE GAME FILES AGAIN." };
                if (g_failed) vr_app_message(&in, broken, 4);
                else {
                    int act = vr_app_setup(&in, confirmed, folder);
                    if (act == 1) { confirmed = 1; set_owned(); next_look = 0; INFO("the player owns the game"); }
                    else if (act == 2) atomic_store(&g_quit, 1);
                }
            }
            uint32_t idx = 0;
            XrSwapchainImageAcquireInfo ac = { XR_TYPE_SWAPCHAIN_IMAGE_ACQUIRE_INFO };
            XrSwapchainImageWaitInfo iw = { XR_TYPE_SWAPCHAIN_IMAGE_WAIT_INFO };
            iw.timeout = XR_INFINITE_DURATION;
            if (ck(xrAcquireSwapchainImage(g_chain, &ac, &idx), "acquire") && ck(xrWaitSwapchainImage(g_chain, &iw), "wait image")) {
                vr_app_resolve(g_images[idx].image, 1);
                glFlush();
                XrSwapchainImageReleaseInfo rl = { XR_TYPE_SWAPCHAIN_IMAGE_RELEASE_INFO };
                xrReleaseSwapchainImage(g_chain, &rl);
                for (int e = 0; e < 2; e++) {
                    pv[e] = (XrCompositionLayerProjectionView){ XR_TYPE_COMPOSITION_LAYER_PROJECTION_VIEW };
                    pv[e].pose = views[e].pose;
                    pv[e].fov = views[e].fov;
                    pv[e].subImage.swapchain = g_chain;
                    pv[e].subImage.imageRect.extent.width = g_ew;
                    pv[e].subImage.imageRect.extent.height = g_eh;
                    pv[e].subImage.imageArrayIndex = e;
                }
                static XrCompositionLayerSettingsFB sharp = { XR_TYPE_COMPOSITION_LAYER_SETTINGS_FB, NULL,
                    XR_COMPOSITION_LAYER_SETTINGS_QUALITY_SHARPENING_BIT_FB };
                if (g_sharpen) layer.next = &sharp;
                layer.space = g_local;
                layer.viewCount = 2;
                layer.views = pv;
                drew = 1;
            }
            for (int i = 0; i < 2; i++) {
                if (hap.amplitude[i] <= 0) continue;
                XrHapticActionInfo hi = { XR_TYPE_HAPTIC_ACTION_INFO, NULL, g_a_buzz, g_side[i] };
                XrHapticVibration hv = { XR_TYPE_HAPTIC_VIBRATION };
                hv.amplitude = hap.amplitude[i];
                hv.duration = (XrDuration)(hap.seconds[i] * 1e9f);
                hv.frequency = XR_FREQUENCY_UNSPECIFIED;
                xrApplyHapticFeedback(g_ses, &hi, (const XrHapticBaseHeader*)&hv);
            }
        }
        if (g_started) audio_fill();
        uint64_t used = plat_time_ns() - t0;
        work += used;
        if (used > worst) worst = used;
        XrFrameEndInfo ei = { XR_TYPE_FRAME_END_INFO };
        ei.displayTime = fs.predictedDisplayTime;
        ei.environmentBlendMode = XR_ENVIRONMENT_BLEND_MODE_OPAQUE;
        ei.layerCount = drew ? 1 : 0;
        ei.layers = layers;
        ck(xrEndFrame(g_ses, &ei), "end frame");
        if (++frames == 360) {
            uint64_t now = plat_time_ns();
            float ms[3], draws;
            vr_app_times(ms, &draws);
            INFO("fps %.1f, game thread %.2f ms a frame (logic %.2f, draw list %.2f, GL %.2f, %.0f draws), worst %.1f",
                 360e9 / (double)(now - t_stat), (double)work / 360e6, ms[0], ms[1], ms[2], draws, (double)worst / 1e6);
            t_stat = now;
            work = worst = 0;
            frames = 0;
        }
    }
done:
    if (g_stream) { AAudioStream_requestStop(g_stream); AAudioStream_close(g_stream); g_stream = NULL; }
    if (g_started) jg_core_quit();
    if (g_ses) xrDestroySession(g_ses);
    if (g_inst) xrDestroyInstance(g_inst);
    INFO("game thread ends");
    atomic_store(&g_game_done, 1);
    if (!atomic_load(&g_quit)) ANativeActivity_finish(g_app->activity);
    return NULL;
}

static void on_cmd(struct android_app* app, int32_t cmd) {
    (void)app;
    if (cmd == APP_CMD_PAUSE || cmd == APP_CMD_RESUME) {
        atomic_store(&g_paused, cmd == APP_CMD_PAUSE);
        // No sound while the player is in the system menu or has taken the headset off.
        if (g_stream) { if (cmd == APP_CMD_PAUSE) AAudioStream_requestPause(g_stream); else AAudioStream_requestStart(g_stream); }
    }
}

void android_main(struct android_app* app) {
    g_app = app;
    app->onAppCmd = on_cmd;
    snprintf(g_own, sizeof(g_own), "%s", app->activity->externalDataPath ? app->activity->externalDataPath : "/sdcard/Android/data/com.tatport.tattletail/files");
    char p[600];
    snprintf(p, sizeof(p), "%s/log.txt", g_own);
    g_log = fopen(p, "w");
    INFO("Tattletail VR starts");
    // The translated game recurses deeply: its thread needs a big stack.
    pthread_attr_t a;
    pthread_attr_init(&a);
    pthread_attr_setstacksize(&a, 256u << 20);
    pthread_t t;
    if (pthread_create(&t, &a, game_thread, NULL) != 0) { FAIL("no game thread"); return; }
    while (!app->destroyRequested) {
        int ev;
        struct android_poll_source* src;
        if (ALooper_pollOnce(100, NULL, &ev, (void**)&src) >= 0 && src) src->process(app, src);
        if (atomic_load(&g_game_done)) ANativeActivity_finish(app->activity);
    }
    atomic_store(&g_quit, 1);
    pthread_join(t, NULL);
    if (g_log) fclose(g_log);
    // The core keeps static state: the next start needs a new process.
    exit(0);
}
