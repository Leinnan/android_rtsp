package com.crayen.rtspcamera.media

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import android.view.Surface
import java.util.concurrent.atomic.AtomicBoolean

data class VideoSettings(val width: Int, val height: Int, val fps: Int, val bitrate: Int)

/** Hardware H.264 encoder fed through [input]. Callbacks come on its own thread. */
class VideoEncoder(
    settings: VideoSettings,
    private val onConfig: (ByteArray) -> Unit,
    private val onFrame: (ptsUs: Long, keyframe: Boolean, data: ByteArray) -> Unit,
    private val onFailure: (Exception) -> Unit,
) {
    private val thread = HandlerThread("video-encoder").apply { start() }
    private val codec: MediaCodec
    val input: Surface
    @Volatile var active: Boolean = true
    @Volatile private var released = false
    private val failed = AtomicBoolean(false)

    init {
        var started: MediaCodec? = null
        try {
            started = create(settings)
            codec = started
            input = codec.createInputSurface()
            codec.start()
        } catch (error: Exception) {
            started?.release()
            thread.quitSafely()
            throw error
        }
    }

    /**
     * Asks for an even bitrate, as encoders may otherwise go far above the one
     * set, and for the Main profile. Not every encoder offers both.
     */
    private fun create(settings: VideoSettings): MediaCodec {
        for ((evenBitrate, mainProfile) in listOf(true to true, false to true)) {
            try {
                return configured(format(settings, evenBitrate, mainProfile))
            } catch (error: Exception) {
                Log.i(TAG, "Encoder refused even=$evenBitrate main=$mainProfile", error)
            }
        }
        return configured(format(settings, evenBitrate = false, mainProfile = false))
    }

    private fun format(settings: VideoSettings, evenBitrate: Boolean, mainProfile: Boolean) =
        MediaFormat.createVideoFormat(MIME, settings.width, settings.height).apply {
            setInteger(
                MediaFormat.KEY_COLOR_FORMAT,
                MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface,
            )
            setInteger(MediaFormat.KEY_BIT_RATE, settings.bitrate)
            setInteger(MediaFormat.KEY_FRAME_RATE, settings.fps)
            // Viewers can only start on a keyframe; new and lagging viewers
            // already trigger an immediate sync frame via requestKeyframe().
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 2)
            setInteger(MediaFormat.KEY_PRIORITY, 0)
            if (Build.VERSION.SDK_INT >= 29) setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
            if (evenBitrate) {
                setInteger(
                    MediaFormat.KEY_BITRATE_MODE,
                    MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_CBR,
                )
            }
            if (mainProfile) {
                setInteger(
                    MediaFormat.KEY_PROFILE, MediaCodecInfo.CodecProfileLevel.AVCProfileMain,
                )
                setInteger(MediaFormat.KEY_LEVEL, MediaCodecInfo.CodecProfileLevel.AVCLevel4)
            }
        }

    private fun configured(format: MediaFormat): MediaCodec {
        val codec = MediaCodec.createEncoderByType(MIME)
        try {
            codec.setCallback(Output(), Handler(thread.looper))
            codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            return codec
        } catch (error: Exception) {
            codec.release()
            throw error
        }
    }

    private inner class Output : MediaCodec.Callback() {
        override fun onInputBufferAvailable(codec: MediaCodec, index: Int) = Unit

        override fun onOutputBufferAvailable(
            codec: MediaCodec,
            index: Int,
            info: MediaCodec.BufferInfo,
        ) {
            try {
                val buffer = codec.getOutputBuffer(index)
                if (buffer != null && info.size > 0) {
                    val isConfig = info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0
                    if (isConfig || active) {
                        val data = ByteArray(info.size)
                        buffer.position(info.offset)
                        buffer.get(data)
                        if (isConfig) {
                            onConfig(data)
                        } else {
                            val keyframe = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0
                            onFrame(info.presentationTimeUs, keyframe, data)
                        }
                    }
                }
                codec.releaseOutputBuffer(index, false)
            } catch (error: IllegalStateException) {
                // Stopped while this was waiting.
                Log.d(TAG, "Encoder output after stop", error)
            }
        }

        override fun onError(codec: MediaCodec, error: MediaCodec.CodecException) {
            if (!released && failed.compareAndSet(false, true)) onFailure(error)
        }

        override fun onOutputFormatChanged(codec: MediaCodec, format: MediaFormat) = Unit
    }

    fun requestKeyframe() {
        try {
            codec.setParameters(
                Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) },
            )
        } catch (_: IllegalStateException) {
        }
    }

    fun release() {
        released = true
        try {
            codec.stop()
        } catch (_: IllegalStateException) {
        }
        codec.release()
        input.release()
        thread.quitSafely()
        thread.join(1000)
    }

    private companion object {
        const val TAG = "VideoEncoder"
        const val MIME = MediaFormat.MIMETYPE_VIDEO_AVC
    }
}
