package dev.herdr.mobile.core.network

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class DiskRexImageCacheTest {
    @get:Rule val folder = TemporaryFolder()

    private val a = "0123456789abcdef0123456789abcdef"
    private val b = "fedcba9876543210fedcba9876543210"

    @Test
    fun entriesExpireAfterADayAndTheOldestGoFirstPastTheCap() {
        var time = 1_000_000L
        val cache = DiskRexImageCache(folder.root, ttlMs = 1_000, maxBytes = 10, now = { time })
        cache.save(a, ByteArray(6) { 1 })
        java.io.File(folder.root, "$a.img").setLastModified(time - 10)
        assertArrayEquals(ByteArray(6) { 1 }, cache.cached(a))
        cache.save(b, ByteArray(6) { 2 })
        assertNull("over the cap, the older entry goes", cache.cached(a))
        assertArrayEquals(ByteArray(6) { 2 }, cache.cached(b))
        time += 2_000
        java.io.File(folder.root, "$b.img").setLastModified(time - 1_500)
        assertNull("written more than the TTL ago", cache.cached(b))
        assertNull("not a hash: never a path", cache.cached("../../etc/passwd"))
    }

    @Test
    fun aFillOverwritesTheWholeImageInChunks() {
        val fill = String(rexImageFill(id = 7, width = 64, height = 64, rgba = ByteArray(64 * 64 * 4)))
        check(fill.startsWith("\u001b_Ga=f,r=1,X=1,f=32,s=64,v=64,i=7,q=2,m=1;"))
        check(fill.endsWith("\u001b\\") && fill.contains("\u001b_Gm=0;"))
    }
}
