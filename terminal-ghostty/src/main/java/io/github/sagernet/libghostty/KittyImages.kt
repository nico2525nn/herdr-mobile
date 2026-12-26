package io.github.sagernet.libghostty

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.RectF
import android.util.LruCache
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.max

/** The Kitty images on screen, decoded and placed in grid pixels. */
internal class KittyImages {
    private class Placed(
        val bitmap: Bitmap,
        val source: Rect,
        val dest: RectF,
        val layer: Int,
        val z: Int,
    )

    private data class Key(val imageId: Int, val generation: Long)

    private var visible: List<Placed> = emptyList()
    private val paint = Paint(Paint.FILTER_BITMAP_FLAG)
    private val cache = object : LruCache<Key, Bitmap>(64 * 1024 * 1024) {
        override fun sizeOf(key: Key, value: Bitmap): Int = value.byteCount
    }

    val count: Int get() = visible.size

    fun isEmpty(): Boolean = visible.isEmpty()

    /** Layers: 0 below cell backgrounds, 1 below text, 2 above text. */
    fun hasLayer(layer: Int): Boolean = visible.any { it.layer == layer }

    fun clear() {
        visible = emptyList()
        cache.evictAll()
    }

    fun update(handle: Long, cellWidth: Float, cellHeight: Int) {
        val placements = GhosttyVt.nativeKittyPlacements(handle)
        if (placements == null || placements.isEmpty()) {
            visible = emptyList()
            return
        }
        val images = ArrayList<Placed>(placements.size / 14)
        var i = 0
        while (i + 14 <= placements.size) {
            val imageId = placements[i].toInt()
            val generation = placements[i + 1]
            val layer = placements[i + 2].toInt()
            val z = placements[i + 3].toInt()
            val col = placements[i + 4].toInt()
            val row = placements[i + 5].toInt()
            val pixelW = placements[i + 6].toInt()
            val pixelH = placements[i + 7].toInt()
            val sourceX = placements[i + 8].toInt()
            val sourceY = placements[i + 9].toInt()
            val sourceW = placements[i + 10].toInt()
            val sourceH = placements[i + 11].toInt()
            val xOffset = placements[i + 12].toInt()
            val yOffset = placements[i + 13].toInt()
            val bitmap = decoded(handle, imageId, generation)
            if (bitmap != null && pixelW > 0 && pixelH > 0) {
                val srcW = if (sourceW > 0) sourceW else bitmap.width
                val srcH = if (sourceH > 0) sourceH else bitmap.height
                val sx = sourceX.coerceIn(0, max(0, bitmap.width - 1))
                val sy = sourceY.coerceIn(0, max(0, bitmap.height - 1))
                val source = Rect(
                    sx,
                    sy,
                    (sx + srcW).coerceAtMost(bitmap.width),
                    (sy + srcH).coerceAtMost(bitmap.height),
                )
                val left = col * cellWidth + xOffset.toFloat()
                val top = row * cellHeight + yOffset.toFloat()
                images += Placed(
                    bitmap,
                    source,
                    RectF(left, top, left + pixelW, top + pixelH),
                    layer,
                    z,
                )
            }
            i += 14
        }
        images.sortWith(compareBy({ it.layer }, { it.z }))
        visible = images
    }

    private fun decoded(handle: Long, imageId: Int, generation: Long): Bitmap? {
        val key = Key(imageId, generation)
        cache.get(key)?.let { return it }
        val data = GhosttyVt.nativeKittyImage(handle, imageId) ?: return null
        if (data.size < 16) return null
        val buffer = ByteBuffer.wrap(data).order(ByteOrder.LITTLE_ENDIAN)
        val width = buffer.int
        val height = buffer.int
        val format = buffer.int
        buffer.int
        if (width <= 0 || height <= 0) return null
        val pixelCount = width * height
        val channels = when (format) {
            FORMAT_RGB -> 3
            FORMAT_GRAY -> 1
            FORMAT_GRAY_ALPHA -> 2
            else -> 4
        }
        if (data.size < 16 + pixelCount * channels) return null
        val argb = IntArray(pixelCount)
        var offset = 16
        if (format == FORMAT_GRAY) {
            for (index in 0 until pixelCount) {
                val v = data[offset].toInt() and 0xFF
                argb[index] = (0xFF shl 24) or (v shl 16) or (v shl 8) or v
                offset += 1
            }
        } else if (format == FORMAT_GRAY_ALPHA) {
            for (index in 0 until pixelCount) {
                val v = data[offset].toInt() and 0xFF
                val a = data[offset + 1].toInt() and 0xFF
                argb[index] = (a shl 24) or (v shl 16) or (v shl 8) or v
                offset += 2
            }
        } else if (channels == 4) {
            for (index in 0 until pixelCount) {
                val r = data[offset].toInt() and 0xFF
                val g = data[offset + 1].toInt() and 0xFF
                val b = data[offset + 2].toInt() and 0xFF
                val a = data[offset + 3].toInt() and 0xFF
                argb[index] = (a shl 24) or (r shl 16) or (g shl 8) or b
                offset += 4
            }
        } else {
            for (index in 0 until pixelCount) {
                val r = data[offset].toInt() and 0xFF
                val g = data[offset + 1].toInt() and 0xFF
                val b = data[offset + 2].toInt() and 0xFF
                argb[index] = (0xFF shl 24) or (r shl 16) or (g shl 8) or b
                offset += 3
            }
        }
        val bitmap = Bitmap.createBitmap(argb, width, height, Bitmap.Config.ARGB_8888)
        cache.put(key, bitmap)
        return bitmap
    }

    fun draw(canvas: Canvas, yOffset: Float, layer: Int, gridWidthPx: Int, gridHeightPx: Int) {
        if (visible.isEmpty()) return
        val save = canvas.save()
        canvas.translate(0f, yOffset)
        canvas.clipRect(0f, 0f, gridWidthPx.toFloat(), gridHeightPx.toFloat())
        for (image in visible) {
            if (image.layer != layer) continue
            canvas.drawBitmap(image.bitmap, image.source, image.dest, paint)
        }
        canvas.restoreToCount(save)
    }

    private companion object {
        const val FORMAT_RGB = 0
        const val FORMAT_GRAY_ALPHA = 3
        const val FORMAT_GRAY = 4
    }
}
