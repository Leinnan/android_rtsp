package com.crayen.rtspcamera.media

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.os.Process
import android.util.Log

/** Plays what viewers say. [read] returns the given number of 8 kHz samples. */
class Speaker(private val read: (Int) -> ShortArray) {
    @Volatile private var talking = false
    private var thread: Thread? = null

    @Synchronized
    fun setTalking(talking: Boolean) {
        this.talking = talking
        if (talking && thread?.isAlive != true) {
            thread = Thread(::run, "speaker").apply { start() }
        }
    }

    private fun run() {
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
        val track = try {
            val minimum = AudioTrack.getMinBufferSize(
                SAMPLE_RATE, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT,
            )
            AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .build(),
                )
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setSampleRate(SAMPLE_RATE)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .build(),
                )
                .setBufferSizeInBytes(maxOf(minimum, CHUNK * 2 * 4))
                .build()
        } catch (error: Exception) {
            Log.w("Speaker", "Cannot play talkback", error)
            return
        }
        try {
            track.play()
            // Plays out what is still buffered when the talk ends.
            var tail = TAIL_CHUNKS
            while (talking || tail > 0) {
                tail = if (talking) TAIL_CHUNKS else tail - 1
                val samples = read(CHUNK)
                // Writing waits for the speaker, which sets the pace.
                if (track.write(samples, 0, samples.size) < 0) break
            }
            track.stop()
        } finally {
            track.release()
        }
    }

    fun stop() {
        setTalking(false)
        thread?.join(1000)
    }

    private companion object {
        const val SAMPLE_RATE = 8_000

        /** 20 ms. */
        const val CHUNK = 160
        const val TAIL_CHUNKS = 15
    }
}
