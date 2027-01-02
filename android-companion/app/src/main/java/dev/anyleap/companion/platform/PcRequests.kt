package dev.anyleap.companion.platform

import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Bitmap
import androidx.core.graphics.drawable.toBitmap
import dev.anyleap.companion.data.SessionEvent
import dev.anyleap.companion.data.iconPx
import dev.anyleap.companion.data.rates
import java.io.ByteArrayOutputStream
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import uniffi.anyleap_proto.CameraWire
import uniffi.anyleap_proto.DirectPeer
import uniffi.anyleap_proto.FromPc
import uniffi.anyleap_proto.MediaItemWire
import uniffi.anyleap_proto.PcSoundPlayer
import uniffi.anyleap_proto.ScreenInput
import uniffi.anyleap_proto.TransferAnswer

/** What the link offers to answer a PC's request. */
interface RequestPort {
    fun answerFile(request: ULong, fd: Int, size: ULong?, mime: String)
    fun answerBytes(request: ULong, bytes: ByteArray, mime: String)
    fun answerList(request: ULong, version: String, items: List<MediaItemWire>)
    fun answerNot(request: ULong, why: TransferAnswer)
    fun answerCameras(request: ULong, cameras: List<CameraWire>)
    fun answerSound(request: ULong, player: PcSoundPlayer)
    fun acceptFile(request: ULong, fd: Int)
    fun confirmFile(request: ULong, saved: Boolean)
    /** The connected address and certificate pin of [pcId], when its link is online (SPEC-52). */
    fun directPeer(pcId: String): DirectPeer?
}

/**
 * Serves what the PCs ask for. The link's thread only calls [handle]; the work runs here, one
 * coroutine per request, and every request ends in exactly one answer: the coroutine produces
 * one reply and sends it once, and an exception becomes `Failed`.
 */
class PcRequests(
    private val context: Context,
    private val port: RequestPort,
    private val media: MediaServer,
    private val downloads: Downloads,
    /** Packages the PCs were last sent with a launcher entry: the only ones whose icon may be asked for. */
    private val launcherApp: (String) -> Boolean,
    private val camera: () -> CameraControl,
    private val screen: () -> ScreenControl,
    private val sound: () -> SoundControl,
    private val phoneSound: () -> PhoneSoundControl,
    private val mic: () -> MicControl,
    private val flex: () -> FlexControl,
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val jobs = ConcurrentHashMap<ULong, Job>()

    /** Serializes audio/mirror-sound admission across the controllers, whose streams arrive concurrently. */
    private val audioAdmission = Any()

    /** Requests for a file from a PC: only these have an entry for [Downloads.abandon] to remove. */
    private val fileRequests = ConcurrentHashMap.newKeySet<ULong>()

    private sealed interface Reply {
        class Serve(val s: Served) : Reply
        class Accept(val fd: Int) : Reply
        class Not(val why: TransferAnswer) : Reply
        class Cameras(val list: List<CameraWire>) : Reply
    }

    /** Called on a link thread: only hands over. */
    fun handle(pcId: String, request: ULong, what: FromPc) {
        // These wait for a tap on the phone: their session answers them.
        if (what is FromPc.Camera) {
            camera().asked(pcId, request, what.want, what.retry)
            return
        }
        if (what is FromPc.Screen) {
            screen().asked(pcId, request, what.want, what.retry)
            return
        }
        if (what is FromPc.PcSound) {
            // PC sound on the phone excludes this phone's sound on the PC and the microphone.
            val busy = synchronized(audioAdmission) {
                if (phoneSound().busy() || mic().busy()) {
                    true
                } else {
                    sound().asked(pcId, request, what.retry)
                    false
                }
            }
            if (busy) scope.launch { port.answerNot(request, TransferAnswer.Busy) }
            return
        }
        if (what is FromPc.PhoneSound) {
            synchronized(audioAdmission) {
                if (what.mirror) {
                    phoneSound().askedAttached(pcId, request, what.retry, what.direct)
                } else {
                    phoneSound().asked(pcId, request, what.retry, what.direct)
                }
            }
            return
        }
        if (what is FromPc.PhoneMic) {
            // The microphone and PC sound played on this phone exclude each other (SPEC-51).
            val busy = synchronized(audioAdmission) {
                if (sound().busy()) {
                    true
                } else {
                    mic().asked(pcId, request, what.retry)
                    false
                }
            }
            if (busy) scope.launch { port.answerNot(request, TransferAnswer.Busy) }
            return
        }
        if (what is FromPc.Mirror) {
            // One source of this phone's sound at a time (SPEC-50); PC sound excludes it too.
            val busy = synchronized(audioAdmission) {
                if (what.sound && (phoneSound().busyForMirror(pcId) || sound().busy())) {
                    true
                } else {
                    screen().askedMirror(
                        pcId, request, what.want, what.retry, what.sound,
                        stayAwake = what.stayAwake,
                        showTouches = what.showTouches,
                        screenOff = what.screenOff,
                        direct = what.direct,
                    )
                    false
                }
            }
            if (busy) scope.launch { port.answerNot(request, TransferAnswer.Busy) }
            return
        }
        if (what is FromPc.Flex) {
            flex().asked(pcId, request, what.session, what.want, what.retry, what.direct)
            return
        }
        if (what is FromPc.File) fileRequests += request
        // Lazy: the job is stored before it runs, so a quick one removes itself after, not before.
        val job = scope.launch(start = CoroutineStart.LAZY) {
            val reply = try {
                compute(pcId, request, what)
            } catch (e: CancellationException) {
                // The PC gave up: nothing to answer.
                throw e
            } catch (e: Exception) {
                Reply.Not(TransferAnswer.Failed)
            } finally {
                jobs.remove(request)
            }
            if (reply is Reply.Not) fileRequests.remove(request)
            send(request, reply)
        }
        jobs[request] = job
        job.start()
    }

    private suspend fun compute(pcId: String, request: ULong, what: FromPc): Reply = when (what) {
        is FromPc.MediaList -> Reply.Serve(media.list(what.known))
        is FromPc.MediaThumb -> Reply.Serve(media.thumbnail(what.id, what.maxPx))
        is FromPc.MediaOriginal -> Reply.Serve(media.original(what.id))
        is FromPc.AppIcon -> icon(what.`package`, what.maxPx)
        is FromPc.File -> downloads.begin(request.toLong(), pcId, what)?.let { Reply.Accept(it) } ?: Reply.Not(TransferAnswer.Failed)
        is FromPc.Cameras -> Reply.Cameras(
            lenses(context).also { logUnlistedLenses(context) }.map { l ->
                CameraWire(
                    l.id, l.facing, l.sizes.map { "${it.first}x${it.second}" }, rates(l.fps).map { it.toUInt() }, l.torch, l.zoom,
                    l.highSpeed.keys.map { "${it.first}x${it.second}" },
                )
            },
        )
        is FromPc.CameraEnd -> {
            camera().on(SessionEvent.Ended(pcId))
            Reply.Not(TransferAnswer.Saved)
        }
        is FromPc.ScreenEnd -> {
            screen().on(SessionEvent.Ended(pcId))
            Reply.Not(TransferAnswer.Saved)
        }
        is FromPc.PcSoundEnd -> {
            sound().on(dev.anyleap.companion.data.SoundEvent.Ended(pcId))
            Reply.Not(TransferAnswer.Saved)
        }
        is FromPc.PhoneSoundEnd -> {
            phoneSound().on(dev.anyleap.companion.data.SoundEvent.Ended(pcId))
            Reply.Not(TransferAnswer.Saved)
        }
        is FromPc.PhoneMicEnd -> {
            mic().on(dev.anyleap.companion.data.MicEvent.Ended(pcId))
            Reply.Not(TransferAnswer.Saved)
        }
        is FromPc.FlexDo -> Reply.Serve(flex().act(pcId, what.session, what.act))
        is FromPc.FlexEnd -> {
            flex().end(pcId, what.session)
            Reply.Not(TransferAnswer.Saved)
        }
        // Handed over in [handle].
        is FromPc.Camera, is FromPc.Screen, is FromPc.PcSound, is FromPc.PhoneSound, is FromPc.PhoneMic,
        is FromPc.Mirror, is FromPc.Flex -> Reply.Not(TransferAnswer.Failed)
    }

    private fun icon(pkg: String, maxPx: UInt): Reply {
        if (!launcherApp(pkg)) return Reply.Not(TransferAnswer.NotAllowed)
        val px = iconPx(maxPx)
        val bytes = try {
            val drawable = context.packageManager.getApplicationIcon(pkg)
            val out = ByteArrayOutputStream()
            val bmp = drawable.toBitmap(px, px)
            bmp.compress(Bitmap.CompressFormat.PNG, 100, out)
            out.toByteArray()
        } catch (e: PackageManager.NameNotFoundException) {
            return Reply.Not(TransferAnswer.Gone)
        }
        return Reply.Serve(Served.Bytes(bytes, "image/png"))
    }

    private fun send(request: ULong, reply: Reply) {
        when (reply) {
            is Reply.Accept -> port.acceptFile(request, reply.fd)
            is Reply.Not -> port.answerNot(request, reply.why)
            is Reply.Cameras -> port.answerCameras(request, reply.list)
            is Reply.Serve -> when (val s = reply.s) {
                is Served.Listing -> port.answerList(request, s.version, s.items)
                is Served.Unchanged -> port.answerNot(request, TransferAnswer.Unchanged)
                is Served.Bytes -> port.answerBytes(request, s.bytes, s.mime)
                is Served.Original -> port.answerFile(request, s.fd, s.size?.toULong(), s.mime)
                is Served.Not -> port.answerNot(request, s.why)
            }
        }
    }

    /** The bytes of an accepted file are in, or the copy ended early. Hands over only. */
    fun fileCopied(request: ULong, complete: Boolean) {
        fileRequests.remove(request)
        scope.launch { port.confirmFile(request, downloads.finish(request.toLong(), complete)) }
    }

    // The mirror and the Flex each know their own request.
    fun videoBehind(request: ULong) {
        screen().behind(request)
        flex().behind(request)
    }

    fun videoLost(request: ULong) {
        screen().lost(request)
        flex().lost(request)
    }

    fun screenInput(request: ULong, input: ScreenInput) {
        screen().input(request, input)
        flex().input(request, input)
    }

    /** The PC gave up on a request that was not answered: stop the work and drop what it made. */
    fun gone(request: ULong) {
        camera().on(SessionEvent.Gone(request))
        screen().on(SessionEvent.Gone(request))
        flex().on(SessionEvent.Gone(request))
        sound().on(dev.anyleap.companion.data.SoundEvent.Gone(request))
        phoneSound().on(dev.anyleap.companion.data.SoundEvent.Gone(request))
        mic().on(dev.anyleap.companion.data.MicEvent.Gone(request))
        jobs.remove(request)?.cancel()
        if (fileRequests.remove(request)) scope.launch { downloads.abandon(request.toLong()) }
    }
}
