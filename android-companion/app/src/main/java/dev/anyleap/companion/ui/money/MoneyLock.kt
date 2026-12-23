package dev.anyleap.companion.ui.money

import android.app.Activity
import android.app.KeyguardManager
import android.content.Context
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import android.util.Log

/**
 * The platform prompt, no library: fingerprint, face or the screen lock. Only the Money screens
 * use it; capture and sync never wait for it, and nothing here is reachable from a PC.
 */
object MoneyLock {
    private const val TAG = "AnyLeapMoney"

    /** The phone has a PIN, pattern or password (which a fingerprint needs too). */
    fun deviceSecure(context: Context): Boolean =
        context.getSystemService(KeyguardManager::class.java)?.isDeviceSecure == true

    /**
     * Asks once. [done] gets true when the user passed and false for anything else (cancel, too many
     * tries, no lock). Does nothing while another prompt of [session] is up.
     */
    @Suppress("DEPRECATION")
    fun ask(activity: Activity, session: LockSession, title: String, done: (Boolean) -> Unit) {
        if (session.prompting) return
        val builder = BiometricPrompt.Builder(activity).setTitle(title)
        // With the device credential allowed there is no negative button: setting one makes build() throw.
        when (promptStyle(Build.VERSION.SDK_INT)) {
            PromptStyle.Authenticators -> builder.setAllowedAuthenticators(
                BiometricManager.Authenticators.BIOMETRIC_WEAK or BiometricManager.Authenticators.DEVICE_CREDENTIAL,
            )
            PromptStyle.DeviceCredentialFlag -> builder.setDeviceCredentialAllowed(true)
        }
        val prompt = try {
            builder.build()
        } catch (e: Exception) {
            Log.w(TAG, "lock prompt build failed: ${e.javaClass.simpleName}")
            done(false)
            return
        }
        session.promptShown()
        try {
            prompt.authenticate(
                CancellationSignal(),
                activity.mainExecutor,
                object : BiometricPrompt.AuthenticationCallback() {
                    override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult?) {
                        session.granted()
                        done(true)
                    }

                    override fun onAuthenticationError(errorCode: Int, errString: CharSequence?) {
                        Log.i(TAG, "lock prompt ended code=$errorCode")
                        session.promptEnded()
                        done(false)
                    }
                },
            )
        } catch (e: Exception) {
            Log.w(TAG, "lock prompt start failed: ${e.javaClass.simpleName} ${e.message?.take(80)}")
            session.promptEnded()
            done(false)
        }
    }
}
