package io.goauthentik.mobile

import android.os.Build
import android.provider.Settings
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_STRONG
import androidx.biometric.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import androidx.biometric.BiometricPrompt
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.fragment.app.FragmentActivity
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import uniffi.ak_mobile_core.Challenge
import uniffi.ak_mobile_core.Decision
import uniffi.ak_mobile_core.Device
import uniffi.ak_mobile_core.DeviceInfo
import uniffi.ak_mobile_core.EnrollmentRequest
import uniffi.ak_mobile_core.Platform
import uniffi.ak_mobile_core.decisionBody
import uniffi.ak_mobile_core.enroll
import uniffi.ak_mobile_core.generateEncryptionKey
import uniffi.ak_mobile_core.parseEnrollment
import java.security.Signature
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

data class Pending(val account: Account, val challenge: Challenge)

object Model {
    var accounts by mutableStateOf(listOf<Account>())
    var pending by mutableStateOf<Pending?>(null)
    var error by mutableStateOf<String?>(null)
    var pushToken = ""
    private val scope = MainScope()

    private fun run(block: suspend () -> Unit) = scope.launch {
        try {
            block()
        } catch (e: Exception) {
            error = e.message ?: e.toString()
        }
    }

    private fun device(a: Account) = Device(a.instanceUrl, a.deviceUuid, a.token)

    /** Handles `authentik://enroll?...`, e.g. from scanning the QR code with the camera app. */
    fun addAccount(uri: String, ctx: android.content.Context) = run {
        val enrollment = parseEnrollment(uri)
        val keys = generateEncryptionKey()
        val request = EnrollmentRequest(
            deviceUid = Settings.Secure.getString(ctx.contentResolver, Settings.Secure.ANDROID_ID) ?: enrollment.deviceUuid,
            info = DeviceInfo(
                platform = Platform.ANDROID,
                osVersion = Build.VERSION.RELEASE,
                model = "${Build.MANUFACTURER} ${Build.MODEL}",
                hostname = Settings.Global.getString(ctx.contentResolver, Settings.Global.DEVICE_NAME) ?: Build.MODEL,
                appVersion = BuildConfig.VERSION_NAME,
            ),
            signingKey = SigningKey.create(enrollment.deviceUuid),
            encryptionKey = android.util.Base64.encodeToString(keys.publicKey, android.util.Base64.NO_WRAP),
            firebaseKey = pushToken,
        )
        val token = enroll(enrollment, request).token
        Store.setEncryptionKey(enrollment.deviceUuid, keys.privateKey)
        val account = Account(enrollment.instanceUrl, enrollment.deviceUuid, token)
        accounts = accounts.filter { it.deviceUuid != account.deviceUuid } + account
        Store.saveAccounts(accounts)
    }

    fun pushTokenChanged(token: String) {
        pushToken = token
        Store.accounts().forEach { a -> run { device(a).use { it.setNotificationKey(token) } } }
    }

    /** Opened from a (decrypted) notification. */
    fun open(txId: String, deviceUuid: String) {
        val account = accounts.firstOrNull { it.deviceUuid == deviceUuid } ?: return
        run { pending = Pending(account, device(account).use { it.challenge(txId) }) }
    }

    fun decide(activity: FragmentActivity, p: Pending, decision: Decision, number: UInt? = null) = run {
        val body = decisionBody(p.challenge, decision, number)
        val sig = activity.unlock(SigningKey.signature(p.account.deviceUuid))
        sig.update(body)
        device(p.account).use { it.respond(body, sig.sign()) }
        pending = null
    }
}

private suspend fun FragmentActivity.unlock(sig: Signature): Signature = suspendCancellableCoroutine { c ->
    val prompt = BiometricPrompt(
        this,
        mainExecutor,
        object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                val s = result.cryptoObject?.signature
                if (s != null) c.resume(s) else c.resumeWithException(IllegalStateException("no signature"))
            }

            override fun onAuthenticationError(code: Int, msg: CharSequence) {
                c.resumeWithException(IllegalStateException(msg.toString()))
            }
        },
    )
    prompt.authenticate(
        BiometricPrompt.PromptInfo.Builder()
            .setTitle("Confirm sign-in")
            .setAllowedAuthenticators(BIOMETRIC_STRONG or DEVICE_CREDENTIAL)
            .build(),
        BiometricPrompt.CryptoObject(sig),
    )
}
