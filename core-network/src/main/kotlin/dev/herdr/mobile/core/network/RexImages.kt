package dev.herdr.mobile.core.network

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import java.io.File
import java.nio.ByteBuffer
import java.util.Base64

/**
 * Images a Rex snapshot sends beside itself (docs/rex-backend-design.md,
 * side images): WebP (or the program's own PNG when smaller) cached on disk
 * by content hash, decoded to RGBA,
 * and put back into the engine with a Kitty root-frame edit.
 */
interface RexImageSource {
    /** Cached image file (WebP, or the program's own PNG) for [hash], or null. Off the main thread. */
    fun cached(hash: String): ByteArray?

    fun save(hash: String, webp: ByteArray)

    /** Straight (not premultiplied) RGBA of exactly [width]x[height], or null. */
    fun decode(webp: ByteArray, width: Int, height: Int): ByteArray?
}

private const val TAG = "HerdrImages"

/**
 * Disk cache under [dir]: an entry lives [ttlMs] after it was written (a day
 * by default), and the oldest go first once the total passes [maxBytes].
 */
class DiskRexImageCache(
    private val dir: File,
    private val ttlMs: Long = 24L * 60 * 60 * 1000,
    private val maxBytes: Long = 64L shl 20,
    private val now: () -> Long = System::currentTimeMillis,
) : RexImageSource {

    @Synchronized
    override fun cached(hash: String): ByteArray? {
        val file = entry(hash) ?: return null
        if (!file.isFile) return null
        if (now() - file.lastModified() > ttlMs) {
            file.delete()
            return null
        }
        return runCatching { file.readBytes() }
            .onFailure { android.util.Log.w(TAG, "image cache read failed", it) }
            .getOrNull()
    }

    @Synchronized
    override fun save(hash: String, webp: ByteArray) {
        val file = entry(hash) ?: return
        runCatching {
            dir.mkdirs()
            val temp = File(dir, "$hash.tmp")
            temp.writeBytes(webp)
            if (!temp.renameTo(file)) temp.delete()
        }.onFailure { android.util.Log.w(TAG, "image cache write failed", it) }
        prune()
    }

    override fun decode(webp: ByteArray, width: Int, height: Int): ByteArray? {
        val options = BitmapFactory.Options().apply {
            inPremultiplied = false
            inPreferredConfig = Bitmap.Config.ARGB_8888
        }
        val bitmap = BitmapFactory.decodeByteArray(webp, 0, webp.size, options) ?: return null
        return try {
            if (bitmap.width != width || bitmap.height != height || bitmap.config != Bitmap.Config.ARGB_8888) return null
            // ARGB_8888 is laid out R, G, B, A in memory.
            val rgba = ByteBuffer.allocate(width * height * 4)
            bitmap.copyPixelsToBuffer(rgba)
            rgba.array()
        } finally {
            bitmap.recycle()
        }
    }

    private fun prune() {
        val files = dir.listFiles { file -> file.name.endsWith(".img") } ?: return
        val time = now()
        var total = 0L
        for (file in files.sortedByDescending(File::lastModified)) {
            if (time - file.lastModified() > ttlMs || total + file.length() > maxBytes) {
                file.delete()
            } else {
                total += file.length()
            }
        }
    }

    /** Hashes are the daemon's hex digest; anything else never touches disk. */
    private fun entry(hash: String): File? =
        if (hash.length in 16..64 && hash.all { it in '0'..'9' || it in 'a'..'f' }) File(dir, "$hash.img") else null
}

/**
 * The Kitty root-frame edit that puts [rgba] back into image [id]: `X=1`
 * overwrites (the default alpha-blends), so the placements the snapshot kept
 * show the real pixels.
 */
internal fun rexImageFill(id: Int, width: Int, height: Int, rgba: ByteArray): ByteArray {
    val data = Base64.getEncoder().encode(rgba)
    val out = java.io.ByteArrayOutputStream(data.size + data.size / 4096 * 16 + 128)
    var offset = 0
    var first = true
    while (offset < data.size || first) {
        val end = minOf(offset + 4096, data.size)
        val more = if (end < data.size) 1 else 0
        val head = if (first) "a=f,r=1,X=1,f=32,s=$width,v=$height,i=$id,q=2,m=$more" else "m=$more"
        out.write("\u001b_G$head;".toByteArray())
        out.write(data, offset, end - offset)
        out.write("\u001b\\".toByteArray())
        offset = end
        first = false
    }
    return out.toByteArray()
}
