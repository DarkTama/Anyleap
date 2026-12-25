package dev.anyleap.companion.data

import java.io.File
import java.io.IOException
import java.nio.file.Files
import java.nio.file.StandardCopyOption.ATOMIC_MOVE
import javax.crypto.AEADBadTagException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import uniffi.anyleap_proto.MoneyException

/** What can be said about the phone's Money book right now. The screen reads it. */
sealed interface MoneyState {
    /** Not looked at yet in this process. */
    data object Starting : MoneyState

    /** Open. [setAside]: the stored file could not be read, was kept under another name, and this book is new. */
    data class Ready(val setAside: Boolean) : MoneyState

    /** The Keystore or the disk failed for the moment. The file is untouched and opening is tried again. */
    data object Unavailable : MoneyState

    /** The file was written by a newer version: it is left alone, nothing is captured or written. */
    data object TooNew : MoneyState
}

/** The file is there but is not a sealed book. */
private class NotSealed : Exception()

/**
 * `money.bin`: the book's bytes sealed by [wrapper] (its own Keystore key), written atomically.
 * Unreadable is not unavailable: a file that cannot be decrypted or parsed is set aside under
 * another name and never deleted; a Keystore or disk that fails for the moment, and a file from
 * a newer version, are never a reason to start a new book over the file.
 * ponytail: the whole book is rewritten per change, as on the PC. Move to an append log if a
 * save takes over 200 ms on the phone (the service logs the duration).
 */
class MoneyStore(private val dir: File, private val wrapper: KeyWrapper, private val now: () -> Long) {
    private val file = File(dir, "money.bin")
    private val mutableState = MutableStateFlow<MoneyState>(MoneyState.Starting)
    val state: StateFlow<MoneyState> = mutableState

    /**
     * Opens the book from the stored bytes with [open] (which throws [MoneyException] for bytes it
     * cannot take), or null when it cannot be had now. Safe to call again later.
     */
    @Synchronized
    fun <B : Any> load(open: (ByteArray?) -> B): B? {
        val sealed = try {
            if (file.exists()) file.readBytes() else null
        } catch (e: IOException) {
            return unavailable()
        }
        val plain = try {
            sealed?.let(::unseal)
        } catch (e: NotSealed) {
            return startOver(open)
        } catch (e: Exception) {
            return unavailable()
        }
        return try {
            open(plain).also { mutableState.value = MoneyState.Ready(wasSetAside()) }
        } catch (e: MoneyException.Unreadable) {
            startOver(open)
        } catch (e: MoneyException.TooNew) {
            mutableState.value = MoneyState.TooNew
            null
        } catch (e: Throwable) {
            unavailable()
        }
    }

    /** False when it could not be written; the file on disk is then still the old one. */
    @Synchronized
    fun save(plain: ByteArray): Boolean {
        if (mutableState.value == MoneyState.TooNew) return false
        return try {
            file.writeAtomically(wrapper.wrap(plain))
            true
        } catch (e: Exception) {
            false
        }
    }

    /**
     * A file was set aside, in this process or an earlier one: read from the disk, so the user is
     * told also after a restart that came before the new book's first save.
     */
    private fun wasSetAside() = setAsideNames().isNotEmpty()

    /** The names of the files that were set aside, oldest name first. Never deleted by this app. */
    fun setAsideNames(): List<String> =
        dir.listFiles { f -> f.name.startsWith("${file.name}.bad-") }.orEmpty().map { it.name }.sorted()

    /** Whether a book has been saved here yet. */
    @Synchronized
    fun hasFile(): Boolean = file.exists()

    private fun unavailable(): Nothing? {
        mutableState.value = MoneyState.Unavailable
        return null
    }

    private fun unseal(blob: ByteArray): ByteArray {
        return try {
            wrapper.unwrap(blob)
        } catch (e: AEADBadTagException) {
            throw NotSealed()
        } catch (e: IllegalArgumentException) {
            // Too short to hold the IV: not something this key sealed.
            throw NotSealed()
        }
    }

    /** The file stays, under another name; a new book is started in its place. */
    private fun <B : Any> startOver(open: (ByteArray?) -> B): B? {
        var target = File(file.parentFile, "${file.name}.bad-${now()}")
        var n = 1
        while (target.exists()) target = File(file.parentFile, "${file.name}.bad-${now()}-${n++}")
        try {
            Files.move(file.toPath(), target.toPath(), ATOMIC_MOVE)
        } catch (e: IOException) {
            return unavailable()
        }
        return try {
            open(null).also { mutableState.value = MoneyState.Ready(setAside = true) }
        } catch (e: Throwable) {
            unavailable()
        }
    }
}
