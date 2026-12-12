package dev.herdr.mobile.core.network

/**
 * One connection's zstd decoder. The daemon compresses every binary frame of a
 * connection on one stream and flushes each, so frames must be decoded in
 * order, each exactly once. Thread-safe: OkHttp decodes on its reader thread
 * while release may close from another.
 */
internal class ZstdStream private constructor(private var handle: Long) : AutoCloseable {

    /** The frame's bytes, or null when the stream is corrupt (reconnect). */
    @Synchronized
    fun decode(frame: ByteArray, sizeHint: Int = 0): ByteArray? {
        if (handle == 0L) return null
        return nativeDecode(handle, frame, sizeHint, MAX_FRAME_BYTES)
    }

    @Synchronized
    override fun close() {
        if (handle != 0L) nativeFree(handle)
        handle = 0L
    }

    companion object {
        /** Refuse to inflate one frame past this (a corrupt or hostile stream). */
        private const val MAX_FRAME_BYTES = 256 shl 20

        /** False on the JVM (unit tests) or a broken install: stay uncompressed. */
        val available: Boolean by lazy {
            try {
                System.loadLibrary("herdr_zstd")
                true
            } catch (_: UnsatisfiedLinkError) {
                false
            } catch (_: SecurityException) {
                false
            }
        }

        fun open(): ZstdStream? = if (available) nativeCreate().takeIf { it != 0L }?.let(::ZstdStream) else null

        @JvmStatic private external fun nativeCreate(): Long
        @JvmStatic private external fun nativeFree(handle: Long)
        @JvmStatic private external fun nativeDecode(handle: Long, frame: ByteArray, sizeHint: Int, maxBytes: Int): ByteArray?
    }
}
