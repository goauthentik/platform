package io.goauthentik.mobile

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

data class Account(val instanceUrl: String, val deviceUuid: String, val token: String)

/** Enrolled accounts and push decryption keys, in app-private no-backup storage. */
object Store {
    private lateinit var dir: File

    fun init(ctx: Context) {
        dir = ctx.noBackupFilesDir
    }

    fun accounts(): List<Account> {
        val f = File(dir, "accounts.json")
        if (!f.exists()) return emptyList()
        val a = JSONArray(f.readText())
        return (0 until a.length()).map {
            val o = a.getJSONObject(it)
            Account(o.getString("instance_url"), o.getString("device_uuid"), o.getString("token"))
        }
    }

    fun saveAccounts(accounts: List<Account>) {
        val a = JSONArray()
        accounts.forEach {
            a.put(JSONObject().put("instance_url", it.instanceUrl).put("device_uuid", it.deviceUuid).put("token", it.token))
        }
        File(dir, "accounts.json").writeText(a.toString())
    }

    // ponytail: plain app-private file, only protects push contents. Wrap with a Keystore AES key if needed.
    fun encryptionKey(device: String): ByteArray? = File(dir, "enc.$device").takeIf { it.exists() }?.readBytes()

    fun setEncryptionKey(device: String, key: ByteArray) = File(dir, "enc.$device").writeBytes(key)
}
