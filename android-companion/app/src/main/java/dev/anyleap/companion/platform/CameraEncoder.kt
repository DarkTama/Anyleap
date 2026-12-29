package dev.anyleap.companion.platform

import android.content.Context
import android.hardware.camera2.CameraAccessException
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CameraMetadata
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Build
import android.os.Handler
import android.os.ParcelFileDescriptor
import android.util.Log
import android.util.Range
import android.view.Surface
import dev.anyleap.companion.data.SessionEvent
import dev.anyleap.companion.data.Lens
import dev.anyleap.companion.data.ListedCamera
import dev.anyleap.companion.data.expandLenses
import dev.anyleap.companion.data.PacketWriter
import dev.anyleap.companion.data.UnlistedLens
import dev.anyleap.companion.data.chooseFps
import dev.anyleap.companion.data.chooseLens
import dev.anyleap.companion.data.chooseSize
import dev.anyleap.companion.data.unlistedIds
import dev.anyleap.companion.data.unlistedLine
import dev.anyleap.companion.data.usableSizes
import java.util.concurrent.atomic.AtomicBoolean
import uniffi.anyleap_proto.CameraWant

private const val MIME = MediaFormat.MIMETYPE_VIDEO_AVC
internal const val CAMERA_TAG = "AnyLeapCamera"

private fun facing(c: CameraCharacteristics) = when (c.get(CameraCharacteristics.LENS_FACING)) {
    CameraMetadata.LENS_FACING_FRONT -> "front"
    CameraMetadata.LENS_FACING_BACK -> "back"
    else -> "external"
}

private val unlistedLogged = AtomicBoolean()

/**
 * Once per start of the app: what can be read of the lenses the list leaves out. Only their
 * characteristics are asked for; none is opened.
 */
fun logUnlistedLenses(context: Context) {
    if (unlistedLogged.getAndSet(true)) return
    val manager = context.getSystemService(CameraManager::class.java)
    val listed = runCatching { manager.cameraIdList.toList() }.getOrElse { return }
    for (id in unlistedIds(listed)) {
        val lens = runCatching {
            val c = manager.getCameraCharacteristics(id)
            UnlistedLens(
                facing = facing(c),
                minZoom = if (Build.VERSION.SDK_INT >= 30) {
                    c.get(CameraCharacteristics.CONTROL_ZOOM_RATIO_RANGE)?.lower
                } else {
                    null
                },
                focal = c.get(CameraCharacteristics.LENS_INFO_AVAILABLE_FOCAL_LENGTHS)?.toList().orEmpty(),
                sensorWidth = c.get(CameraCharacteristics.SENSOR_INFO_PHYSICAL_SIZE)?.width,
            )
        }.getOrNull()
        Log.i(CAMERA_TAG, unlistedLine(id, lens))
    }
}

/** The phone's cameras. Reading this needs no permission. */
fun lenses(context: Context): List<Lens> {
    val manager = context.getSystemService(CameraManager::class.java)
    val listed = manager.cameraIdList.mapNotNull { id ->
        runCatching {
            val c = manager.getCameraCharacteristics(id)
            val sizes = c.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
                ?.getOutputSizes(MediaCodec::class.java).orEmpty()
            ListedCamera(
                id = id,
                facing = facing(c),
                sizes = usableSizes(sizes.map { it.width to it.height }),
                fps = c.get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES).orEmpty()
                    .map { it.lower..it.upper },
                torch = c.get(CameraCharacteristics.FLASH_INFO_AVAILABLE) == true,
                minZoom = if (Build.VERSION.SDK_INT >= 30) {
                    c.get(CameraCharacteristics.CONTROL_ZOOM_RATIO_RANGE)?.lower
                } else {
                    null
                },
                focal = c.get(CameraCharacteristics.LENS_INFO_AVAILABLE_FOCAL_LENGTHS)?.firstOrNull(),
                sensorWidth = c.get(CameraCharacteristics.SENSOR_INFO_PHYSICAL_SIZE)?.width,
            )
        }.getOrNull()
    }
    return expandLenses(listed, Build.VERSION.SDK_INT)
}

/**
 * One camera into one H.264 encoder into one pipe. Everything here runs on [handler]; only
 * [PacketWriter] writes, on its own thread. What happens is told to [on] with this [gen].
 */
class CameraEncoder(
    private val context: Context,
    private val want: CameraWant,
    private val gen: Int,
    private val handler: Handler,
    private val on: (SessionEvent<CameraWant>) -> Unit,
) {
    private var codec: MediaCodec? = null
    private var surface: Surface? = null
    private var camera: CameraDevice? = null
    private var readEnd: ParcelFileDescriptor? = null
    private var writer: PacketWriter? = null
    private var closed = false
    private var packets = 0

    /** The pipe's read end for Rust, which closes it in every case; null once taken or closed. */
    fun takeReadEnd(): Int? = readEnd?.detachFd().also { readEnd = null }

    fun open() {
        try {
            start()
        } catch (e: Exception) {
            // A missing permission, a camera in use, or an encoder that refuses.
            Log.i(CAMERA_TAG, "open failed ${e.javaClass.simpleName}")
            on(SessionEvent.OpenFailed(gen, inUse(e)))
        }
    }

    private fun start() {
        val lens = checkNotNull(chooseLens(lenses(context), want.cameraId, want.facing)) { "no camera" }
        val encoder = MediaCodec.createEncoderByType(MIME).also { codec = it }
        val video = encoder.codecInfo.getCapabilitiesForType(MIME).videoCapabilities!!
        val (width, height) = checkNotNull(
            chooseSize(lens.sizes.filter { video.isSizeSupported(it.first, it.second) }, want.width.toInt(), want.height.toInt()),
        ) { "no size" }
        val fps = chooseFps(lens.fps, want.fps.toInt())
        val format = MediaFormat.createVideoFormat(MIME, width, height).apply {
            setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
            setInteger(MediaFormat.KEY_BIT_RATE, checkNotNull(want.bitRate).toInt())
            setInteger(MediaFormat.KEY_FRAME_RATE, fps?.last ?: want.fps.toInt())
            setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1)
        }
        val pipe = ParcelFileDescriptor.createPipe()
        readEnd = pipe[0]
        writer = PacketWriter(ParcelFileDescriptor.AutoCloseOutputStream(pipe[1]), { handler.post { on(SessionEvent.Broke(gen)) } })
        encoder.setCallback(output, handler)
        encoder.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
        val input = encoder.createInputSurface().also { surface = it }
        encoder.start()
        Log.i(CAMERA_TAG, "open ${width}x$height fps=${fps?.last} torch=${want.torch && lens.torch} zoom=${lens.zoom ?: "-"}")
        // Without the permission this throws SecurityException.
        context.getSystemService(CameraManager::class.java).openCamera(lens.cameraId, device(input, fps, want.torch && lens.torch, lens.zoom), handler)
    }

    private fun device(input: Surface, fps: IntRange?, torch: Boolean, zoom: Float?) = object : CameraDevice.StateCallback() {
        override fun onOpened(d: CameraDevice) {
            if (closed) return d.close()
            camera = d
            attempt {
                val request = d.createCaptureRequest(CameraDevice.TEMPLATE_RECORD).apply {
                    addTarget(input)
                    fps?.let { set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, Range(it.first, it.last)) }
                    if (torch) set(CaptureRequest.FLASH_MODE, CameraMetadata.FLASH_MODE_TORCH)
                    if (zoom != null && Build.VERSION.SDK_INT >= 30) set(CaptureRequest.CONTROL_ZOOM_RATIO, zoom)
                }.build()
                val configured = object : CameraCaptureSession.StateCallback() {
                    override fun onConfigured(session: CameraCaptureSession) {
                        if (closed) return
                        attempt {
                            session.setRepeatingRequest(request, null, handler)
                            on(SessionEvent.Opened(gen))
                        }
                    }

                    override fun onConfigureFailed(session: CameraCaptureSession) {
                        if (!closed) on(SessionEvent.OpenFailed(gen, false))
                    }
                }
                d.createCaptureSession(
                    SessionConfiguration(
                        SessionConfiguration.SESSION_REGULAR,
                        listOf(OutputConfiguration(input)),
                        { handler.post(it) },
                        configured,
                    ),
                )
            }
        }

        /** Another app, or the phone's own rules, took the camera. */
        override fun onDisconnected(d: CameraDevice) {
            d.close()
            Log.i(CAMERA_TAG, "camera taken")
            if (!closed) on(SessionEvent.Lost(gen))
        }

        override fun onError(d: CameraDevice, error: Int) {
            d.close()
            Log.i(CAMERA_TAG, "camera error $error")
            if (!closed) on(SessionEvent.OpenFailed(gen, error == ERROR_CAMERA_IN_USE || error == ERROR_MAX_CAMERAS_IN_USE))
        }
    }

    /** A camera that goes away mid-setup throws; that is a failure, never a crash. */
    private fun attempt(block: () -> Unit) {
        try {
            block()
        } catch (e: Exception) {
            Log.i(CAMERA_TAG, "setup failed ${e.javaClass.simpleName}")
            // The camera can be taken while it is being set up.
            if (!closed) on(SessionEvent.OpenFailed(gen, inUse(e)))
        }
    }

    private fun inUse(e: Exception) = e is CameraAccessException && e.reason in intArrayOf(
        CameraAccessException.CAMERA_IN_USE,
        CameraAccessException.MAX_CAMERAS_IN_USE,
        CameraAccessException.CAMERA_DISCONNECTED,
    )

    private val output = object : MediaCodec.Callback() {
        override fun onInputBufferAvailable(c: MediaCodec, index: Int) {}

        override fun onOutputFormatChanged(c: MediaCodec, format: MediaFormat) {}

        override fun onOutputBufferAvailable(c: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
            if (closed) return
            attempt {
                val bytes = ByteArray(info.size)
                c.getOutputBuffer(index)?.apply {
                    position(info.offset)
                    get(bytes)
                }
                c.releaseOutputBuffer(index, false)
                if (bytes.isEmpty()) return@attempt
                packets++
                writer?.offer(
                    config = info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0,
                    key = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0,
                    ptsUs = info.presentationTimeUs,
                    payload = bytes,
                )
            }
        }

        override fun onError(c: MediaCodec, e: MediaCodec.CodecException) {
            Log.i(CAMERA_TAG, "encoder error ${e.errorCode}")
            if (!closed) on(SessionEvent.OpenFailed(gen, false))
        }
    }

    /**
     * Never waits for the pipe: the writer closes it after the packet it is writing, or with
     * [broken] inside the next one.
     */
    fun close(broken: Boolean = false) {
        if (closed) return
        closed = true
        if (broken) writer?.abort() else writer?.finish()
        runCatching { camera?.close() }
        runCatching { codec?.stop() }
        runCatching { codec?.release() }
        runCatching { surface?.release() }
        runCatching { readEnd?.close() }
        readEnd = null
        Log.i(CAMERA_TAG, "closed packets=$packets")
    }
}
