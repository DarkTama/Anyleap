package dev.anyleap.companion.platform

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Process
import android.util.Log
import java.io.OutputStream
import java.util.concurrent.atomic.AtomicBoolean

internal const val MIC_TAG = "AnyLeapMic"
const val MIC_SAMPLE_RATE = 48_000
const val MIC_CHUNK_FRAMES = 480 // 10 ms; the AudioRecord ring itself stays at 100 ms

/**
 * Captures the phone's microphone as raw PCM (48 kHz, stereo 16-bit LE, SPEC-51) and writes it
 * to [out]. Stereo when the phone opens it, else mono duplicated into both channels. Never
 * logs audio content.
 */
class MicCapture private constructor(
    private val record: AudioRecord,
    private val out: OutputStream,
    private val stereo: Boolean,
) {
    private val running = AtomicBoolean(true)
    private var thread: Thread? = null

    private fun startLoop(onBroken: () -> Unit) {
        thread = Thread({ loop(onBroken) }, "phone-mic-capture").apply { start() }
    }

    fun stop() {
        if (!running.getAndSet(false)) return
        runCatching { record.stop() }
        val t = thread
        if (t != null) runCatching { t.join(500) } else runCatching { record.release() }
    }

    private fun loop(onBroken: () -> Unit) {
        var broken = false
        try {
            Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO)
            runCatching { record.startRecording() }
                .onFailure { Log.w(MIC_TAG, "record start failed ${it.javaClass.simpleName}") }
            if (record.recordingState != AudioRecord.RECORDSTATE_RECORDING) {
                broken = running.get()
                return
            }
            if (stereo) {
                val bytes = ByteArray(MIC_CHUNK_FRAMES * 4)
                while (running.get()) {
                    val n = record.read(bytes, 0, bytes.size)
                    if (n < 0) {
                        broken = running.get()
                        break
                    }
                    val whole = n - (n % 4)
                    if (whole > 0) out.write(bytes, 0, whole)
                }
            } else {
                val mono = ShortArray(MIC_CHUNK_FRAMES)
                val bytes = ByteArray(MIC_CHUNK_FRAMES * 4)
                while (running.get()) {
                    val n = record.read(mono, 0, mono.size)
                    if (n < 0) {
                        broken = running.get()
                        break
                    }
                    for (i in 0 until n) {
                        val s = mono[i].toInt()
                        val lo = (s and 0xFF).toByte()
                        val hi = ((s shr 8) and 0xFF).toByte()
                        val o = i * 4
                        bytes[o] = lo
                        bytes[o + 1] = hi
                        bytes[o + 2] = lo
                        bytes[o + 3] = hi
                    }
                    if (n > 0) out.write(bytes, 0, n * 4)
                }
            }
            runCatching { out.flush() }
        } catch (e: Exception) {
            // A closed pipe (PC gone) or a capture error: a broken stream.
            broken = running.get()
        } finally {
            runCatching { record.stop() }
            runCatching { record.release() }
            if (broken) onBroken()
        }
    }

    companion object {
        /**
         * Opens the microphone. Null: RECORD_AUDIO is missing or the device has no input.
         * [onBroken] runs when the capture fails or the stream is closed under it, not when
         * [stop] was called.
         */
        @SuppressLint("MissingPermission")
        fun open(out: OutputStream, onBroken: () -> Unit): MicCapture? {
            val stereo = openRecord(MIC_SAMPLE_RATE, AudioFormat.CHANNEL_IN_STEREO, stereo = true)
            val record: AudioRecord
            val isStereo: Boolean
            if (stereo != null) {
                record = stereo
                isStereo = true
            } else {
                record = openRecord(MIC_SAMPLE_RATE, AudioFormat.CHANNEL_IN_MONO, stereo = false) ?: return null
                isStereo = false
            }
            val capture = MicCapture(record, out, isStereo)
            capture.startLoop(onBroken)
            return capture
        }

        @SuppressLint("MissingPermission")
        private fun openRecord(sampleRate: Int, channelMask: Int, stereo: Boolean): AudioRecord? {
            val format = AudioFormat.Builder()
                .setSampleRate(sampleRate)
                .setChannelMask(channelMask)
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .build()
            val minBuf = AudioRecord.getMinBufferSize(sampleRate, channelMask, AudioFormat.ENCODING_PCM_16BIT)
            val bytesPerFrame = if (stereo) 4 else 2
            val bufferBytes = maxOf(minBuf, sampleRate * bytesPerFrame * 100 / 1000)
            if (bufferBytes <= 0) return null
            val record = try {
                AudioRecord.Builder()
                    .setAudioSource(MediaRecorder.AudioSource.MIC)
                    .setAudioFormat(format)
                    .setBufferSizeInBytes(bufferBytes)
                    .build()
            } catch (e: Exception) {
                Log.w(MIC_TAG, "record build failed ${e.javaClass.simpleName}")
                return null
            }
            if (record.state != AudioRecord.STATE_INITIALIZED) {
                runCatching { record.release() }
                Log.w(MIC_TAG, "record not initialized")
                return null
            }
            return record
        }
    }
}
