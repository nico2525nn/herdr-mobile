// JNI wrapper over the vendored zstd decoder (vendor/zstd, BSD). One
// ZSTD_DStream per terminal connection: the daemon compresses every frame of a
// connection on one stream and flushes each, so each frame decodes completely
// with the window of the frames before it.
#include <jni.h>
#include <stdint.h>
#include <stdlib.h>

#define ZSTD_STATIC_LINKING_ONLY
#include "zstd.h"

// The daemon's window (level 3: 2 MiB, at most 8 MiB); refuse anything wider.
#define WINDOW_LOG_MAX 23

JNIEXPORT jlong JNICALL
Java_dev_herdr_mobile_core_network_ZstdStream_nativeCreate(JNIEnv *env, jclass clazz) {
    (void)env;
    (void)clazz;
    ZSTD_DStream *stream = ZSTD_createDStream();
    if (stream == NULL) return 0;
    if (ZSTD_isError(ZSTD_DCtx_setParameter(stream, ZSTD_d_windowLogMax, WINDOW_LOG_MAX))) {
        ZSTD_freeDStream(stream);
        return 0;
    }
    return (jlong)(intptr_t)stream;
}

JNIEXPORT void JNICALL
Java_dev_herdr_mobile_core_network_ZstdStream_nativeFree(JNIEnv *env, jclass clazz, jlong handle) {
    (void)env;
    (void)clazz;
    ZSTD_freeDStream((ZSTD_DStream *)(intptr_t)handle);
}

// Decodes one flushed frame. Returns the bytes, or null when the stream is
// corrupt or the output would pass maxBytes (the connection must restart).
JNIEXPORT jbyteArray JNICALL
Java_dev_herdr_mobile_core_network_ZstdStream_nativeDecode(
    JNIEnv *env, jclass clazz, jlong handle, jbyteArray frame, jint sizeHint, jint maxBytes) {
    (void)clazz;
    ZSTD_DStream *stream = (ZSTD_DStream *)(intptr_t)handle;
    jsize length = (*env)->GetArrayLength(env, frame);
    jbyte *input = (*env)->GetByteArrayElements(env, frame, NULL);
    if (input == NULL) return NULL;

    size_t capacity = sizeHint > 0 ? (size_t)sizeHint : (size_t)length * 4 + 256;
    if (capacity > (size_t)maxBytes) capacity = (size_t)maxBytes;
    uint8_t *out = malloc(capacity);
    ZSTD_inBuffer in = {input, (size_t)length, 0};
    ZSTD_outBuffer sink = {out, capacity, 0};
    int failed = out == NULL;
    while (!failed) {
        size_t rc = ZSTD_decompressStream(stream, &sink, &in);
        if (ZSTD_isError(rc)) {
            failed = 1;
            break;
        }
        // Done once the input is consumed and the decoder had room left: a
        // full output buffer may still hold back flushed bytes.
        if (in.pos == in.size && sink.pos < sink.size) break;
        if (sink.pos == sink.size) {
            if (capacity >= (size_t)maxBytes) {
                failed = 1;
                break;
            }
            size_t grown = capacity * 2 > (size_t)maxBytes ? (size_t)maxBytes : capacity * 2;
            uint8_t *bigger = realloc(out, grown);
            if (bigger == NULL) {
                failed = 1;
                break;
            }
            out = bigger;
            capacity = grown;
            sink.dst = out;
            sink.size = capacity;
        }
    }
    (*env)->ReleaseByteArrayElements(env, frame, input, JNI_ABORT);
    jbyteArray result = NULL;
    if (!failed) {
        result = (*env)->NewByteArray(env, (jsize)sink.pos);
        if (result != NULL) (*env)->SetByteArrayRegion(env, result, 0, (jsize)sink.pos, (const jbyte *)out);
    }
    free(out);
    return result;
}
