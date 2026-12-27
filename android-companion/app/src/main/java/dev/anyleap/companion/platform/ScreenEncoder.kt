package dev.anyleap.companion.platform

import android.content.Context
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.projection.MediaProjection
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.ParcelFileDescriptor
import android.os.PowerManager
import android.util.DisplayMetrics
import android.util.Log
import android.view.Display
import android.view.Surface
import dev.anyleap.companion.data.Nudge
import dev.anyleap.companion.data.PacketWriter
import dev.anyleap.companion.data.SessionEvent
import dev.anyleap.companion.data.captureSize
import dev.anyleap.companion.data.nudge
import uniffi.anyleap_proto.ScreenWant

private const val MIME = MediaFormat.MIMETYPE_VIDEO_AVC
internal const val SCREEN_TAG = "AnyLeapScreen"

/** After this long without a change the encoder is given the last picture again. */
private const val REPEAT_US = 100_000L

/**
 * One consent: one projection with **one** virtual display for as long as it lasts. Android ends
 * a projection that is asked for a second display, so the display is made here, once, and nothing
 * else holds the projection; a new stream, size or direction only changes its surface.
 *
 * Everything runs on [handler]; only [PacketWriter] writes, on its own thread. When the
 * constructor throws, the caller stops the projection.
 */
class ScreenEncoder(
    context: Context,
    private val projection: MediaProjection,
    private val handler: Handler,
    private val on: (SessionEvent<ScreenWant>) -> Unit,
    /** Android ended the projection: a lock, its own Stop, another app sharing. */
    private val stopped: (ScreenEncoder) -> Unit,
) {
    private val displays = context.getSystemService(DisplayManager::class.java)
    private val power = context.getSystemService(PowerManager::class.java)
    private val density = context.resources.displayMetrics.densityDpi

    /** Keeps the screen on, dimmed, so the phone does not lock itself and end the session. */
    @Suppress("DEPRECATION") // There is no activity whose window could be kept on.
    private val bright = power.newWakeLock(PowerManager.SCREEN_DIM_WAKE_LOCK, "anyleap:screen-on")
        .apply { setReferenceCounted(false) }

    @Suppress("DEPRECATION") // From Android 14 on the system makes this the low-latency mode.
    private val wifi = context.getSystemService(WifiManager::class.java)
        .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "anyleap:screen").apply { setReferenceCounted(false) }

    /** The size of what the user picked to show: the whole screen, or one app. */
    private var content = screen()

    private var codec: MediaCodec? = null
    private var surface: Surface? = null
    private var readEnd: ParcelFileDescriptor? = null
    private var writer: PacketWriter? = null
    private var want: ScreenWant? = null
    private var gen = 0
    private var released = false
    private var outputs = 0
    private var keys = 0
    private var packets = 0
    private var nudges = 0

    private val callback = object : MediaProjection.Callback() {
        override fun onStop() {
            Log.i(SCREEN_TAG, "projection stopped by the system")
            stopped(this@ScreenEncoder)
        }

        /** Android 14 and newer: also the size of one app, which the display's size is not. */
        override fun onCapturedContentResize(width: Int, height: Int) = resize(width to height)
    }

    /** Before Android 14 only the whole screen can be shown: its turning is the display's. */
    private val turned = object : DisplayManager.DisplayListener {
        override fun onDisplayAdded(displayId: Int) {}

        override fun onDisplayRemoved(displayId: Int) {}

        override fun onDisplayChanged(displayId: Int) {
            if (displayId == Display.DEFAULT_DISPLAY) resize(screen())
        }
    }

    private val display: VirtualDisplay

    init {
        // Android 14 wants the callback before the display.
        projection.registerCallback(callback, handler)
        display = checkNotNull(
            projection.createVirtualDisplay(
                "anyleap-screen", content.first, content.second, density,
                DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, null, null, handler,
            ),
        ) { "no display" }
        if (Build.VERSION.SDK_INT < 34) displays.registerDisplayListener(turned, handler)
    }

    @Suppress("DEPRECATION") // The one call from Android 10 on that gives the turned size to a service.
    private fun screen(): Pair<Int, Int> = DisplayMetrics().let {
        displays.getDisplay(Display.DEFAULT_DISPLAY).getRealMetrics(it)
        it.widthPixels to it.heightPixels
    }

    /** The pipe's read end for Rust, which closes it in every case; null once taken or closed. */
    fun takeReadEnd(): Int? = readEnd?.detachFd().also { readEnd = null }

    /** A new stream: a pipe of its own, with a configuration and a key frame first. Throws. */
    fun send(wish: ScreenWant, generation: Int) {
        pause()
        want = wish
        gen = generation
        val pipe = ParcelFileDescriptor.createPipe()
        readEnd = pipe[0]
        writer = PacketWriter(
            ParcelFileDescriptor.AutoCloseOutputStream(pipe[1]),
            { handler.post { on(SessionEvent.Broke(generation)) } },
        )
        encode()
        bright.acquire()
        wifi.acquire()
        handler.postDelayed(look, 1000)
        on(SessionEvent.Opened(generation))
    }

    /** An encoder for the content as it is now, in place of the one there is. */
    private fun encode() {
        val wish = checkNotNull(want)
        val encoder = MediaCodec.createEncoderByType(MIME)
        var input: Surface? = null
        try {
            val video = encoder.codecInfo.getCapabilitiesForType(MIME).videoCapabilities!!
            val (width, height) = checkNotNull(
                captureSize(
                    content.first, content.second, wish.maxSide.toInt(),
                    maxOf(video.widthAlignment, video.heightAlignment), video::isSizeSupported,
                ),
            ) { "no size" }
            val format = MediaFormat.createVideoFormat(MIME, width, height).apply {
                setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
                setInteger(MediaFormat.KEY_BIT_RATE, wish.bitRate.toInt())
                setInteger(MediaFormat.KEY_FRAME_RATE, wish.fps.toInt())
                setFloat(MediaFormat.KEY_MAX_FPS_TO_ENCODER, wish.fps.toFloat())
                setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1)
                setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, REPEAT_US)
            }
            encoder.setCallback(output, handler)
            encoder.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            input = encoder.createInputSurface()
            encoder.start()
            val old = codec to surface
            codec = encoder
            surface = input
            display.resize(width, height, density)
            display.surface = input
            drop(old.first, old.second)
            Log.i(SCREEN_TAG, "encoding ${width}x$height fps=${wish.fps}")
        } catch (e: Exception) {
            if (codec !== encoder) drop(encoder, input)
            throw e
        }
    }

    private fun resize(to: Pair<Int, Int>) {
        if (released || to == content || to.first <= 0 || to.second <= 0) return
        content = to
        if (codec == null) return
        try {
            encode()
        } catch (e: Exception) {
            Log.i(SCREEN_TAG, "resize failed ${e.javaClass.simpleName}")
            on(SessionEvent.OpenFailed(gen, false))
        }
    }

    /** The one-second rule. It runs only between [send] and [pause]. */
    private val look = object : Runnable {
        override fun run() {
            val encoder = codec ?: return
            val what = nudge(power.isInteractive, outputs, keys)
            outputs = 0
            keys = 0
            if (what != Nudge.NONE) {
                nudges++
                runCatching {
                    encoder.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) })
                    // Attaching the surface again draws the screen once.
                    if (what == Nudge.REDRAW) {
                        display.surface = null
                        display.surface = surface
                    }
                }.onFailure { Log.i(SCREEN_TAG, "nudge failed ${it.javaClass.simpleName}") }
            }
            handler.postDelayed(this, 1000)
        }
    }

    private val output = object : MediaCodec.Callback() {
        override fun onInputBufferAvailable(c: MediaCodec, index: Int) {}

        override fun onOutputFormatChanged(c: MediaCodec, format: MediaFormat) {}

        override fun onOutputBufferAvailable(c: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
            // A replaced encoder may still have something to say.
            if (c !== codec) return
            try {
                val bytes = ByteArray(info.size)
                c.getOutputBuffer(index)?.apply {
                    position(info.offset)
                    get(bytes)
                }
                c.releaseOutputBuffer(index, false)
                if (bytes.isEmpty()) return
                val config = info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0
                val key = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0
                if (!config) outputs++
                if (key) keys++
                packets++
                writer?.offer(config, key, info.presentationTimeUs, bytes)
            } catch (e: Exception) {
                Log.i(SCREEN_TAG, "output failed ${e.javaClass.simpleName}")
                on(SessionEvent.OpenFailed(gen, false))
            }
        }

        override fun onError(c: MediaCodec, e: MediaCodec.CodecException) {
            if (c !== codec) return
            Log.i(SCREEN_TAG, "encoder error ${e.errorCode}")
            on(SessionEvent.OpenFailed(gen, false))
        }
    }

    private fun drop(encoder: MediaCodec?, input: Surface?) {
        runCatching { encoder?.stop() }
        runCatching { encoder?.release() }
        runCatching { input?.release() }
    }

    /**
     * No surface, no encoder, no look, the screen let go; the consent stays. Never waits for the
     * pipe: the writer closes it after the packet it is writing.
     */
    fun pause() {
        handler.removeCallbacks(look)
        if (bright.isHeld) bright.release()
        if (wifi.isHeld) wifi.release()
        writer?.finish()
        writer = null
        runCatching { readEnd?.close() }
        readEnd = null
        if (codec == null) return
        runCatching { display.surface = null }
        drop(codec, surface)
        codec = null
        surface = null
        Log.i(SCREEN_TAG, "paused packets=$packets nudges=$nudges")
    }

    /** The end of the consent. */
    fun release() {
        if (released) return
        released = true
        pause()
        if (Build.VERSION.SDK_INT < 34) displays.unregisterDisplayListener(turned)
        runCatching { display.release() }
        // Its own stop must not come back as one of the system's.
        runCatching { projection.unregisterCallback(callback) }
        runCatching { projection.stop() }
        Log.i(SCREEN_TAG, "released")
    }
}
