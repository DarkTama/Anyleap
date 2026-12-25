package dev.anyleap.companion.data

import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption.ATOMIC_MOVE
import java.nio.file.StandardCopyOption.REPLACE_EXISTING

/** Readers see the old content or the new, never a half-written file. */
internal fun File.writeAtomically(bytes: ByteArray) {
    val temp = File(parentFile, "$name.tmp")
    temp.outputStream().use {
        it.write(bytes)
        it.fd.sync()
    }
    Files.move(temp.toPath(), toPath(), ATOMIC_MOVE, REPLACE_EXISTING)
}
