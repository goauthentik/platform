package io.goauthentik.mobile

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import android.util.Base64
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey
import java.security.Signature
import java.security.spec.ECGenParameterSpec

/** Per-account P-256 Keystore key (StrongBox when available); every signature needs biometrics/credential. */
object SigningKey {
    private fun alias(device: String) = "sign.$device"

    /** Creates the key and returns its public key as base64 DER SPKI. */
    fun create(device: String): String {
        fun generate(strongBox: Boolean) = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, "AndroidKeyStore").apply {
            initialize(
                KeyGenParameterSpec.Builder(alias(device), KeyProperties.PURPOSE_SIGN)
                    .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
                    .setDigests(KeyProperties.DIGEST_SHA256)
                    .setUserAuthenticationRequired(true)
                    .setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG or KeyProperties.AUTH_DEVICE_CREDENTIAL)
                    .setIsStrongBoxBacked(strongBox)
                    .build(),
            )
        }.generateKeyPair()
        val pair = try {
            generate(true)
        } catch (_: StrongBoxUnavailableException) {
            generate(false)
        }
        return Base64.encodeToString(pair.public.encoded, Base64.NO_WRAP)
    }

    fun delete(device: String) = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }.deleteEntry(alias(device))

    /** Initialized signature; unlock it through BiometricPrompt before use. */
    fun signature(device: String): Signature {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        val key = ks.getKey(alias(device), null) as? PrivateKey ?: error("signing key missing")
        return Signature.getInstance("SHA256withECDSA").apply { initSign(key) }
    }
}
