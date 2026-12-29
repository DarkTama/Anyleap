package dev.anyleap.companion.platform

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.PowerManager
import android.os.Process
import android.os.SystemClock
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import dev.anyleap.companion.CompanionApp
import dev.anyleap.companion.R
import dev.anyleap.companion.data.FocusState
import dev.anyleap.companion.data.SoundEffect
import dev.anyleap.companion.data.SoundEvent
import dev.anyleap.companion.data.SoundSession
import dev.anyleap.companion.data.SoundState
import dev.anyleap.companion.data.soundTrackBufferBytes
import dev.anyleap.companion.data.soundTrackStartThresholdFrames
import java.security.SecureRandom
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anyleap_proto.PcSoundPlayer
import uniffi.anyleap_proto.SoundListener
import uniffi.anyleap_proto.TransferAnswer

private const val SOUND_TAG = "AnyLeapSound"
private const val SOUND_ASK_CHANNEL = "sound-requests"
private const val SOUND_USE_CHANNEL = "sound"
const val SOUND_ASK_ID = 8
const val SOUND_USE_ID = 15
const val PHONE_SOUND_USE_ID = 11
const val PHONE_SOUND_ASK_ID = 14

private const val ACTION_SOUND_ALLOW = "dev.anyleap.companion.SOUND_ALLOW"
private const val ACTION_SOUND_DECLINE = "dev.anyleap.companion.SOUND_DECLINE"
private const val ACTION_SOUND_STOP = "dev.anyleap.companion.SOUND_STOP"
private const val ACTION_PHONE_SOUND_ALLOW = "dev.anyleap.companion.PHONE_SOUND_ALLOW"
private const val ACTION_PHONE_SOUND_DECLINE = "dev.anyleap.companion.PHONE_SOUND_DECLINE"
private const val ACTION_PHONE_SOUND_STOP = "dev.anyleap.companion.PHONE_SOUND_STOP"

private const val SAMPLE_RATE = 48_000
private const val CHUNK_FRAMES = 4u // 4 * 5 ms = 20 ms

/** Notifications for PC sound permission requests and active playback (SPEC-48). */
class SoundNotices(private val context: Context) {
    private val manager = context.getSystemService(NotificationManager::class.java)

    init {
        manager.createNotificationChannel(
            NotificationChannel(SOUND_ASK_CHANNEL, "PC sound requests", NotificationManager.IMPORTANCE_HIGH),
        )
        manager.createNotificationChannel(
            NotificationChannel(SOUND_USE_CHANNEL, "PC sound playback", NotificationManager.IMPORTANCE_LOW),
        )
    }

    fun canAsk(): Boolean = NotificationManagerCompat.from(context).areNotificationsEnabled() &&
        manager.getNotificationChannel(SOUND_ASK_CHANNEL)?.importance != NotificationManager.IMPORTANCE_NONE

    fun ask(name: String, pcId: String, token: Int) {
        fun put(intent: Intent) = intent.putExtra(EXTRA_PC, pcId).putExtra(EXTRA_TOKEN, token)
        val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        val allow = PendingIntent.getBroadcast(
            context,
            token,
            put(Intent(context, SoundActionReceiver::class.java).setAction(ACTION_SOUND_ALLOW)),
            flags,
        )
        val decline = PendingIntent.getBroadcast(
            context,
            token,
            put(Intent(context, SoundActionReceiver::class.java).setAction(ACTION_SOUND_DECLINE)),
            flags,
        )
        val notice = NotificationCompat.Builder(context, SOUND_ASK_CHANNEL)
            .setSmallIcon(R.drawable.ic_alert)
            .setContentTitle("Sound request from $name")
            .setContentText("Play $name's sound through this phone?")
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .addAction(0, "Allow", allow)
            .addAction(0, "Decline", decline)
            .setTimeoutAfter(65_000)
            .build()
        try {
            NotificationManagerCompat.from(context).notify(SOUND_ASK_ID, notice)
        } catch (e: SecurityException) {
            Log.i(SOUND_TAG, "ask blocked")
        }
    }

    fun cancelAsk() = manager.cancel(SOUND_ASK_ID)

    /** The question for sending this phone's sound to a PC (SPEC-50); distinct from PC sound. */
    fun askPhoneSound(name: String, pcId: String, token: Int) {
        fun put(intent: Intent) = intent.putExtra(EXTRA_PC, pcId).putExtra(EXTRA_TOKEN, token)
        val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        val allow = PendingIntent.getBroadcast(
            context,
            token,
            put(Intent(context, SoundActionReceiver::class.java).setAction(ACTION_PHONE_SOUND_ALLOW)),
            flags,
        )
        val decline = PendingIntent.getBroadcast(
            context,
            token,
            put(Intent(context, SoundActionReceiver::class.java).setAction(ACTION_PHONE_SOUND_DECLINE)),
            flags,
        )
        val notice = NotificationCompat.Builder(context, SOUND_ASK_CHANNEL)
            .setSmallIcon(R.drawable.ic_alert)
            .setContentTitle("Phone sound request from $name")
            .setContentText("Send this phone's sound to $name?")
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            // Sending the phone's sound out starts from an unlocked phone.
            .addAction(NotificationCompat.Action.Builder(0, "Allow", allow).setAuthenticationRequired(true).build())
            .addAction(0, "Decline", decline)
            .setTimeoutAfter(65_000)
            .build()
        try {
            NotificationManagerCompat.from(context).notify(PHONE_SOUND_ASK_ID, notice)
        } catch (e: SecurityException) {
            Log.i(SOUND_TAG, "ask blocked")
        }
    }

    fun cancelPhoneSoundAsk() = manager.cancel(PHONE_SOUND_ASK_ID)

    /** Ongoing notice of the phone's sound going to a PC (SPEC-50), with Stop. */
    fun phoneSound(name: String, waiting: Boolean): Notification {
        val title = if (waiting) "Waiting for $name" else "Sound sent to $name"
        return NotificationCompat.Builder(context, SOUND_USE_CHANNEL)
            .setSmallIcon(R.drawable.ic_pc)
            .setContentTitle(title)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .addAction(
                0,
                "Stop",
                PendingIntent.getBroadcast(
                    context,
                    0,
                    Intent(context, SoundActionReceiver::class.java).setAction(ACTION_PHONE_SOUND_STOP),
                    PendingIntent.FLAG_IMMUTABLE,
                ),
            )
            .setOngoing(true)
            .setSilent(true)
            .setOnlyAlertOnce(true)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
    }

    fun inUse(name: String, waiting: Boolean, paused: Boolean): Notification {
        val title = when {
            waiting -> "Waiting for $name"
            paused -> "Sound paused ($name)"
            else -> "Playing sound from $name"
        }
        return NotificationCompat.Builder(context, SOUND_USE_CHANNEL)
            .setSmallIcon(R.drawable.ic_pc)
            .setContentTitle(title)
            .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)
            .addAction(
                0,
                "Stop",
                PendingIntent.getBroadcast(
                    context,
                    0,
                    Intent(context, SoundActionReceiver::class.java).setAction(ACTION_SOUND_STOP),
                    PendingIntent.FLAG_IMMUTABLE,
                ),
            )
            .setOngoing(true)
            .setSilent(true)
            .setOnlyAlertOnce(true)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
    }
}

/** Not exported: only the Allow, Decline, and Stop buttons of the sound notices reach it. */
class SoundActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val app = context.applicationContext as CompanionApp
        when (intent.action) {
            ACTION_SOUND_STOP -> app.sound.on(SoundEvent.Stop)
            ACTION_PHONE_SOUND_STOP -> app.phoneSound.on(SoundEvent.Stop)
            ACTION_SOUND_ALLOW -> app.sound.on(
                SoundEvent.Allowed(intent.getStringExtra(EXTRA_PC) ?: return, intent.getIntExtra(EXTRA_TOKEN, 0)),
            )
            ACTION_SOUND_DECLINE -> app.sound.on(
                SoundEvent.Declined(intent.getStringExtra(EXTRA_PC) ?: return, intent.getIntExtra(EXTRA_TOKEN, 0)),
            )
            ACTION_PHONE_SOUND_ALLOW -> app.phoneSound.on(
                SoundEvent.Allowed(intent.getStringExtra(EXTRA_PC) ?: return, intent.getIntExtra(EXTRA_TOKEN, 0)),
            )
            ACTION_PHONE_SOUND_DECLINE -> app.phoneSound.on(
                SoundEvent.Declined(intent.getStringExtra(EXTRA_PC) ?: return, intent.getIntExtra(EXTRA_TOKEN, 0)),
            )
        }
    }
}

/**
 * Coordinates the single PC sound playback session inside [LinkService] (SPEC-48).
 * Holds CPU and Wi-Fi locks while sound is expected (playing and 60 s reconnect wait),
 * releasing them while paused by a call.
 */
class SoundControl(
    private val context: Context,
    private val port: () -> RequestPort,
    private val pcName: (pcId: String) -> String?,
    private val mayPlay: (pcId: String) -> Boolean,
    private val persistAllow: (pcId: String) -> Unit,
) {
    private val session = SoundSession(SystemClock::elapsedRealtime)
    private val mutableState = MutableStateFlow<SoundState>(SoundState.Idle)
    val state: StateFlow<SoundState> = mutableState

    private val handler = Handler(HandlerThread("pc-sound").apply { start() }.looper)
    private val notices by lazy { SoundNotices(context) }
    private val random = SecureRandom()

    private var activePlayback: ActivePlayback? = null

    private val wake by lazy {
        context.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "anyleap:sound").apply { setReferenceCounted(false) }
    }
    private val wifi by lazy {
        @Suppress("DEPRECATION")
        context.getSystemService(WifiManager::class.java)
            .createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "anyleap:sound").apply { setReferenceCounted(false) }
    }

    @Synchronized
    fun on(event: SoundEvent) {
        val effects = session.on(event)
        mutableState.value = session.state
        if (effects.isNotEmpty()) handler.post { effects.forEach(::run) }
    }

    fun asked(pcId: String, request: ULong, retry: Boolean) =
        on(SoundEvent.Asked(pcId, request, random.nextInt(), mayPlay(pcId), notices.canAsk(), retry))

    fun name(pcId: String): String = pcName(pcId) ?: "a paired PC"

    /** Another sound session excludes PC sound played on this phone (SPEC-51). */
    fun busy(): Boolean = mutableState.value !is dev.anyleap.companion.data.SoundState.Idle

    private fun acquireLocks() {
        if (!wake.isHeld) wake.acquire()
        if (!wifi.isHeld) wifi.acquire()
    }

    private fun releaseLocks() {
        if (wake.isHeld) wake.release()
        if (wifi.isHeld) wifi.release()
    }

    private fun run(effect: SoundEffect) {
        try {
            when (effect) {
                is SoundEffect.Answer -> {
                    Log.i(SOUND_TAG, "answer ${effect.why.javaClass.simpleName}")
                    port().answerNot(effect.request, effect.why)
                }
                is SoundEffect.NotifyAsk -> notices.ask(name(effect.pcId), effect.pcId, effect.token)
                SoundEffect.CancelAsk -> notices.cancelAsk()
                is SoundEffect.PersistAllowed -> persistAllow(effect.pcId)
                is SoundEffect.StartAudio -> {
                    stopPlayback(releaseLocks = false)
                    acquireLocks()
                    var playback: ActivePlayback? = null
                    try {
                        val started = startAudioTrack(effect.gen)
                        if (started == null) {
                            releaseLocks()
                            runCatching { port().answerNot(effect.request, TransferAnswer.Failed) }
                            on(SoundEvent.AudioStartFailed(effect.gen))
                        } else {
                            playback = started
                            activePlayback = started
                            port().answerSound(effect.request, started.player)
                            if (started.initiallyPaused) on(SoundEvent.DelayedFocus(effect.gen))
                        }
                    } catch (e: Exception) {
                        Log.w(SOUND_TAG, "start failed ${e.javaClass.simpleName}")
                        activePlayback = null
                        runCatching { playback?.stop() }
                        releaseLocks()
                        runCatching { port().answerNot(effect.request, TransferAnswer.Failed) }
                        on(SoundEvent.AudioStartFailed(effect.gen))
                    }
                }
                is SoundEffect.PauseAudio -> {
                    activePlayback?.setPaused(effect.paused)
                    if (effect.paused) releaseLocks() else acquireLocks()
                }
                is SoundEffect.StopAudio -> stopPlayback(releaseLocks = !effect.holdLocksForWait)
                is SoundEffect.Wait -> handler.postDelayed({ on(SoundEvent.WaitOver(effect.gen)) }, effect.ms)
            }
        } catch (e: Exception) {
            Log.w(SOUND_TAG, "effect failed ${e.javaClass.simpleName}")
        }
    }

    private fun stopPlayback(releaseLocks: Boolean) {
        activePlayback?.stop()
        activePlayback = null
        if (releaseLocks) releaseLocks()
    }

    private fun startAudioTrack(gen: Int): ActivePlayback? {
        val audioManager = context.getSystemService(AudioManager::class.java) ?: return null
        val attrs = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_MEDIA)
            .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
            .build()
        val focusListener = AudioManager.OnAudioFocusChangeListener { change ->
            when (change) {
                AudioManager.AUDIOFOCUS_GAIN -> on(SoundEvent.FocusChanged(FocusState.GAIN))
                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> on(SoundEvent.FocusChanged(FocusState.LOSS_TRANSIENT))
                AudioManager.AUDIOFOCUS_LOSS -> on(SoundEvent.FocusChanged(FocusState.LOSS))
            }
        }
        val focusRequest = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(attrs)
            .setAcceptsDelayedFocusGain(true)
            .setOnAudioFocusChangeListener(focusListener, handler)
            .build()

        val focusResult = audioManager.requestAudioFocus(focusRequest)
        if (focusResult == AudioManager.AUDIOFOCUS_REQUEST_FAILED) {
            Log.w(SOUND_TAG, "audio focus denied")
            return null
        }

        val minBuf = AudioTrack.getMinBufferSize(
            SAMPLE_RATE,
            AudioFormat.CHANNEL_OUT_STEREO,
            AudioFormat.ENCODING_PCM_16BIT,
        )
        if (minBuf <= 0) {
            audioManager.abandonAudioFocusRequest(focusRequest)
            return null
        }
        val bufferBytes = soundTrackBufferBytes(minBuf)
        val track = try {
            AudioTrack.Builder()
                .setAudioAttributes(attrs)
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setSampleRate(SAMPLE_RATE)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .build(),
                )
                .setTransferMode(AudioTrack.MODE_STREAM)
                .setBufferSizeInBytes(bufferBytes)
                .build()
        } catch (e: Exception) {
            Log.w(SOUND_TAG, "track init failed ${e.javaClass.simpleName}")
            audioManager.abandonAudioFocusRequest(focusRequest)
            return null
        }
        // Hold the start until a small cushion is queued, so start-up writes do not underrun.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            val thresholdFrames = soundTrackStartThresholdFrames(bufferBytes)
            if (track.setStartThresholdInFrames(thresholdFrames) != AudioTrack.SUCCESS) {
                Log.i(SOUND_TAG, "track threshold refused")
            }
        }

        val player = PcSoundPlayer(object : SoundListener {
            override fun onEnded(clean: Boolean) {
                if (clean) {
                    on(SoundEvent.StreamEnded(gen))
                } else {
                    on(SoundEvent.Broke(gen))
                }
            }
        })

        return ActivePlayback(
            audioManager = audioManager,
            focusRequest = focusRequest,
            track = track,
            player = player,
            initiallyPaused = focusResult == AudioManager.AUDIOFOCUS_REQUEST_DELAYED,
        )
    }

    private class ActivePlayback(
        private val audioManager: AudioManager,
        private val focusRequest: AudioFocusRequest,
        private val track: AudioTrack,
        val player: PcSoundPlayer,
        val initiallyPaused: Boolean,
    ) {
        private val running = AtomicBoolean(true)
        private val paused = AtomicBoolean(initiallyPaused)
        private val pauseLock = Object()
        private val thread: Thread

        init {
            if (initiallyPaused) {
                runCatching { player.setPaused(true) }
            }
            thread = Thread(::loop, "pc-sound-track").apply { start() }
        }

        fun setPaused(value: Boolean) {
            if (paused.getAndSet(value) == value) return
            runCatching { player.setPaused(value) }
            if (value) {
                runCatching {
                    track.pause()
                    track.flush()
                }
            } else {
                synchronized(pauseLock) { pauseLock.notifyAll() }
            }
        }

        fun stop() {
            if (!running.getAndSet(false)) return
            runCatching { player.stop() }
            synchronized(pauseLock) { pauseLock.notifyAll() }
            runCatching {
                track.pause()
                track.flush()
                track.stop()
            }
            runCatching { audioManager.abandonAudioFocusRequest(focusRequest) }
            // Wait briefly for loop() to exit; loop() owns track.release() and player.close() in finally.
            runCatching { thread.join(1000) }
        }

        private fun loop() {
            try {
                Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO)
                var appliedHz = SAMPLE_RATE
                var lastRateAt = SystemClock.elapsedRealtime()
                var stepFallback = false
                var trackStarted = false
                var lastUnderruns = runCatching { track.underrunCount }.getOrDefault(0)

                while (running.get()) {
                    if (paused.get()) {
                        trackStarted = false
                        synchronized(pauseLock) {
                            if (running.get() && paused.get()) {
                                runCatching { pauseLock.wait(100) }
                            }
                        }
                        continue
                    }
                    if (!trackStarted) {
                        val ready = runCatching { player.ready() }.getOrNull() ?: break
                        if (!ready) {
                            synchronized(pauseLock) {
                                if (running.get() && !paused.get()) {
                                    runCatching { pauseLock.wait(5) }
                                }
                            }
                            continue
                        }
                        if (runCatching { track.play() }.isFailure) break
                        trackStarted = true
                    }
                    val chunk = runCatching { player.popChunk(CHUNK_FRAMES) }.getOrNull() ?: break
                    if (!running.get() || paused.get()) continue
                    val written = runCatching {
                        track.write(chunk, 0, chunk.size, AudioTrack.WRITE_BLOCKING)
                    }.getOrDefault(-1)
                    if (written < 0) break

                    val underruns = runCatching { track.underrunCount }.getOrNull()
                    if (underruns != null && underruns > lastUnderruns) {
                        lastUnderruns = underruns
                        Log.i(SOUND_TAG, "track underrun total=$underruns")
                        runCatching { player.noteUnderrun() }
                    }

                    val now = SystemClock.elapsedRealtime()
                    if (!stepFallback && now - lastRateAt >= 1000) {
                        lastRateAt = now
                        val speed = runCatching { player.speed() }.getOrNull() ?: break
                        val wanted = (SAMPLE_RATE.toFloat() * speed).roundToInt()
                        if (abs(wanted - appliedHz) >= 5) {
                            if (track.setPlaybackRate(wanted) == AudioTrack.SUCCESS) {
                                appliedHz = wanted
                            } else {
                                stepFallback = true
                                runCatching { player.setStepMode(true) }
                            }
                        }
                    }
                }
            } finally {
                running.set(false)
                runCatching {
                    track.pause()
                    track.flush()
                    track.stop()
                }
                runCatching { track.release() }
                runCatching { player.close() }
            }
        }
    }
}
