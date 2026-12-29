package dev.anyleap.companion.platform

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.net.Uri
import android.os.Binder
import android.os.Bundle
import dev.anyleap.companion.data.ShellProof

/**
 * Takes the one call of the shell check (SPEC-45 §4.3): `content call --method seen --arg
 * <number>`. It notes the number with the caller's user id and answers nothing; it holds no data.
 * Exported, only in builds with the helper.
 */
class ShellProofProvider : ContentProvider() {
    override fun onCreate() = true

    override fun call(method: String, arg: String?, extras: Bundle?): Bundle? {
        // Android does not check the manifest's permission for `call`: the user id is the check.
        if (method == "seen") ShellProof.shared.note(Binder.getCallingUid(), arg)
        return null
    }

    override fun query(uri: Uri, projection: Array<String>?, selection: String?, args: Array<String>?, sort: String?): Cursor? = null

    override fun getType(uri: Uri): String? = null

    override fun insert(uri: Uri, values: ContentValues?): Uri? = null

    override fun delete(uri: Uri, selection: String?, args: Array<String>?) = 0

    override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<String>?) = 0
}
