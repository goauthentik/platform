package io.goauthentik.mobile

import android.content.Context
import android.net.Uri
import java.io.File
import org.json.JSONArray
import org.json.JSONObject

/** One enrolled instance. */
data class Account(
    val instanceUrl: String,
    val deviceUuid: String,
    val token: String,
    val username: String? = null,
    val brandTitle: String? = null,
    val brandIcon: String? = null,
    val added: Long? = null,
    val deviceName: String? = null,
    /** authentik answered 401: the device was deleted there or its token revoked. */
    val removed: Boolean = false,
    /** Agent token for endpoint check-ins; set when the instance registers phones as endpoint devices. */
    val agentToken: String? = null,
    /** The device ID sent at enrollment, the endpoint device's serial. */
    val deviceUid: String? = null
) {
    val host: String get() = Uri.parse(instanceUrl).host ?: instanceUrl

    /** The organisation's name, from the instance's brand. */
    val name: String get() = brandTitle ?: host
}

enum class ActivityKind { APPROVED, DENIED, REPORTED, NOTIFICATION }

/** One entry of the Activity tab: an answered request or an event notification. */
data class ActivityItem(
    val deviceUuid: String,
    val kind: ActivityKind,
    val title: String,
    val detail: String,
    val date: Long = System.currentTimeMillis()
)

/** Accounts, activity and push decryption keys, in app-private no-backup storage. */
object Store {
    private lateinit var dir: File

    fun init(ctx: Context) {
        dir = ctx.noBackupFilesDir
    }

    private fun read(name: String): List<JSONObject> {
        val f = File(dir, name)
        if (!f.exists()) return emptyList()
        val a = JSONArray(f.readText())
        return (0 until a.length()).map { a.getJSONObject(it) }
    }

    private fun write(name: String, items: List<JSONObject>) = File(dir, name).writeText(JSONArray(items).toString())

    private fun JSONObject.str(key: String) = if (has(key) && !isNull(key)) getString(key) else null

    fun accounts() = read("accounts.json").map {
        Account(
            it.getString("instance_url"),
            it.getString("device_uuid"),
            it.getString("token"),
            it.str("username"),
            it.str("brand_title"),
            it.str("brand_icon"),
            it.optLong("added").takeIf { t -> t > 0 },
            it.str("device_name"),
            it.optBoolean("removed"),
            it.str("agent_token"),
            it.str("device_uid")
        )
    }

    fun saveAccounts(accounts: List<Account>) = write(
        "accounts.json",
        accounts.map {
            JSONObject().put("instance_url", it.instanceUrl).put("device_uuid", it.deviceUuid).put("token", it.token)
                .put("username", it.username).put("brand_title", it.brandTitle).put("brand_icon", it.brandIcon)
                .put("added", it.added).put("device_name", it.deviceName)
                .put("removed", it.removed).put("agent_token", it.agentToken).put("device_uid", it.deviceUid)
        }
    )

    fun activity() = read("activity.json").map {
        ActivityItem(
            it.getString("device_uuid"),
            ActivityKind.valueOf(it.getString("kind")),
            it.getString("title"),
            it.getString("detail"),
            it.getLong("date")
        )
    }

    // ponytail: whole list rewritten on each add, capped at 100.
    @Synchronized
    fun addActivity(item: ActivityItem) = write(
        "activity.json",
        (listOf(item) + activity()).take(100).map {
            JSONObject().put("device_uuid", it.deviceUuid).put("kind", it.kind.name).put("title", it.title)
                .put("detail", it.detail).put("date", it.date)
        }
    )

    /** Diagnostics shown in Settings, newest first. No secrets. */
    fun log() = read("log.json").map { it.getLong("date") to it.getString("message") }

    // ponytail: whole list rewritten on each add, capped at 200; fine for a handful of pushes.
    @Synchronized
    fun log(message: String) = write(
        "log.json",
        (listOf(System.currentTimeMillis() to message) + log()).take(200).map { (d, m) -> JSONObject().put("date", d).put("message", m) }
    )

    fun clearLog() = File(dir, "log.json").delete()

    // ponytail: plain app-private file, only protects push contents. Wrap with a Keystore AES key if needed.
    fun encryptionKey(device: String): ByteArray? = File(dir, "enc.$device").takeIf { it.exists() }?.readBytes()

    fun setEncryptionKey(device: String, key: ByteArray) = File(dir, "enc.$device").writeBytes(key)

    @Synchronized
    fun removeActivity(device: String) = write(
        "activity.json",
        read("activity.json").filter { it.getString("device_uuid") != device }
    )

    fun deleteEncryptionKey(device: String) = File(dir, "enc.$device").delete()
}
