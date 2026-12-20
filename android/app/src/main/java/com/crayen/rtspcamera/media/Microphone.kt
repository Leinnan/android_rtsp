package com.crayen.rtspcamera.media

import android.Manifest
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTimestamp
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.os.Process
import android.util.Log
import androidx.annotation.RequiresPermission
import kotlin.math.abs

/** Records the microphone as AAC until [stop]. Callbacks come on its thread. */
class Microphone @RequiresPermission(Manifest.permission.RECORD_AUDIO) constructor(
    private val onFormat: (specificConfig: ByteArray) -> Unit,
    private val onFrame: (ptsUs: Long, data: ByteArray) -> Unit,
    private val onFailure: (Exception) -> Unit,
) {
    private val recorder: AudioRecord
    private val codec: MediaCodec
    private val echoCanceler: AcousticEchoCanceler?

    @Volatile private var running = true
    private val thread: Thread

    init {
        val minimum = AudioRecord.getMinBufferSize(
            SAMPLE_RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT,
        )
        recorder = AudioRecord(
            MediaRecorder.AudioSource.CAMCORDER,
            SAMPLE_RATE,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
            maxOf(minimum, FRAME * 2 * 8),
        )
        if (recorder.state != AudioRecord.STATE_INITIALIZED) {
            recorder.release()
            error("the microphone is not available")
        }
        codec = try {
            MediaCodec.createEncoderByType(MIME).apply {
                val format = MediaFormat.createAudioFormat(MIME, SAMPLE_RATE, 1)
                format.setInteger(
                    MediaFormat.KEY_AAC_PROFILE,
                    MediaCodecInfo.CodecProfileLevel.AACObjectLC,
                )
                format.setInteger(MediaFormat.KEY_BIT_RATE, 64_000)
                format.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, FRAME * 2)
                configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
                start()
            }
        } catch (error: Exception) {
            recorder.release()
            throw error
        }
        // Keeps the talkback speaker out of the stream, where supported.
        echoCanceler = runCatching {
            AcousticEchoCanceler.create(recorder.audioSessionId)?.apply { enabled = true }
        }.getOrNull()
        thread = Thread(::run, "microphone").apply { start() }
    }

    private fun run() {
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
        try {
            recorder.startRecording()
            check(recorder.recordingState == AudioRecord.RECORDSTATE_RECORDING) {
                "another app is using the microphone"
            }
            val samples = ShortArray(FRAME)
            val clock = SampleClock()
            while (running) {
                var filled = 0
                while (filled < FRAME && running) {
                    val read = recorder.read(samples, filled, FRAME - filled)
                    check(read >= 0) { "recording failed ($read)" }
                    filled += read
                }
                if (!running) break
                encode(samples, clock.next())
                drain()
            }
        } catch (error: Exception) {
            if (running) onFailure(error)
        }
    }

    /** Gives each frame the time its first sample was recorded. */
    private inner class SampleClock {
        private val timestamp = AudioTimestamp()
        private var samples = 0L
        private var expectedNs = 0L

        fun next(): Long {
            val frameNs = FRAME * 1_000_000_000L / SAMPLE_RATE
            val known = recorder.getTimestamp(
                timestamp, AudioTimestamp.TIMEBASE_MONOTONIC,
            ) == AudioRecord.SUCCESS
            val measured = if (known) {
                timestamp.nanoTime +
                    (samples - timestamp.framePosition) * 1_000_000_000L / SAMPLE_RATE
            } else {
                System.nanoTime() - frameNs
            }
            samples += FRAME
            val difference = measured - expectedNs
            // Follow the measured time smoothly; jump only when far off.
            val time = if (expectedNs == 0L || abs(difference) > 200_000_000) {
                measured
            } else {
                expectedNs + difference / 64
            }
            expectedNs = time + frameNs
            return time / 1000
        }
    }

    private fun encode(samples: ShortArray, ptsUs: Long) {
        val index = codec.dequeueInputBuffer(100_000)
        if (index < 0) return
        val buffer = codec.getInputBuffer(index) ?: return
        buffer.clear()
        buffer.asShortBuffer().put(samples)
        codec.queueInputBuffer(index, 0, samples.size * 2, ptsUs, 0)
    }

    private fun drain() {
        val info = MediaCodec.BufferInfo()
        while (true) {
            val index = codec.dequeueOutputBuffer(info, 0)
            if (index == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                codec.outputFormat.getByteBuffer("csd-0")?.let { config ->
                    onFormat(ByteArray(config.remaining()).also { config.get(it) })
                }
                continue
            }
            if (index < 0) return
            val config = info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0
            val buffer = codec.getOutputBuffer(index)
            if (buffer != null && info.size > 0 && !config) {
                val data = ByteArray(info.size)
                buffer.position(info.offset)
                buffer.get(data)
                onFrame(info.presentationTimeUs, data)
            }
            codec.releaseOutputBuffer(index, false)
        }
    }

    fun stop() {
        running = false
        runCatching { recorder.stop() }
        thread.join(1000)
        echoCanceler?.release()
        recorder.release()
        runCatching { codec.stop() }
        codec.release()
        Log.d("Microphone", "stopped")
    }

    companion object {
        const val SAMPLE_RATE = 48_000

        /** Samples in one AAC frame. */
        private const val FRAME = 1024
        private const val MIME = MediaFormat.MIMETYPE_AUDIO_AAC
    }
}
