package com.crayen.rtspcamera.media

import android.graphics.Bitmap
import android.graphics.SurfaceTexture
import android.opengl.EGLSurface
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.util.Log
import android.util.Size
import android.view.Surface
import androidx.core.graphics.createBitmap
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Takes the camera's pictures, turns them upright and draws them to the
 * encoder, to the preview while there is one, and into snapshots.
 *
 * [rotation] is how far the phone is turned from portrait, in degrees.
 */
class VideoPipeline(
    private val settings: VideoSettings,
    private val rotation: Int,
    private val encoder: VideoEncoder,
    private val onSnapshot: (id: Long, jpeg: ByteArray) -> Unit,
    private val onFailure: (Exception) -> Unit,
) {
    private class Source(val texture: SurfaceTexture, val surface: Surface)

    private val thread = HandlerThread("video-pipeline").apply { start() }
    private val handler = Handler(thread.looper)
    private val snapshotEncoder = Executors.newSingleThreadExecutor()

    // Everything below belongs to the pipeline's thread.
    private lateinit var egl: Egl
    private lateinit var picture: CameraTexture
    private lateinit var encoderSurface: EGLSurface
    private var source: Source? = null

    /** Includes cameras that were replaced but have not let go yet. */
    private val connected = mutableListOf<Source>()
    private var preview: EGLSurface? = null
    private var previewSize = Size(0, 0)
    private val snapshots = mutableListOf<Long>()
    private var snapshotPixels: ByteBuffer? = null
    private val snapshotBusy = AtomicBoolean(false)
    // Owned exclusively by snapshotEncoder.
    private var snapshotBitmap: Bitmap? = null
    private var snapshotOut: ByteArrayOutputStream? = null
    private var realtimeTimestamps: Boolean? = null
    @Volatile private var released = false
    private var failed = false
    private var nextFrameNs = 0L
    private var lastFrameNs = 0L
    @Volatile private var standby = false
    @Volatile private var encoderConfigured = false

    init {
        try {
            onThread {
                egl = Egl()
                encoderSurface = checkNotNull(egl.createSurface(encoder.input)) {
                    "cannot draw to the encoder"
                }
                check(egl.makeCurrent(encoderSurface)) { "cannot use the encoder's surface" }
                picture = CameraTexture()
            }
        } catch (error: Exception) {
            snapshotEncoder.shutdownNow()
            thread.quitSafely()
            throw error
        }
    }

    /** Runs [block] on the pipeline's thread and waits for it. */
    private fun <T> onThread(block: () -> T): T {
        var result: Result<T>? = null
        val done = CountDownLatch(1)
        handler.post {
            result = runCatching(block)
            done.countDown()
        }
        done.await(5, TimeUnit.SECONDS)
        return checkNotNull(result) { "the video pipeline hangs" }.getOrThrow()
    }

    /**
     * Connects a camera that delivers pictures of [size]. [ready] gets the
     * surface to fill on the pipeline's thread; call [disconnect] with it when
     * the camera is done.
     */
    fun connect(
        size: Size,
        frontCamera: Boolean,
        realtimeTimestamps: Boolean?,
        ready: (Surface) -> Unit,
    ) {
        handler.post {
            if (released) return@post
            // Frames of the previous camera no longer count.
            source?.texture?.setOnFrameAvailableListener(null)
            source?.let {
                try {
                    it.texture.detachFromGLContext()
                } catch (_: RuntimeException) {
                }
            }
            egl.makeCurrent(encoderSurface)
            this.realtimeTimestamps = realtimeTimestamps
            val textureId = picture.rebindExternalTexture()
            // Phones mount the sensor sideways, so upright pictures swap sides.
            val uprightAspect = minOf(size.width, size.height).toFloat() /
                maxOf(size.width, size.height)
            picture.place(
                rotation,
                frontCamera,
                uprightAspect,
                settings.width.toFloat() / settings.height,
            )
            val texture = SurfaceTexture(textureId)
            texture.setDefaultBufferSize(size.width, size.height)
            texture.setOnFrameAvailableListener({ drawFrame(it) }, handler)
            val next = Source(texture, Surface(texture))
            source = next
            connected += next
            ready(next.surface)
        }
    }

    fun disconnect(surface: Surface) {
        handler.post {
            val done = connected.find { it.surface === surface } ?: return@post
            connected -= done
            if (source === done) source = null
            done.texture.setOnFrameAvailableListener(null)
            done.texture.release()
            done.surface.release()
        }
    }

    /** Shows the picture on [surface] too. */
    fun attachPreview(surface: Surface, width: Int, height: Int) {
        handler.post {
            if (released) return@post
            dropPreview()
            val next = egl.createSurface(surface)
            if (next != null && egl.makeCurrent(next)) {
                egl.dontWaitForScreen()
                egl.makeCurrent(encoderSurface)
                preview = next
                previewSize = Size(width, height)
            } else if (next != null) {
                egl.destroySurface(next)
            }
        }
    }

    /** Waits until the preview surface is no longer used. */
    fun detachPreview() {
        try {
            onThread { dropPreview() }
        } catch (_: Exception) {
        }
    }

    private fun dropPreview() {
        val surface = preview ?: return
        preview = null
        if (!released) {
            egl.makeCurrent(encoderSurface)
            egl.destroySurface(surface)
        }
    }

    fun takeSnapshot(id: Long) {
        handler.post { snapshots += id }
    }

    fun markEncoderConfigured() {
        encoderConfigured = true
    }

    fun setStandby(idle: Boolean) {
        if (standby == idle) return
        standby = idle
        if (!idle) {
            handler.post { nextFrameNs = 0L }
        }
    }

    private fun drawFrame(texture: SurfaceTexture) {
        if (released || failed || texture !== source?.texture) return
        try {
            egl.makeCurrent(encoderSurface)
            picture.update(texture)
            val encodeFrame = !standby || !encoderConfigured
            val wantSnapshot = snapshots.isNotEmpty() && !snapshotBusy.get()
            if (!encodeFrame && !wantSnapshot && preview == null) return

            if (encodeFrame) {
                val time = monotonicTime(texture.timestamp, realtimeTimestamps)
                if (time > lastFrameNs && isDue(time)) {
                    lastFrameNs = time
                    picture.draw(settings.width, settings.height)
                    egl.setPresentationTime(encoderSurface, time)
                    check(egl.swap(encoderSurface)) { "the encoder takes no pictures" }
                } else if (!wantSnapshot && preview == null) {
                    return
                }
            }
            if (wantSnapshot) saveSnapshots()
            drawPreview()
        } catch (error: Exception) {
            if (!released && !failed) {
                failed = true
                onFailure(error)
            }
        }
    }

    /** Drops pictures from cameras that are faster than asked. */
    private fun isDue(time: Long): Boolean {
        val interval = 1_000_000_000L / settings.fps
        if (time < nextFrameNs - interval / 3) return false
        nextFrameNs = if (time > nextFrameNs + interval) time + interval else nextFrameNs + interval
        return true
    }

    private fun drawPreview() {
        val surface = preview ?: return
        val drawn = egl.makeCurrent(surface) && run {
            picture.draw(previewSize.width, previewSize.height)
            egl.swap(surface)
        }
        if (!drawn) dropPreview()
        egl.makeCurrent(encoderSurface)
    }

    private fun saveSnapshots() {
        if (!snapshotBusy.compareAndSet(false, true)) return
        val ids = snapshots.toList()
        snapshots.clear()
        val pixels = snapshotPixels ?: ByteBuffer
            .allocateDirect(settings.width * settings.height * 4)
            .order(ByteOrder.nativeOrder())
            .also { snapshotPixels = it }
        try {
            picture.readPixels(settings.width, settings.height, pixels)
        } catch (error: Exception) {
            snapshotBusy.set(false)
            Log.w(TAG, "Snapshot readback failed", error)
            if (!released) ids.forEach { onSnapshot(it, ByteArray(0)) }
            return
        }
        snapshotEncoder.execute {
            try {
                val jpeg = runCatching { encodeJpeg(pixels) }.getOrElse { error ->
                    Log.w(TAG, "Snapshot failed", error)
                    ByteArray(0)
                }
                if (!released) ids.forEach { onSnapshot(it, jpeg) }
            } finally {
                snapshotBusy.set(false)
            }
        }
    }

    private fun encodeJpeg(pixels: ByteBuffer): ByteArray {
        val bitmap = snapshotBitmap
            ?: createBitmap(settings.width, settings.height).also { snapshotBitmap = it }
        val out = snapshotOut ?: ByteArrayOutputStream().also { snapshotOut = it }
        out.reset()
        pixels.rewind()
        bitmap.copyPixelsFromBuffer(pixels)
        bitmap.compress(Bitmap.CompressFormat.JPEG, 85, out)
        return out.toByteArray()
    }

    fun release() {
        released = true
        try {
            onThread {
                dropPreview()
                source = null
                connected.forEach {
                    it.texture.setOnFrameAvailableListener(null)
                    it.texture.release()
                    it.surface.release()
                }
                connected.clear()
                picture.release()
                snapshotPixels = null
                egl.destroySurface(encoderSurface)
                egl.release()
            }
        } catch (_: Exception) {
        }
        thread.quitSafely()
        snapshotEncoder.execute {
            snapshotBitmap?.recycle()
            snapshotBitmap = null
            snapshotOut = null
        }
        snapshotEncoder.shutdown()
        snapshotEncoder.awaitTermination(1, TimeUnit.SECONDS)
    }

    private companion object {
        const val TAG = "VideoPipeline"

        /**
         * Converts a camera timestamp to [System.nanoTime], the clock the sound
         * uses. Cameras count either that or the time since boot, which differ
         * by the time the phone has slept.
         */
        fun monotonicTime(timestamp: Long, realtimeTimestamps: Boolean?): Long {
            val monotonic = System.nanoTime()
            val slept = SystemClock.elapsedRealtimeNanos() - monotonic
            return when (realtimeTimestamps) {
                true -> timestamp - slept
                false -> timestamp
                null -> if (timestamp > monotonic + 5_000_000) timestamp - slept else timestamp
            }
        }
    }
}
