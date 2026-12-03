package io.goauthentik.mobile

import android.app.KeyguardManager
import android.content.Context
import android.os.Build
import android.provider.Settings
import android.widget.Toast
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_STRONG
import androidx.biometric.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import androidx.biometric.BiometricPrompt
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.fragment.app.FragmentActivity
import com.google.firebase.installations.FirebaseInstallations
import java.security.Signature
import java.time.OffsetDateTime
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import uniffi.ak_mobile_core.Challenge
import uniffi.ak_mobile_core.Decision
import uniffi.ak_mobile_core.Device
import uniffi.ak_mobile_core.DeviceInfo
import uniffi.ak_mobile_core.EnrollmentRequest
import uniffi.ak_mobile_core.MobileException
import uniffi.ak_mobile_core.Platform
import uniffi.ak_mobile_core.checkIn
import uniffi.ak_mobile_core.decisionBody
import uniffi.ak_mobile_core.enroll
import uniffi.ak_mobile_core.generateEncryptionKey
import uniffi.ak_mobile_core.parseEnrollment

data class Pending(val account: Account, val challenge: Challenge) {
    /** When the request was opened; the countdown ring starts full here. */
    val opened: Long = System.currentTimeMillis()

    val expires: Long = runCatching { OffsetDateTime.parse(challenge.expiresAt).toInstant().toEpochMilli() }
        .getOrDefault(opened + 120_000)

    /** The application being signed in to, for result screens and the activity log. */
    val app: String get() = challenge.extra["Application"] ?: challenge.title

    /** "Berlin, DE", or the IP when there's no location. */
    val location: String get() {
        val place = listOfNotNull(challenge.geo?.city, challenge.geo?.country).joinToString(", ")
        return place.ifEmpty { challenge.clientIp ?: "Unknown location" }
    }
}

/** What the sheet over the app shows. */
sealed interface Sheet {
    data class Request(val pending: Pending) : Sheet

    /** After "No, it's not me": report or just deny. */
    data class Report(val pending: Pending) : Sheet

    data object Expired : Sheet
}

/** The biometric prompt was dismissed; nothing to report. */
private class Cancelled : Exception()

object Model {
    var accounts by mutableStateOf(listOf<Account>())
    var activity by mutableStateOf(listOf<ActivityItem>())
    private var currentSheet by mutableStateOf<Sheet?>(null)
    var sheet: Sheet?
        get() = currentSheet
        set(value) {
            currentSheet = value
            sheetError = null
        }

    /** Errors are shown where they happened, never as dialogs: this one at the top of Accounts… */
    var error by mutableStateOf<String?>(null)

    /** …per account, until that account's next successful request… */
    var accountErrors by mutableStateOf(mapOf<String, String>())

    /** …and inside the request sheet, above its answers. */
    var sheetError by mutableStateOf<String?>(null)

    /** The application context, set in [App.onCreate]. */
    lateinit var app: Context
    var pushToken = ""

    /** Firebase Installation ID, sent next to the token for FCM's move from tokens to FIDs. */
    var installationId = ""
    private val scope = MainScope()

    /** Runs [block], turning core errors into UI state. [account] is the one [block] talks to. */
    private fun run(account: Account? = null, block: suspend () -> Unit) = scope.launch {
        try {
            block()
            account?.let { accountErrors = accountErrors - it.deviceUuid }
        } catch (_: MobileException.Expired) {
            sheet = Sheet.Expired
        } catch (_: MobileException.Removed) {
            account?.let { markRemoved(it) }
            sheet = null
        } catch (_: Cancelled) {
            // Biometric prompt dismissed: leave the request open to answer again.
        } catch (e: Exception) {
            Store.log("Error: $e")
            when {
                sheet != null -> sheetError = describe(e)
                account != null -> accountErrors = accountErrors + (account.deviceUuid to describe(e))
                else -> error = describe(e)
            }
        }
    }

    private fun device(a: Account) = Device(a.instanceUrl, a.deviceUuid, a.token)

    /**
     * Runs a core call on a background thread. The Rust futures run on the thread that awaits them,
     * and TLS verification calls into Android's verifier, which may fetch revocation lists; Android
     * forbids network access on the main thread.
     */
    private suspend fun <T> io(block: suspend () -> T): T = withContext(Dispatchers.IO) { block() }

    fun reloadActivity() {
        activity = Store.activity()
    }

    /** Handles `authentik://enroll?...`, from the camera app or the in-app scanner. */
    fun addAccount(uri: String, ctx: Context) = run {
        // The signing key needs user authentication, which Android can't do without a screen lock.
        if (!ctx.getSystemService(KeyguardManager::class.java).isDeviceSecure) {
            error = "Set a screen lock on this phone first. authentik keeps this account's key in the Keystore, which needs one."
            return@run
        }
        val enrollment = parseEnrollment(uri)
        val keys = generateEncryptionKey()
        // Unlike iOS, Android exposes the user-assigned device name.
        val name = Settings.Global.getString(ctx.contentResolver, Settings.Global.DEVICE_NAME) ?: Build.MODEL
        val uid = Settings.Secure.getString(ctx.contentResolver, Settings.Secure.ANDROID_ID) ?: enrollment.deviceUuid
        val request = EnrollmentRequest(
            deviceUid = uid,
            info = deviceInfo(name),
            signingKey = SigningKey.create(enrollment.deviceUuid),
            encryptionKey = android.util.Base64.encodeToString(keys.publicKey, android.util.Base64.NO_WRAP),
            firebaseKey = pushToken,
            firebaseInstallationId = installationId
        )
        val enrolled = io { enroll(enrollment, request) }
        Store.setEncryptionKey(enrollment.deviceUuid, keys.privateKey)
        val account = Account(
            enrollment.instanceUrl,
            enrollment.deviceUuid,
            enrolled.token,
            enrolled.username,
            enrolled.brandTitle,
            enrolled.brandIcon,
            System.currentTimeMillis(),
            name,
            agentToken = enrolled.agentToken,
            deviceUid = uid
        )
        accounts = accounts.filter { it.deviceUuid != account.deviceUuid } + account
        Store.saveAccounts(accounts)
    }

    private fun deviceInfo(name: String) = DeviceInfo(
        platform = Platform.ANDROID,
        osVersion = Build.VERSION.RELEASE,
        model = "${Build.MANUFACTURER} ${Build.MODEL}",
        hostname = name,
        appVersion = BuildConfig.VERSION_NAME
    )

    /** Reports this phone's facts for accounts that are also endpoint devices. Failures only go to the log. */
    private suspend fun reportFacts(account: Account) {
        val token = account.agentToken ?: return
        val uid = account.deviceUid ?: return
        try {
            val screenLock = app.getSystemService(KeyguardManager::class.java).isDeviceSecure
            io { checkIn(account.instanceUrl, token, uid, deviceInfo(account.deviceName ?: Build.MODEL), screenLock) }
        } catch (e: Exception) {
            Store.log("Check-in with ${account.host} failed: $e")
        }
    }

    /** Forgets the account and its keys on this phone. The instance keeps the device until it's deleted there. */
    fun remove(account: Account) {
        SigningKey.delete(account.deviceUuid)
        Store.deleteEncryptionKey(account.deviceUuid)
        accounts = accounts.filter { it.deviceUuid != account.deviceUuid }
        Store.saveAccounts(accounts)
        // A re-added account is a new device; it starts with a clean history.
        Store.removeActivity(account.deviceUuid)
        reloadActivity()
    }

    private fun markRemoved(account: Account) {
        Store.log("Device ${account.deviceUuid.take(8)} was removed in authentik")
        accounts = accounts.map { if (it.deviceUuid == account.deviceUuid) it.copy(removed = true) else it }
        Store.saveAccounts(accounts)
    }

    /**
     * Asks every account for requests still waiting, for pushes that never arrived, and opens the
     * newest. Also notices devices deleted in authentik.
     */
    suspend fun refresh() {
        for (account in accounts.filter { !it.removed }) {
            try {
                val pending = io { device(account).use { it.pending() } }
                accountErrors = accountErrors - account.deviceUuid
                if (sheet == null) pending.firstOrNull()?.let { sheet = Sheet.Request(Pending(account, it)) }
                reportFacts(account)
            } catch (_: MobileException.Removed) {
                markRemoved(account)
            } catch (e: Exception) {
                Store.log("Checking ${account.host} failed: $e")
                accountErrors = accountErrors + (account.deviceUuid to describe(e))
            }
        }
    }

    /** A new installation ID always comes with a new token, so this also catches FID changes. */
    fun pushTokenChanged(token: String) {
        FirebaseInstallations.getInstance().id.addOnCompleteListener { t ->
            val fid = if (t.isSuccessful) t.result else ""
            pushToken = token
            installationId = fid
            Store.accounts().forEach { a -> run(a) { io { device(a).use { it.setNotificationKey(token, fid) } } } }
        }
    }

    /** Opened from a notification. [answer] is the notification action, if one was picked. */
    fun open(txId: String, deviceUuid: String, activity: FragmentActivity, answer: Boolean? = null) {
        val account = accounts.firstOrNull { it.deviceUuid == deviceUuid } ?: return
        run(account) {
            val pending = Pending(account, io { device(account).use { it.challenge(txId) } })
            val c = pending.challenge
            when {
                answer == false -> sheet = Sheet.Report(pending)
                // A plain yes only works without number matching; otherwise the user still has to pick.
                answer == true && c.numberChoices.isEmpty() && !c.numberInput -> decide(activity, pending, Decision.ACCEPT)
                else -> sheet = Sheet.Request(pending)
            }
        }
    }

    fun decide(activity: FragmentActivity, p: Pending, decision: Decision, number: UInt? = null) = run(p.account) {
        val body = decisionBody(p.challenge, decision, number)
        val reason = when (decision) {
            Decision.ACCEPT -> "Approve sign-in to ${p.app}"
            Decision.DENY -> "Cancel sign-in to ${p.app}"
            Decision.REPORT -> "Report sign-in to ${p.app}"
        }
        val sig = activity.unlock(SigningKey.signature(p.account.deviceUuid), reason)
        sig.update(body)
        io { device(p.account).use { it.respond(body, sig.sign()) } }
        val kind = when (decision) {
            Decision.ACCEPT -> ActivityKind.APPROVED
            Decision.DENY -> ActivityKind.DENIED
            Decision.REPORT -> ActivityKind.REPORTED
        }
        Store.addActivity(ActivityItem(p.account.deviceUuid, kind, p.app, p.location))
        reloadActivity()
        // No result screen to dismiss: close and confirm with a toast.
        if (decision == Decision.ACCEPT) Toast.makeText(activity, "Signed in to ${p.app}", Toast.LENGTH_SHORT).show()
        sheet = null
    }
}

/** Unlocks the Keystore signature with biometrics or the device credential. */
private suspend fun FragmentActivity.unlock(sig: Signature, reason: String): Signature = suspendCancellableCoroutine { c ->
    val prompt = BiometricPrompt(
        this,
        mainExecutor,
        object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                val s = result.cryptoObject?.signature
                if (s != null) c.resume(s) else c.resumeWithException(IllegalStateException("no signature"))
            }

            override fun onAuthenticationError(code: Int, msg: CharSequence) {
                val cancelled = code == BiometricPrompt.ERROR_USER_CANCELED || code == BiometricPrompt.ERROR_NEGATIVE_BUTTON ||
                    code == BiometricPrompt.ERROR_CANCELED
                c.resumeWithException(if (cancelled) Cancelled() else IllegalStateException(msg.toString()))
            }
        }
    )
    prompt.authenticate(
        BiometricPrompt.PromptInfo.Builder()
            .setTitle(reason)
            // Tapping the answer already showed intent; don't ask again after face unlock.
            .setConfirmationRequired(false)
            .setAllowedAuthenticators(BIOMETRIC_STRONG or DEVICE_CREDENTIAL)
            .build(),
        BiometricPrompt.CryptoObject(sig)
    )
}

/** Short, user-facing text for an error; the details go to the diagnostics log. */
fun describe(e: Exception): String = when (e) {
    is MobileException.Http -> "Couldn't reach the server. Check your connection and try again."
    is MobileException.Invalid -> e.message ?: "Invalid enrollment code."
    else -> e.message ?: e.toString()
}
